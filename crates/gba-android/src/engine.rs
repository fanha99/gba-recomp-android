//! One game, start to finish: load an image, translate it, run frames.
//!
//! The engine holds no knowledge of any particular title. Everything it needs
//! it derives from the image the user picked: the SHA-256 names its cache, its
//! save file and its label file; the backup medium comes from the SDK ID
//! strings in the ROM; the code to translate comes from profiling its boot and
//! from what previous sessions recorded. A title nobody has ever run works the
//! same way as one that has been played for hours, only with less coverage.
//!
//! Translation strategy, decided by measurement in M0 (see docs/M0.md): have
//! libtcc write a *shared object* and dlopen it, rather than relocate the
//! translation into anonymous memory. Both run at the same speed, but on Fire
//! Emblem 6 the shared object cut peak RSS from 552 to 219 MiB and warm start
//! from 2.16 s to 94 ms, because a mapped file is demand-paged: code the game
//! never reaches never occupies RAM, and the kernel can evict what cools off.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gba_core::Machine;
use libloading::Library;
use recomp_core::analyze::{self, View};

use crate::dispatch::{self, BlockTable};
use crate::saves::{self, Autosave};
use crate::tcc;
use crate::{labels, profile, states, video};

/// Bumped whenever anything that shapes a translation changes - the profile
/// rule, the seeding, the emitted C. It is part of the cache key, because a
/// library built by an older recipe is still perfectly loadable and would
/// otherwise be reused forever, silently withholding the improvement.
const RECIPE: u32 = 4;

/// How many newly learned entry points justify translating the game again.
///
/// Every session teaches the engine something, and acting on each lesson
/// immediately would mean a 50 s rebuild after every five minutes of play -
/// a punishing trade for a percent of coverage. So a translation is kept
/// until the label file has grown by this much, and the sites learned in
/// between are simply interpreted, which is what they were anyway.
const RETRANSLATE_AFTER: usize = 32;

/// How often the profile must reach an entry point for it to be worth
/// translating.
///
/// Measured on the device over 3600 frames - twice the profile window, so
/// half the run is code the profile never saw. On Fire Emblem 6, dropping
/// the 72% of entry points reached fewer than 64 times costs 1.7 points of
/// native share and no speed at all, while saving 29% of the storage and 35%
/// of the translation time; on FFTA it halves the library and still runs at
/// 99.3% native. Raising it to 256 saves far more but starts to cost real
/// speed, so 64 it is - the same bar [`labels::MIN_HITS`] uses for deciding
/// that a site seen at run time is worth translating next time. Anything
/// dropped here is interpreted, and promoted by the label file if it turns
/// out to matter.
const SEED_MIN_HITS: u32 = 64;

/// Instructions per slice of a translation. The emitted C runs about 190
/// bytes per instruction, so this is roughly 38 MiB of C and a few tens of
/// megabytes of generated code in flight at once - the figure that decides
/// the compile-time memory peak, and so which phones can translate a game.
const PART_INSTRS: usize = 200_000;

/// A frame's worth of interpreter steps that still counts as progress. A game
/// stuck in a tight loop with interrupts off would otherwise hang the UI
/// thread; 32 M steps is ~100x a normal frame.
const MAX_STEPS_PER_FRAME: u64 = 32_000_000;

/// Progress, readable while `prepare` blocks its own thread.
///
/// One game runs at a time, so a single global is honest about that rather
/// than pretending each engine has its own channel. The UI polls it.
static STATUS: Mutex<Option<Status>> = Mutex::new(None);

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub phase: &'static str,
    pub detail: String,
    pub done: u64,
    pub total: u64,
}

pub fn set_status(phase: &'static str, detail: String, done: u64, total: u64) {
    if let Ok(mut s) = STATUS.lock() {
        *s = Some(Status {
            phase,
            detail,
            done,
            total,
        });
    }
}

/// `phase|done|total|detail` — cheap to parse on the Kotlin side, and the
/// detail is already a sentence a user can read.
pub fn status_line() -> String {
    match STATUS.lock().ok().and_then(|s| s.clone()) {
        None => "idle|0|1|".to_string(),
        Some(s) => format!("{}|{}|{}|{}", s.phase, s.done, s.total.max(1), s.detail),
    }
}

struct Native {
    table: BlockTable,
    /// Keeps the mappings alive; the block table points into them.
    _libraries: Vec<Library>,
}

/// A complete translation found in the cache.
struct Cached {
    key: String,
    /// How many learned entry points it was built from.
    translated: usize,
    parts: usize,
}

/// Look for a translation worth reusing, and list the keys that are not.
///
/// A translation is complete only if its `<key>.ok` marker exists; anything
/// else in the directory is debris from an interrupted build.
fn scan_cache(cache: &Path, prefix: &str, known_count: usize) -> (Option<Cached>, Vec<String>) {
    let mut complete: Vec<Cached> = Vec::new();
    let Ok(entries) = std::fs::read_dir(cache) else {
        return (None, Vec::new());
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(key) = name.strip_suffix(".ok") else {
            continue;
        };
        if !key.starts_with(prefix) {
            continue;
        }
        let parts: usize = std::fs::read_to_string(entry.path())
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0);
        let translated: usize = key.rsplit('-').next().and_then(|n| n.parse().ok()).unwrap_or(0);
        if parts > 0 {
            complete.push(Cached {
                key: key.to_string(),
                translated,
                parts,
            });
        }
    }

    // Keep the one built from the most knowledge; everything else goes.
    // Staleness is not a reason to ignore it: a translation built before the
    // last few entry points were learned is still a correct translation of
    // everything in it, and playing at 99% native while a better one is
    // built behind the game beats interpreting for forty seconds. The caller
    // compares `translated` with what is known now and decides whether to
    // start that build.
    let _ = known_count;
    let best = complete
        .iter()
        .enumerate()
        .max_by_key(|(_, c)| c.translated)
        .map(|(i, _)| i);
    let mut stale: Vec<String> = Vec::new();
    let mut chosen = None;
    for (i, c) in complete.into_iter().enumerate() {
        if Some(i) == best {
            chosen = Some(c);
        } else {
            stale.push(c.key);
        }
    }
    (chosen, stale)
}

/// Delete this game's cached translations except `keep`, along with any
/// build debris. Other games are left alone.
///
/// With `keep` as None only the unusable go: pieces from an interrupted
/// build, and translations built by a recipe this version no longer
/// produces, which would otherwise sit there for ever - 439 MB of a phone
/// went that way before this existed.
fn sweep(cache: &Path, sha16: &str, current_prefix: &str, keep: Option<&str>) {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    let game = format!("{sha16}-");
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(&game) {
            // Another game's translation. The cache holds one game at a
            // time: nine measured games come to 630 MiB, and a phone should
            // not spend that on titles the player has moved on from. Coming
            // back to one costs the first-run wait again, which is a wait
            // the player chose by switching games - and the save, the save
            // states and the label file, the things that cannot be rebuilt,
            // are all keyed by image hash and kept.
            let _ = std::fs::remove_file(entry.path());
            continue;
        }
        let key = name.split(".p").next().unwrap_or(&name).trim_end_matches(".ok");
        let doomed = name.ends_with(".part")
            || !name.starts_with(current_prefix)
            || keep.is_some_and(|keep| key != keep)
            || orphan(cache, &name);
        if doomed {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// A `.so` piece whose translation never got its completion marker.
fn orphan(cache: &Path, name: &str) -> bool {
    let Some(key) = name.split(".p").next() else {
        return false;
    };
    name.ends_with(".so") && !cache.join(format!("{key}.ok")).is_file()
}

/// A translation being built on another thread while the game is played.
struct Pending {
    done: Arc<AtomicBool>,
    result: Arc<Mutex<Option<Result<(String, usize), String>>>>,
}

pub struct Engine {
    m: Box<Machine>,
    root: PathBuf,
    sha: String,
    rom_len: usize,
    title: String,
    code: String,
    native: Option<Native>,
    pixels: Vec<u32>,
    audio: Vec<i16>,
    /// Where the interpreter had to take over, and how often: the input to
    /// the next translation.
    misses: HashMap<u32, u64>,
    autosave: Autosave,
    pub frames: u64,
    pub native_blocks: u64,
    pub fallback_steps: u64,
    pub emulated_ms: f64,
    save_bytes: usize,
    pending: Option<Pending>,
    /// For the live speed readout: when it was last asked, and at what frame.
    stat_mark: Instant,
    stat_frames: u64,
}

/// A Game Boy Advance refreshes at 59.7275 Hz, not 60. The difference is a
/// frame every 3.7 seconds, which is exactly the sort of thing that sounds
/// like a stutter when something assumes otherwise.
const GBA_HZ: f64 = 59.7275;

impl Engine {
    /// Open an image. `root` is the app's private storage; the image must
    /// already be a real file there, because its label file lives beside it.
    pub fn load(rom_path: &Path, root: &Path) -> Result<Engine, String> {
        set_status("loading", "reading the cartridge".into(), 0, 1);
        let rom = std::fs::read(rom_path).map_err(|e| format!("{}: {e}", rom_path.display()))?;
        if rom.len() < 0xC0 {
            return Err(format!(
                "{} is {} bytes: too small to be a GBA image",
                rom_path.display(),
                rom.len()
            ));
        }
        let sha = crate::rom_sha256(&rom);
        let rom_len = rom.len();
        let header = |range: std::ops::Range<usize>| {
            String::from_utf8_lossy(&rom[range])
                .trim_end_matches(['\0', ' '])
                .to_string()
        };
        let title = header(0xA0..0xAC);
        let code = header(0xAC..0xB0);

        for dir in ["cache", "saves", "states", "labels"] {
            let p = root.join(dir);
            std::fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        }

        labels::migrate(root, rom_path, &sha);

        let mut m = Box::new(Machine::new(rom));
        let save_path = saves::path(root, &sha);
        let save_bytes = saves::load(&mut m, &save_path).unwrap_or(0);
        let initial = m.bus.save_data().map(|d| d.to_vec());
        let autosave = Autosave::new(save_path, initial.as_deref());

        Ok(Engine {
            m,
            root: root.to_path_buf(),
            sha,
            rom_len,
            title,
            code,
            native: None,
            pixels: vec![0; video::PIXELS],
            audio: Vec::with_capacity(2048),
            misses: HashMap::new(),
            autosave,
            frames: 0,
            native_blocks: 0,
            fallback_steps: 0,
            emulated_ms: 0.0,
            save_bytes,
            pending: None,
            stat_mark: Instant::now(),
            stat_frames: 0,
        })
    }

    /// Translate the game, or load a translation made earlier. Blocking and
    /// slow on a first run (M0: 8 s for FFTA, 22 s for Fire Emblem 6), so the
    /// caller runs it off the UI thread and polls [`status_line`].
    ///
    /// Failure here is not fatal: the engine falls back to the interpreter,
    /// which is correct, just slower. A game that cannot be translated should
    /// still be playable.
    pub fn prepare(&mut self) -> Result<(), String> {
        let known = labels::load(&self.root, &self.sha, self.rom_len);
        let known_count = known.rom.len();
        let cache = self.root.join("cache");
        std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
        let prefix = format!("{}-r{RECIPE}-", &self.sha[..16]);
        let key = format!("{prefix}{:016x}-{known_count}", labels::digest(&known));

        // Translations built by an older recipe can never be used again, so
        // they go before anything else does - along with the debris of any
        // build that was interrupted.
        sweep(&cache, &self.sha[..16], &prefix, None);

        let (reuse, _) = scan_cache(&cache, &prefix, known_count);

        if let Some(found) = reuse {
            sweep(&cache, &self.sha[..16], &prefix, Some(&found.key));
            set_status("loading", "loading this game's translation".into(), 0, 1);
            let t0 = Instant::now();
            match self.open_parts(&cache, &found.key, found.parts) {
                Ok(blocks) => {
                    let learned = known_count.saturating_sub(found.translated);
                    let worth_rebuilding = learned >= RETRANSLATE_AFTER;
                    set_status(
                        "ready",
                        format!(
                            "{blocks} translated blocks in {} pieces, loaded in {} ms{}",
                            found.parts,
                            t0.elapsed().as_millis(),
                            match (learned, worth_rebuilding) {
                                (0, _) => String::new(),
                                (n, false) => format!(" ({n} newly learned sites interpreted for now)"),
                                (n, true) => format!(
                                    " ({n} sites learned since; a better translation is being built while you play)"
                                ),
                            }
                        ),
                        1,
                        1,
                    );
                    if worth_rebuilding {
                        // The game is already running at full speed on this
                        // translation. The new one only has to be better, so
                        // it is built behind the game and swapped in when it
                        // is ready - nobody waits for it.
                        self.start_build(&cache, &prefix, &key, &known)?;
                    }
                    return Ok(());
                }
                Err(e) => {
                    // Truncated or mismatched: drop it and translate again.
                    sweep(&cache, &self.sha[..16], &prefix, Some("none"));
                    self.native = None;
                    set_status("profiling", format!("rebuilding translation ({e})"), 0, 1);
                }
            }
        }

        // Nothing usable on disk. Rather than make the player watch a
        // progress bar for the best part of a minute, the game starts now -
        // interpreted, which is correct and on this phone already faster
        // than the hardware - and the translation is built alongside it,
        // swapped in the moment it is ready.
        self.start_build(&cache, &prefix, &key, &known)?;
        set_status(
            "interpreting",
            "playing while the game is translated".into(),
            0,
            1,
        );
        Ok(())
    }

    /// Translate on another thread while the game runs on this one.
    ///
    /// The thread owns its own copy of the image and talks back through
    /// [`Pending`]; [`Engine::collect_pending`] installs the result at a
    /// frame boundary.
    fn start_build(
        &mut self,
        cache: &Path,
        prefix: &str,
        key: &str,
        known: &recomp_core::labels::Labels,
    ) -> Result<(), String> {
        if self.pending.is_some() {
            return Ok(()); // one is already being built
        }
        let rom = self.m.bus.rom.clone();
        let cache_path = cache.to_path_buf();
        let sha16 = self.sha[..16].to_string();
        let prefix = prefix.to_string();
        let key = key.to_string();
        let known_rom: Vec<u32> = known.rom.iter().copied().collect();
        let done = Arc::new(AtomicBool::new(false));
        let result: Arc<Mutex<Option<Result<(String, usize), String>>>> =
            Arc::new(Mutex::new(None));
        let (finished, slot) = (done.clone(), result.clone());
        std::thread::Builder::new()
            .name("translate".into())
            .stack_size(16 << 20)
            .spawn(move || {
                let outcome =
                    build_translation(rom, &cache_path, &sha16, &prefix, &key, known_rom);
                if let Ok(mut slot) = slot.lock() {
                    *slot = Some(outcome);
                }
                finished.store(true, Ordering::Release);
            })
            .map_err(|e| format!("translation thread: {e}"))?;
        self.pending = Some(Pending { done, result });
        Ok(())
    }

    /// Install a translation that finished while the game was being played.
    ///
    /// The block table is only a map from guest address to native code, so
    /// nothing about the running machine has to change: the next block
    /// simply arrives somewhere faster.
    fn collect_pending(&mut self) {
        let Some(pending) = &self.pending else { return };
        if !pending.done.load(Ordering::Acquire) {
            return;
        }
        let outcome = pending.result.lock().ok().and_then(|mut slot| slot.take());
        self.pending = None;
        let cache = self.root.join("cache");
        match outcome {
            Some(Ok((key, parts))) => {
                let t0 = Instant::now();
                match self.open_parts(&cache, &key, parts) {
                    Ok(blocks) => set_status(
                        "ready",
                        format!(
                            "{blocks} translated blocks swapped in while playing ({} ms)",
                            t0.elapsed().as_millis()
                        ),
                        1,
                        1,
                    ),
                    Err(e) => set_status("interpreting", format!("could not load: {e}"), 1, 1),
                }
            }
            Some(Err(e)) => set_status("interpreting", e, 1, 1),
            None => set_status("interpreting", "translation thread died".into(), 1, 1),
        }
    }
    /// Map every piece of a translation and merge them into one block table.
    fn open_parts(&mut self, cache: &Path, key: &str, parts: usize) -> Result<usize, String> {
        let mut table: Option<BlockTable> = None;
        let mut libraries = Vec::with_capacity(parts);
        let mut warm_ms = 0.0;
        for i in 0..parts {
            let path = cache.join(format!("{key}.p{i}.so"));
            if self.pending.is_none() {
                warm_ms += crate::host::warm_page_cache(&path);
            }
            let library = unsafe { Library::new(&path) }
                .map_err(|e| format!("dlopen {}: {e}", path.display()))?;
            let blocks = BlockTable::blocks_in(&library)?;
            match &mut table {
                None => table = Some(BlockTable::from_blocks(blocks)),
                Some(table) => table.extend(blocks),
            }
            libraries.push(library);
        }
        let table = table.ok_or("translation has no pieces")?;
        let count = table.len;
        if warm_ms > 200.0 {
            set_status("loading", format!("read {parts} pieces in {warm_ms:.0} ms"), 1, 1);
        }
        self.native = Some(Native {
            table,
            _libraries: libraries,
        });
        Ok(count)
    }

    /// Advance one video frame. `keys` is the GBA key register: active low,
    /// 0x3FF means nothing held.
    pub fn frame(&mut self, keys: u16) {
        self.collect_pending();
        let t0 = Instant::now();
        self.m.bus.keys = keys;
        let stats = match &self.native {
            Some(n) => dispatch::run_frame(
                &mut self.m,
                &n.table,
                MAX_STEPS_PER_FRAME,
                Some(&mut self.misses),
            ),
            None => dispatch::run_frame_interp(&mut self.m, MAX_STEPS_PER_FRAME),
        };
        self.frames += 1;
        self.native_blocks += stats.native;
        self.fallback_steps += stats.fallback;
        self.emulated_ms += t0.elapsed().as_secs_f64() * 1e3;

        video::convert(&self.m.bus.framebuffer, &mut self.pixels);
        self.audio.clear();
        self.audio.extend_from_slice(&self.m.bus.audio_buf);
        self.m.bus.audio_buf.clear();
        let _ = self.autosave.tick(&self.m);
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    pub fn audio(&self) -> &[i16] {
        &self.audio
    }

    /// Persist the save and teach the next translation what this session
    /// learned. Called when the player leaves the game.
    pub fn finish(&mut self) -> Result<usize, String> {
        self.autosave.flush(&self.m)?;
        labels::record(&self.root, &self.sha, self.rom_len, &self.misses)
    }

    /// Put the whole machine in a slot. Cheap enough to do between frames:
    /// half a megabyte of memcpy and one write.
    pub fn save_state(&mut self, slot: u32) -> Result<String, String> {
        let bytes = states::save(&self.m, &self.root, &self.sha, slot, self.frames)?;
        // The battery save goes out too. A state is a snapshot of this
        // session, and a player who takes one and then kills the app should
        // not find the cartridge's own save older than the state is.
        let _ = self.autosave.flush(&self.m);
        Ok(format!("Saved to slot {} ({:.1} MB)", slot + 1, bytes as f64 / 1e6))
    }

    /// Restore a slot. The picture is refreshed here rather than waiting for
    /// the next frame, so the screen changes the moment the player asks.
    pub fn load_state(&mut self, slot: u32) -> Result<String, String> {
        let got = states::load(&mut self.m, &self.root, &self.sha, slot)?;
        video::convert(&self.m.bus.framebuffer, &mut self.pixels);
        // Whatever is still queued belongs to the moment that was just
        // thrown away.
        self.audio.clear();
        self.m.bus.audio_buf.clear();
        Ok(format!("Loaded slot {}", got.slot + 1))
    }

    /// `slot|frames|unix seconds|bytes` per slot, `;` between them, with
    /// zeroes for an empty one. The menu does the wording.
    pub fn state_slots(&self) -> String {
        (0..states::SLOTS)
            .map(|slot| match states::peek(&self.root, &self.sha, slot) {
                Some(s) => format!("{}|{}|{}|{}", s.slot, s.frames, s.when, s.bytes),
                None => format!("{slot}|0|0|0"),
            })
            .collect::<Vec<_>>()
            .join(";")
    }

    /// `title|code|sha|save bytes|blocks|native share` for the UI.
    pub fn info(&self) -> String {
        let dispatches = self.native_blocks + self.fallback_steps;
        let share = if dispatches == 0 {
            0.0
        } else {
            self.native_blocks as f64 * 100.0 / dispatches as f64
        };
        format!(
            "{}|{}|{}|{}|{}|{:.1}",
            self.title,
            self.code,
            &self.sha[..16],
            self.save_bytes,
            self.native.as_ref().map_or(0, |n| n.table.len),
            share
        )
    }

    /// `fps|speed|native share|fallback entry points|RSS MiB` for the live
    /// readout.
    ///
    /// The rate is measured against the wall clock since the last time this
    /// was asked, not averaged over the session. A lifetime average of
    /// emulation throughput cannot see fast-forward at all - skipping the
    /// audio wait does not change what a frame costs, only how often one
    /// happens - and "how fast is the game actually going" is the question
    /// the readout exists to answer.
    pub fn stats(&mut self) -> String {
        let now = Instant::now();
        let elapsed = now.duration_since(self.stat_mark).as_secs_f64();
        let fps = if elapsed > 0.05 {
            (self.frames - self.stat_frames) as f64 / elapsed
        } else {
            0.0
        };
        if elapsed > 0.25 {
            self.stat_mark = now;
            self.stat_frames = self.frames;
        }
        let dispatches = self.native_blocks + self.fallback_steps;
        let share = if dispatches == 0 {
            0.0
        } else {
            self.native_blocks as f64 * 100.0 / dispatches as f64
        };
        format!(
            "{fps:.1}|{:.2}|{share:.1}|{}|{:.0}",
            fps / GBA_HZ,
            self.misses.len(),
            crate::host::rss_kb() as f64 / 1024.0
        )
    }

    /// Emulation throughput over the whole session: how fast this device
    /// *could* run the game, as opposed to how fast it is being allowed to.
    pub fn throughput_fps(&self) -> f64 {
        if self.emulated_ms <= 0.0 {
            0.0
        } else {
            self.frames as f64 * 1e3 / self.emulated_ms
        }
    }
}

/// Profile, analyse and translate, writing the pieces into the cache and
/// returning the key and how many there are.
///
/// Takes no `Engine`: this runs on its own thread while the game is already
/// being played, so it must own everything it touches.
#[allow(clippy::too_many_arguments)]
fn build_translation(
    rom: Vec<u8>,
    cache: &Path,
    sha16: &str,
    prefix: &str,
    key: &str,
    known_rom: Vec<u32>,
) -> Result<(String, usize), String> {
    let window = profile::Window::for_device();
    let prof = profile::run(&rom, None, window, &|done, total, phase| {
        set_status("profiling", phase.describe().into(), done, total);
    });
    set_status(
        "analyzing",
        format!(
            "{} entry points found in {:.0} s",
            prof.seeds.len(),
            prof.ms / 1e3
        ),
        0,
        1,
    );
    let _ = &prof.seed_hits;

    // Entry points worth the storage, plus everything previous sessions
    // found to be hot at run time, which is evidence the profile cannot
    // produce by itself.
    let mut seeds: Vec<u32> = prof
        .seed_hits
        .iter()
        .filter(|(_, &hits)| hits >= SEED_MIN_HITS)
        .map(|(&key, _)| key)
        .collect();
    let cold = prof.seeds.len() - seeds.len();
    seeds.extend(known_rom.iter().copied());
    seeds.sort_unstable();
    seeds.dedup();

    let view = View {
        rom: &rom,
        ewram: None,
        iwram: Some(&prof.iwram),
        bios: None,
    };
    let analysis = analyze::analyze(&view, &seeds);
    let total_blocks = analysis.blocks.len() as u64;
    set_status(
        "compiling",
        format!("{total_blocks} blocks of machine code ({cold} rare ones left out)"),
        0,
        total_blocks,
    );

    let t0 = Instant::now();
    // path_for is called once per slice, which is also how the status
    // line knows which slice is being worked on.
    let slice = std::cell::Cell::new(0usize);
    let built = tcc::compile_shared_parts(
        analysis,
        &view,
        4 << 20,
        PART_INSTRS,
        &|i| {
            slice.set(i + 1);
            cache.join(format!("{key}.p{i}.so.part"))
        },
        &|done, total| {
            set_status(
                "compiling",
                format!("translating to native code, piece {}", slice.get()),
                done as u64,
                total as u64,
            );
        },
    );

    let (parts, report) = match built {
        Ok(result) => result,
        Err(e) => {
            sweep(cache, sha16, prefix, None);
            set_status(
                "interpreting",
                format!("translation failed, interpreting instead: {e}"),
                1,
                1,
            );
            return Err(e);
        }
    };

    for (i, built) in parts.iter().enumerate() {
        let final_path = cache.join(format!("{key}.p{i}.so"));
        std::fs::rename(built, &final_path)
            .map_err(|e| format!("{}: {e}", final_path.display()))?;
    }
    // Written last: its presence is what marks the translation complete,
    // so a process killed mid-build leaves nothing that looks usable.
    std::fs::write(cache.join(format!("{key}.ok")), parts.len().to_string())
        .map_err(|e| format!("{key}.ok: {e}"))?;
    // Only now is the previous translation expendable: had this build
    // failed, it was still the best thing on the phone.
    sweep(cache, sha16, prefix, Some(&key));


    // Read the pieces off storage here rather than on the thread running the
    // game: the page cache is what makes the first seconds after a swap
    // smooth, and a 1.2 second read in the middle of play is a stutter.
    let mut warm_ms = 0.0;
    for i in 0..parts.len() {
        warm_ms += crate::host::warm_page_cache(&cache.join(format!("{key}.p{i}.so")));
    }
    set_status(
        "swapping",
        format!(
            "{:.0} MiB of C compiled in {:.0} s, {} pieces read in {warm_ms:.0} ms",
            report.source_bytes as f64 / (1 << 20) as f64,
            t0.elapsed().as_secs_f64(),
            parts.len()
        ),
        1,
        1,
    );
    Ok((key.to_string(), parts.len()))
}
