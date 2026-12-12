//! Android runtime for upstream gba-recomp.
//!
//! Everything game-specific is absent by design: a title is identified by the
//! SHA-256 of the image the user supplies, and every per-game fact (backup
//! media, discovered entry points, the translation itself) is derived at run
//! time and cached under that hash. No ROM, BIOS or game data ships here.
//!
//! Layering, bottom up:
//!   * [`tcc`] drives libtcc on the device; [`dispatch`] is upstream's block
//!     table and per-frame dispatch loop; [`host`] reports device facts.
//!   * [`profile`] discovers entry points by interpreting the boot, [`labels`]
//!     remembers what a session's interpreter fallbacks found so the next
//!     translation covers them.
//!   * [`saves`] keeps the cartridge's battery save, [`states`] the whole
//!     machine in a file.
//!   * [`engine`] is the whole machine for one game: load, prepare, frame.
//!   * [`jni`] is the only Android-facing surface.

pub mod dispatch;
pub mod engine;
pub mod host;
pub mod labels;
pub mod profile;
pub mod saves;
pub mod states;
pub mod tcc;
pub mod video;

#[cfg(target_os = "android")]
mod jni;

/// Same hex form upstream's `rom_sha256` produces, so an image identifies
/// itself identically here, in gamedb and in label files.
pub fn rom_sha256(rom: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(rom)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Upstream's `demo_keys`: the input the build-time profile drives menus with,
/// and the only input the headless probe uses, so runs are comparable.
/// GBA keys are active-low; 0x3FF is "nothing pressed".
pub fn demo_keys(frame: u64) -> u16 {
    let mut keys = 0x3FFu16;
    let phase = frame % 180;
    if frame >= 240 {
        if phase < 10 {
            keys &= !(1 << 3); // Start
        } else if (60..70).contains(&phase) {
            keys &= !(1 << 0); // A
        }
    }
    keys
}
