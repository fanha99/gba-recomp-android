//! Remembering what a session learned.
//!
//! The profile cannot reach everything: code behind a menu the demo input
//! never opens, a battle the intro never starts, a cutscene halfway through
//! the game. Those addresses show up at run time as interpreter fallbacks,
//! and M0 measured them — Fire Emblem 6 spent 19% of its dispatches in the
//! interpreter, concentrated in a few ROM entry points.
//!
//! So each session writes down where it actually fell back, in the same v1
//! label format upstream's tools read and write, next to the image as
//! `<rom>.labels`. The next translation seeds from it and covers that code.
//! Playing the game teaches the translator the game, which is the only way a
//! generic port can reach the coverage a hand-tuned single-game port gets.
//!
//! Only ROM entry points are persisted. IWRAM addresses are meaningless
//! without the RAM image they were observed in, and the profile captures that
//! fresh every time anyway.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use recomp_core::labels::Labels;

/// Ignore an address the interpreter hit only a handful of times: it is
/// probably a one-off, and every seed costs translation time and memory.
pub const MIN_HITS: u64 = 64;

pub fn path(rom_path: &Path) -> PathBuf {
    let mut s = rom_path.as_os_str().to_os_string();
    s.push(".labels");
    PathBuf::from(s)
}

/// Load what previous sessions recorded. Returns empty labels when there is
/// no file, or when the file belongs to a different image.
pub fn load(rom_path: &Path, sha: &str, rom_len: usize) -> Labels {
    let p = path(rom_path);
    if !p.is_file() {
        return Labels::default();
    }
    Labels::load(&p, sha, rom_len).unwrap_or_default()
}

/// Merge this session's fallback census into the file. Returns how many
/// addresses are newly known.
pub fn record(
    rom_path: &Path,
    sha: &str,
    rom_len: usize,
    misses: &HashMap<u32, u64>,
) -> Result<usize, String> {
    let mut labels = load(rom_path, sha, rom_len);
    let before = labels.rom.len();
    for (&key, &hits) in misses {
        if hits < MIN_HITS {
            continue;
        }
        let addr = key & !1;
        if (0x08..=0x0D).contains(&(addr >> 24)) && (addr & !1) as usize - 0x0800_0000 < rom_len {
            labels.rom.insert(key);
        }
    }
    let added = labels.rom.len() - before;
    if added > 0 {
        labels.save(&path(rom_path), sha)?;
    }
    Ok(added)
}

/// The cache key component that says which label set a translation was built
/// from, so recording new addresses invalidates the cached library instead of
/// silently reusing one that lacks them.
pub fn digest(labels: &Labels) -> u64 {
    labels.digest(None)
}
