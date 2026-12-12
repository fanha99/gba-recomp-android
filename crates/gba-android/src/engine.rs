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
use std::sync::Mutex;
use std::time::Instant;

use gba_core::Machine;
use libloading::Library;
use recomp_core::analyze::{self, View};

use crate::dispatch::{self, BlockTable};
use crate::saves::{self, Autosave};
use crate::tcc::{self, NativeCode};
use crate::{labels, profile, video};

/// Bumped whenever anything that shapes a translation changes - the profile
/// rule, the seeding, the emitted C. It is part of the cache key, because a
/// library built by an older recipe is still perfectly loadable and would
/// otherwise be reused forever, silently withholding the improvement.
const RECIPE: u32 = 2;

/// How many newly learned entry points justify translating the game again.
///
/// Every session teaches the engine something, and acting on each lesson
/// immediately would mean a 50 s rebuild after every five minutes of play -
/// a punishing trade for a percent of coverage. So a translation is kept
/// until the label file has grown by this much, and the sites learned in
/// between are simply interpreted, which is what they were anyway.
const RETRANSLATE_AFTER: usize = 32;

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
    /// Keeps the mapping alive; the block table points into it.
    _lib: Option<Library>,
    _code: Option<NativeCode>,
}

pub struct Engine {
    m: Box<Machine>,
    rom_path: PathBuf,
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
}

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

        for dir in ["cache", "saves"] {
            let p = root.join(dir);
            std::fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        }

        let mut m = Box::new(Machine::new(rom));
        let save_path = saves::path(root, &sha);
        let save_bytes = saves::load(&mut m, &save_path).unwrap_or(0);
        let initial = m.bus.save_data().map(|d| d.to_vec());
        let autosave = Autosave::new(save_path, initial.as_deref());

        Ok(Engine {
            m,
            rom_path: rom_path.to_path_buf(),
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
        let known = labels::load(&self.rom_path, &self.sha, self.rom_len);
        let known_count = known.rom.len();
        let prefix = format!("{}-r{RECIPE}-", &self.sha[..16]);
        let key = format!("{prefix}{:016x}-{known_count}", labels::digest(&known));
        let cache = self.root.join("cache");
        let so = cache.join(format!("{key}.so"));

        // Is there a translation close enough to what we know now to keep?
        let mut reuse: Option<(PathBuf, usize)> = None;
        let mut stale: Vec<PathBuf> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&cache) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(rest) = name.strip_prefix(&prefix) else {
                    continue;
                };
                let translated: usize = rest
                    .trim_end_matches(".so")
                    .rsplit('-')
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                let fresh_enough = known_count.saturating_sub(translated) < RETRANSLATE_AFTER;
                match (&reuse, fresh_enough) {
                    (None, true) => reuse = Some((entry.path(), translated)),
                    (Some((_, best)), true) if translated > *best => {
                        if let Some((old, _)) = reuse.replace((entry.path(), translated)) {
                            stale.push(old);
                        }
                    }
                    _ => stale.push(entry.path()),
                }
            }
        }
        // Translations are 150-300 MB each; keeping superseded ones would
        // fill the phone for no benefit.
        for path in stale {
            let _ = std::fs::remove_file(path);
        }

        if let Some((path, translated)) = reuse {
            let so = path;
            set_status("loading", "loading this game's translation".into(), 0, 1);
            let t0 = Instant::now();
            match self.open_library(&so) {
                Ok(blocks) => {
                    let learned = known_count.saturating_sub(translated);
                    set_status(
                        "ready",
                        format!(
                            "{blocks} translated blocks, loaded in {} ms{}",
                            t0.elapsed().as_millis(),
                            if learned > 0 {
                                format!(" ({learned} newly learned sites interpreted for now)")
                            } else {
                                String::new()
                            }
                        ),
                        1,
                        1,
                    );
                    return Ok(());
                }
                Err(e) => {
                    // A truncated or mismatched cache file is recoverable:
                    // drop it and translate again.
                    let _ = std::fs::remove_file(&so);
                    set_status("profiling", format!("rebuilding translation ({e})"), 0, 1);
                }
            }
        }

        let window = profile::Window::for_device();
        let prof = profile::run(
            &self.m.bus.rom,
            None,
            window,
            &|done, total, phase| {
                set_status("profiling", phase.describe().into(), done, total);
            },
        );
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

        let mut seeds = prof.seeds.clone();
        seeds.extend(known.rom.iter().copied());
        seeds.sort_unstable();
        seeds.dedup();

        let view = View {
            rom: &self.m.bus.rom,
            ewram: None,
            iwram: Some(&prof.iwram),
            bios: None,
        };
        let analysis = analyze::analyze(&view, &seeds);
        let total_blocks = analysis.blocks.len() as u64;
        set_status(
            "compiling",
            format!("{total_blocks} blocks of machine code"),
            0,
            total_blocks,
        );

        let t0 = Instant::now();
        let part = so.with_extension("so.part");
        let report = tcc::compile_shared(
            &analysis,
            &view,
            4 << 20,
            &part,
            &|done, total| {
                set_status(
                    "compiling",
                    "translating to native code".into(),
                    done as u64,
                    total as u64,
                );
            },
        );
        match report {
            Ok(report) => {
                std::fs::rename(&part, &so).map_err(|e| format!("{}: {e}", so.display()))?;
                let blocks = self.open_library(&so)?;
                set_status(
                    "ready",
                    format!(
                        "{blocks} blocks from {:.0} MiB of C in {:.0} s",
                        report.source_bytes as f64 / (1 << 20) as f64,
                        t0.elapsed().as_secs_f64()
                    ),
                    1,
                    1,
                );
                Ok(())
            }
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                set_status(
                    "interpreting",
                    format!("translation failed, interpreting instead: {e}"),
                    1,
                    1,
                );
                Err(e)
            }
        }
    }

    fn open_library(&mut self, so: &Path) -> Result<usize, String> {
        let warm = crate::host::warm_page_cache(so);
        if warm > 200.0 {
            set_status("loading", format!("reading the translation ({warm:.0} ms)"), 1, 1);
        }
        let lib =
            unsafe { Library::new(so) }.map_err(|e| format!("dlopen {}: {e}", so.display()))?;
        let table = BlockTable::load_library(&lib)?;
        let blocks = table.len;
        self.native = Some(Native {
            table,
            _lib: Some(lib),
            _code: None,
        });
        Ok(blocks)
    }

    /// Advance one video frame. `keys` is the GBA key register: active low,
    /// 0x3FF means nothing held.
    pub fn frame(&mut self, keys: u16) {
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
        labels::record(&self.rom_path, &self.sha, self.rom_len, &self.misses)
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

    /// `fps|native share|fallback entry points|peak RSS MiB`, for the overlay
    /// that tells us whether a given game is actually healthy on a device.
    pub fn stats(&self) -> String {
        let fps = if self.emulated_ms <= 0.0 {
            0.0
        } else {
            self.frames as f64 * 1e3 / self.emulated_ms
        };
        let dispatches = self.native_blocks + self.fallback_steps;
        let share = if dispatches == 0 {
            0.0
        } else {
            self.native_blocks as f64 * 100.0 / dispatches as f64
        };
        format!(
            "{fps:.1}|{share:.1}|{}|{:.0}",
            self.misses.len(),
            crate::host::rss_kb() as f64 / 1024.0
        )
    }
}
