//! Save states: the whole machine in a file, four slots per game.
//!
//! The machine's own bytes come from `gba_core::state`; everything here is
//! about the file around them. A state is written to a temporary file and
//! renamed over the old one, the same care the battery save gets: a player
//! who overwrites slot 2 and loses power mid-write must still have either
//! the old slot 2 or the new one, never half of each.
//!
//! The header is readable without the payload, because the menu wants to
//! show what is in each slot and a state is half a megabyte. It also carries
//! the image's hash: a state can only be loaded into the game it came from,
//! and the check has to happen before a byte of it reaches the machine.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gba_core::Machine;

/// How many states one game can hold. Four is enough to park a few places in
/// a long RPG without turning the menu into a file browser.
pub const SLOTS: u32 = 4;

const MAGIC: [u8; 8] = *b"GBARECST";
const VERSION: u16 = 1;
/// magic, version, slot, frames, unix seconds, 64 hex digits of the ROM hash.
const HEADER: usize = 8 + 2 + 2 + 8 + 8 + 64;

/// What a slot holds, from its header alone.
pub struct Slot {
    pub slot: u32,
    /// The game's frame count when the state was taken: how far in it is.
    pub frames: u64,
    /// Wall clock when it was written, in seconds since the epoch.
    pub when: u64,
    pub bytes: usize,
}

pub fn path(root: &Path, sha: &str, slot: u32) -> PathBuf {
    root.join("states").join(format!("{}.s{slot}.state", &sha[..16]))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Write the machine into a slot. Returns the file's size.
pub fn save(
    m: &Machine,
    root: &Path,
    sha: &str,
    slot: u32,
    frames: u64,
) -> Result<usize, String> {
    if slot >= SLOTS {
        return Err(format!("slot {slot}: there are {SLOTS}"));
    }
    let payload = m.save_state()?;
    let mut file = Vec::with_capacity(HEADER + payload.len());
    file.extend_from_slice(&MAGIC);
    file.extend_from_slice(&VERSION.to_le_bytes());
    file.extend_from_slice(&(slot as u16).to_le_bytes());
    file.extend_from_slice(&frames.to_le_bytes());
    file.extend_from_slice(&now().to_le_bytes());
    let hash = sha.as_bytes();
    if hash.len() < 64 {
        return Err("the image's hash is not a SHA-256".into());
    }
    file.extend_from_slice(&hash[..64]);
    file.extend_from_slice(&payload);

    let p = path(root, sha, slot);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = p.with_extension("state.part");
    std::fs::write(&tmp, &file).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(file.len())
}

/// Read a slot's header, or `None` if the slot is empty or unreadable.
pub fn peek(root: &Path, sha: &str, slot: u32) -> Option<Slot> {
    let p = path(root, sha, slot);
    let size = std::fs::metadata(&p).ok()?.len() as usize;
    let bytes = std::fs::read(&p).ok()?;
    let (frames, when, hash) = header(&bytes).ok()?;
    if hash != sha[..64] {
        return None; // another game's state under this name
    }
    Some(Slot { slot, frames, when, bytes: size })
}

fn header(bytes: &[u8]) -> Result<(u64, u64, String), String> {
    if bytes.len() < HEADER {
        return Err("not a save state: too short to hold a header".into());
    }
    if bytes[..8] != MAGIC {
        return Err("not a save state".into());
    }
    let version = u16::from_le_bytes([bytes[8], bytes[9]]);
    if version != VERSION {
        return Err(format!(
            "state is version {version}; this build reads version {VERSION}"
        ));
    }
    let mut n = [0u8; 8];
    n.copy_from_slice(&bytes[12..20]);
    let frames = u64::from_le_bytes(n);
    n.copy_from_slice(&bytes[20..28]);
    let when = u64::from_le_bytes(n);
    let hash = String::from_utf8_lossy(&bytes[28..92]).to_string();
    Ok((frames, when, hash))
}

/// Restore a slot into the machine. The game must be the one the state was
/// taken from; the machine is left untouched if anything fails.
pub fn load(m: &mut Machine, root: &Path, sha: &str, slot: u32) -> Result<Slot, String> {
    if slot >= SLOTS {
        return Err(format!("slot {slot}: there are {SLOTS}"));
    }
    let p = path(root, sha, slot);
    let bytes = std::fs::read(&p).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("slot {} is empty", slot + 1),
        _ => format!("{}: {e}", p.display()),
    })?;
    let (frames, when, hash) = header(&bytes)?;
    if hash != sha[..64] {
        return Err("that state was taken from a different game".into());
    }
    m.load_state(&bytes[HEADER..])?;
    Ok(Slot { slot, frames, when, bytes: bytes.len() })
}
