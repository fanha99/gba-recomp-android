//! Battery-backed save persistence.
//!
//! The media type is whatever `gba_core::backup::detect` found in the image,
//! so nothing here is per-game. Writes are cheap but not free (a 128 KiB flash
//! image on eMMC), so the file is only rewritten when its contents actually
//! changed, and never more often than [`MIN_INTERVAL`]. The write goes to a
//! temporary file and is renamed over the old one: a save is the one thing in
//! this project a user cannot regenerate, so it must not be left half-written
//! if the process dies mid-write.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gba_core::Machine;

const MIN_INTERVAL: Duration = Duration::from_secs(4);

pub fn path(root: &Path, sha: &str) -> PathBuf {
    root.join("saves").join(format!("{sha}.sav"))
}

/// Restore a previous session. A missing file is the normal first-run case.
pub fn load(m: &mut Machine, p: &Path) -> Option<usize> {
    let bytes = std::fs::read(p).ok()?;
    m.bus.load_save_data(&bytes);
    Some(bytes.len())
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

/// Writes the cartridge's save storage out when it changes.
pub struct Autosave {
    path: PathBuf,
    last_write: Instant,
    last_hash: u64,
    pub writes: u64,
}

impl Autosave {
    /// `initial` is the save data as loaded, so an untouched game never
    /// rewrites the file it just read.
    pub fn new(path: PathBuf, initial: Option<&[u8]>) -> Autosave {
        Autosave {
            path,
            last_write: Instant::now(),
            last_hash: initial.map_or(0, fnv1a),
            writes: 0,
        }
    }

    /// Call once per frame; writes at most every [`MIN_INTERVAL`].
    pub fn tick(&mut self, m: &Machine) -> Result<bool, String> {
        if self.last_write.elapsed() < MIN_INTERVAL {
            return Ok(false);
        }
        self.last_write = Instant::now();
        self.flush(m)
    }

    /// Write now if the contents differ from what is on disk.
    pub fn flush(&mut self, m: &Machine) -> Result<bool, String> {
        let Some(data) = m.bus.save_data() else {
            return Ok(false); // cartridge has no backup media
        };
        let hash = fnv1a(data);
        if hash == self.last_hash {
            return Ok(false);
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let tmp = self.path.with_extension("sav.part");
        std::fs::write(&tmp, data).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))?;
        self.last_hash = hash;
        self.writes += 1;
        self.last_write = Instant::now();
        Ok(true)
    }
}
