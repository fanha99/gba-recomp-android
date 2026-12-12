//! Profile-guided discovery: interpret the boot and record where code is.
//!
//! Two things come out of a profile — the control-transfer targets the
//! interpreter actually saw, and the RAM image at the end of the run. Games
//! copy hot code (IRQ handlers, sound mixers) into IWRAM at boot, so the
//! bytes exist in the cartridge but execute from RAM; the snapshot is what
//! the translation of those addresses is built from, and upstream's content
//! guards check it at run time.
//!
//! The window length is the single most consequential setting in this file.
//! M0 measured it: a fixed 240-frame window left Fire Emblem 6 at 3.1% native
//! and *slower than the plain interpreter*, because the demo input only starts
//! at frame 240, so the profile never left the intro and the game had not
//! installed its IWRAM routines yet. Widening to 1200 frames took it to 81.1%.
//!
//! Upstream's answer is to profile until the title's soundtrack is playing,
//! plus a margin. That was tried here and measured: on Fire Emblem 6 the music
//! starts at frame 260, during the intro, so the window closes at 380 frames
//! with 10 861 blocks and the game runs at 53% native in its own menus. The
//! soundtrack says the title screen is up; it does not say the profile has
//! seen the code.
//!
//! So the stop condition is the direct one - keep going while the run is
//! still finding entry points it has never seen, and stop once it has found
//! nothing new for `patience` frames. Audio engagement is kept as a floor
//! (do not stop before the game is actually up) and `max_frames` as a
//! ceiling. It costs more time once, and the result is cached per image.

use std::collections::BTreeMap;
use std::time::Instant;

use gba_core::{Machine, StepEvent};

/// How long to profile. `fixed` reproduces a plain N-frame window.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub min_frames: u64,
    pub max_frames: u64,
    /// Stop once this many frames have passed with no new entry point.
    pub patience: u64,
    /// Hard step budget, so a title that never completes a frame still ends.
    pub max_steps: u64,
}

impl Default for Window {
    fn default() -> Self {
        Window {
            min_frames: 240,
            max_frames: 1800,
            patience: 240,
            max_steps: 200_000_000,
        }
    }
}

impl Window {
    /// The ceiling this device can afford.
    ///
    /// Translating is the memory-hungry part, though far less so since it
    /// was sliced into separately linked libraries: Fire Emblem 6 profiled
    /// for the full 1800 frames yields 42 362 blocks and now peaks at 143 MiB
    /// in the probe and 289 MiB in the app, against 645 and 806 MiB when it
    /// was built as one library. The thresholds below leave roughly a
    /// two-fold margin over that, because being killed mid-compile wastes
    /// everything, while a shorter window merely means more interpreter -
    /// and the label file claws that coverage back over the next sessions.
    pub fn for_device() -> Window {
        let available_mib = crate::host::mem_available_kb() / 1024;
        let max_frames = match available_mib {
            0 => 1200,          // unknown: upstream's middle ground
            m if m >= 700 => 1800,
            m if m >= 450 => 1200,
            m if m >= 300 => 600,
            _ => 300,
        };
        Window {
            max_frames,
            ..Window::default()
        }
    }

    /// Exactly `frames` frames, whatever is or is not being discovered: what
    /// the probe uses to compare runs.
    pub fn fixed(frames: u64) -> Window {
        Window {
            min_frames: frames,
            max_frames: frames,
            patience: u64::MAX,
            ..Window::default()
        }
    }
}

pub struct Profile {
    /// Entry points, `guest address | thumb bit`: ROM and IWRAM only.
    pub seeds: Vec<u32>,
    /// How often each entry point was reached during the profile. Boot and
    /// one-shot code is reached once; the game's working set, thousands of
    /// times. Translating is paid for per instruction, so this is what says
    /// which entry points are worth the storage.
    pub seed_hits: BTreeMap<u32, u32>,
    pub iwram: Vec<u8>,
    pub ewram: Vec<u8>,
    pub frames: u64,
    pub ms: f64,
    /// Frame the soundtrack was first heard on, if it was.
    pub audio_from: Option<u64>,
    /// Frame the last previously unseen entry point turned up on.
    pub last_discovery: u64,
    /// Frames actually profiled, counted from cartridge handoff.
    pub game_frames: u64,
}

/// What the profile is waiting for, for a progress line.
pub enum Phase {
    Booting,
    Listening,
    Exploring,
    Settling,
}

impl Phase {
    pub fn describe(&self) -> &'static str {
        match self {
            Phase::Booting => "powering on the cartridge",
            Phase::Listening => "running the intro, waiting for the game to start",
            Phase::Exploring => "finding the game's code",
            Phase::Settling => "no new code for a while - wrapping up",
        }
    }
}

/// Interpret the boot and report what was found. `progress` is called at most
/// once per frame with (frames done, frames estimated, phase).
pub fn run(
    rom: &[u8],
    sav: Option<&[u8]>,
    window: Window,
    progress: &dyn Fn(u64, u64, &Phase),
) -> Profile {
    let start = Instant::now();
    let mut m = Machine::new(rom.to_vec());
    if let Some(bytes) = sav {
        m.bus.load_save_data(bytes);
    }
    let mut seeds: BTreeMap<u32, u32> = BTreeMap::new();
    let mut prev_end = 0u32;
    let mut steps = 0u64;
    let mut last_frame = u64::MAX;
    // Audio engagement means output that *changes*: a constant bias level is
    // still silence, and FIFO priming pushes zeros.
    let mut audio_from: Option<u64> = None;
    let mut audio_base: Option<i16> = None;
    let mut last_discovery = 0u64;
    // Reported at the end: how long the window actually turned out to be.
    let mut game_frames;
    // Frames are counted from cartridge handoff, not power-on: under a real
    // BIOS the boot animation would otherwise consume the whole window.
    let mut cart_frame0: Option<u64> = None;

    loop {
        if cart_frame0.is_none() && m.cpu.regs[15] >= 0x0800_0000 {
            cart_frame0 = Some(m.bus.frames);
        }
        game_frames = cart_frame0.map_or(0, |first| m.bus.frames - first);
        let quiet = game_frames.saturating_sub(last_discovery) >= window.patience;
        let done = cart_frame0.is_some()
            && (game_frames >= window.max_frames
                || (quiet && audio_from.is_some() && game_frames >= window.min_frames));
        if done || steps >= window.max_steps {
            break;
        }
        steps += 1;

        if m.bus.frames != last_frame {
            last_frame = m.bus.frames;
            m.bus.keys = crate::demo_keys(game_frames);
            if cart_frame0.is_none() {
                m.bus.audio_buf.clear();
                audio_base = None;
            } else if audio_from.is_none() && !m.bus.audio_buf.is_empty() {
                let base = *audio_base.get_or_insert(m.bus.audio_buf[0]);
                if m.bus.audio_buf.iter().any(|&sample| sample != base) {
                    audio_from = Some(game_frames);
                }
                m.bus.audio_buf.clear();
            } else {
                // Nothing consumes audio during a profile; the buffer
                // self-caps but clearing it keeps the run cheap.
                m.bus.audio_buf.clear();
            }
            // The end is genuinely unknown until discovery stops, so the
            // ceiling is reported as the total rather than a guess that would
            // have to walk backwards.
            let phase = match (audio_from, game_frames.saturating_sub(last_discovery)) {
                (None, _) if game_frames < 90 => Phase::Booting,
                (None, _) => Phase::Listening,
                (Some(_), idle) if idle * 2 >= window.patience => Phase::Settling,
                (Some(_), _) => Phase::Exploring,
            };
            progress(game_frames, window.max_frames.max(1), &phase);
        }

        // ROM targets are immutable and need no guard; IWRAM targets are
        // content-guarded at execution. EWRAM is left out: it commonly holds
        // streamed overlays, where the guard is pure overhead.
        let end = match m.step() {
            StepEvent::Instr(instr) => Some(instr.addr.wrapping_add(instr.size())),
            StepEvent::Idle => None,
        };
        let pc = m.cpu.regs[15];
        let seedable = pc >> 24 == 3 || (0x08..=0x0D).contains(&(pc >> 24));
        if pc != prev_end && seedable {
            let hits = seeds.entry(pc | m.cpu.thumb() as u32).or_insert(0);
            *hits += 1;
            if *hits == 1 {
                last_discovery = game_frames;
            }
        }
        if let Some(e) = end {
            prev_end = e;
        }
    }

    Profile {
        seeds: seeds.keys().copied().collect(),
        seed_hits: seeds,
        iwram: m.bus.iwram.clone(),
        ewram: m.bus.ewram.clone(),
        frames: m.bus.frames,
        ms: start.elapsed().as_secs_f64() * 1e3,
        audio_from,
        last_discovery,
        game_frames,
    }
}
