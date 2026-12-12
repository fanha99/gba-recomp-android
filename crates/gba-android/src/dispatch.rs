//! Block table + per-frame dispatch loop.
//!
//! Ported from gba-recomp `crates/recomp/src/main.rs` (`BlockTable`,
//! `run_frame_native`), (c) JRickey, MIT OR Apache-2.0. Kept deliberately
//! close to upstream so M0 measures the upstream execution sequence and not
//! a variant of it. Differences from upstream, both for measurement only:
//!   * blocks come from either a dlopen'd library or TinyCC-in-memory,
//!   * fallback *entry* keys are always censused (upstream gates this on
//!     RECOMP_TRACE_FALLBACK) because that census is an M0 deliverable.

use std::collections::HashMap;

use gba_core::capi::{RcgBlock, RT_API};
use gba_core::{Machine, Mode, StepEvent};

pub type BlockFn = extern "C" fn(*const gba_core::capi::RtApi, *mut std::ffi::c_void) -> u32;

const ROM_BASE: u32 = 0x0800_0000;
const IWRAM_BASE: u32 = 0x0300_0000;
const EWRAM_BASE: u32 = 0x0200_0000;

/// Direct-indexed block lookup: keys are `guest address | thumb bit`.
pub struct BlockTable {
    rom: Vec<Option<BlockFn>>,
    iwram: Vec<Option<BlockFn>>,
    ewram: Vec<Option<BlockFn>>,
    bios: Vec<Option<BlockFn>>,
    other: HashMap<u32, BlockFn>,
    pub len: usize,
}

impl BlockTable {
    pub fn from_blocks(blocks: &[RcgBlock]) -> BlockTable {
        let mut rom_max = 0usize;
        for b in blocks {
            let r = b.key.wrapping_sub(ROM_BASE) as usize;
            if r < 0x0200_0000 {
                rom_max = rom_max.max(r + 1);
            }
        }
        let any_ewram = blocks
            .iter()
            .any(|b| (b.key.wrapping_sub(EWRAM_BASE) as usize) < 0x4_0000);
        let any_bios = blocks.iter().any(|b| b.key < 0x4000);
        let mut t = BlockTable {
            rom: vec![None; rom_max],
            iwram: vec![None; 0x8000],
            ewram: vec![None; if any_ewram { 0x4_0000 } else { 0 }],
            bios: vec![None; if any_bios { 0x4000 } else { 0 }],
            other: HashMap::new(),
            len: blocks.len(),
        };
        for b in blocks {
            let r = b.key.wrapping_sub(ROM_BASE) as usize;
            let w = b.key.wrapping_sub(IWRAM_BASE) as usize;
            if (b.key as usize) < t.bios.len() {
                t.bios[b.key as usize] = Some(b.func);
            } else if r < t.rom.len() {
                t.rom[r] = Some(b.func);
            } else if w < t.iwram.len() {
                t.iwram[w] = Some(b.func);
            } else {
                let e = b.key.wrapping_sub(EWRAM_BASE) as usize;
                if e < t.ewram.len() {
                    t.ewram[e] = Some(b.func);
                } else {
                    t.other.insert(b.key, b.func);
                }
            }
        }
        t
    }

    /// Load the table a `-shared` translation library exports.
    /// The block table a translation library exports, borrowed from it.
    pub fn blocks_in(lib: &libloading::Library) -> Result<&[RcgBlock], String> {
        unsafe {
            let blocks: libloading::Symbol<*const RcgBlock> =
                lib.get(b"rcg_blocks").map_err(|e| e.to_string())?;
            let count: libloading::Symbol<*const u64> =
                lib.get(b"rcg_block_count").map_err(|e| e.to_string())?;
            if (*blocks).is_null() || (*count).is_null() {
                return Err("translation library exports no block table".into());
            }
            Ok(std::slice::from_raw_parts(*blocks, **count as usize))
        }
    }

    pub fn load_library(lib: &libloading::Library) -> Result<BlockTable, String> {
        let blocks: &[RcgBlock] = unsafe {
            let blocks: libloading::Symbol<*const RcgBlock> =
                lib.get(b"rcg_blocks").map_err(|e| e.to_string())?;
            let count: libloading::Symbol<*const u64> =
                lib.get(b"rcg_block_count").map_err(|e| e.to_string())?;
            if (*blocks).is_null() || (*count).is_null() {
                return Err("translation library exports no block table".into());
            }
            std::slice::from_raw_parts(*blocks, **count as usize)
        };
        Ok(BlockTable::from_blocks(blocks))
    }

    #[inline(always)]
    pub fn get(&self, key: u32) -> Option<BlockFn> {
        let r = key.wrapping_sub(ROM_BASE) as usize;
        if r < self.rom.len() {
            return self.rom[r];
        }
        let w = key.wrapping_sub(IWRAM_BASE) as usize;
        if w < self.iwram.len() {
            return self.iwram[w];
        }
        let e = key.wrapping_sub(EWRAM_BASE) as usize;
        if e < self.ewram.len() {
            return self.ewram[e];
        }
        if (key as usize) < self.bios.len() {
            return self.bios[key as usize];
        }
        if self.other.is_empty() {
            None
        } else {
            self.other.get(&key).copied()
        }
    }

    /// Fold another library's blocks into the table. A translation is built
    /// in slices to keep its compile within a phone's memory, so the table is
    /// assembled from several libraries at load time.
    pub fn extend(&mut self, blocks: &[RcgBlock]) {
        for b in blocks {
            let r = b.key.wrapping_sub(ROM_BASE) as usize;
            let w = b.key.wrapping_sub(IWRAM_BASE) as usize;
            if r < self.rom.len() {
                self.rom[r] = Some(b.func);
            } else if w < self.iwram.len() {
                self.iwram[w] = Some(b.func);
            } else {
                self.other.insert(b.key, b.func);
            }
        }
        self.len += blocks.len();
    }
}

#[derive(Default)]
pub struct FrameStats {
    pub native: u64,
    pub fallback: u64,
    pub stalled: bool,
}

/// Drive the machine to the next completed frame: translated blocks where
/// available, interpreter elsewhere, interrupt machinery at block edges.
/// `misses` censuses fallback *entry* keys (straight-line continuation
/// inside a fallback run is not an entry — the same discontinuity filter
/// the build profiler uses).
pub fn run_frame(
    m: &mut Machine,
    table: &BlockTable,
    max_steps: u64,
    misses: Option<&mut HashMap<u32, u64>>,
) -> FrameStats {
    let mptr = m as *mut Machine as *mut std::ffi::c_void;
    let mut stats = FrameStats::default();
    let mut misses = misses;
    m.bus.frame_ready = false;
    let mut steps = 0u64;
    let mut fb_prev_end = u32::MAX;
    while !m.bus.frame_ready && steps < max_steps {
        steps += 1;
        if m.bus.halted
            || (!m.bus.real_bios
                && m.cpu.regs[15] == gba_core::machine::IRQ_RETURN_ADDR
                && m.cpu.mode() == Mode::Irq)
            || (m.bus.irq_pending() && !m.cpu.flag(gba_core::cpu::FLAG_I))
        {
            m.step();
            continue;
        }
        let key = m.cpu.regs[15] | m.cpu.thumb() as u32;
        if m.bus.real_bios {
            m.bus.pc_in_bios = key < 0x4000;
        }
        if let Some(h) = m.bus.mp2k.as_deref() {
            if h.active && h.hook_match(key) {
                m.bus.mp2k_frame_hook(key);
            }
        }
        if let Some(g) = m.bus.gax.as_deref() {
            if g.hook_match(key) {
                let r0 = m.cpu.regs[0];
                m.bus.gax_frame_hook(key, r0);
            }
        }
        if let Some(rr) = m.bus.rdrv.as_deref() {
            if rr.hook_match(key) {
                m.bus.rdrv_frame_hook(key);
            }
        }
        match table.get(key) {
            Some(f) => {
                f(&RT_API, mptr);
                stats.native += 1;
                fb_prev_end = u32::MAX;
            }
            None => {
                if let Some(census) = misses.as_mut() {
                    if key & !1 != fb_prev_end && census.len() < 65536 {
                        *census.entry(key).or_insert(0) += 1;
                    }
                }
                fb_prev_end = match m.step() {
                    StepEvent::Instr(i) => i.addr.wrapping_add(i.size()),
                    StepEvent::Idle => u32::MAX,
                };
                stats.fallback += 1;
            }
        }
    }
    stats.stalled = !m.bus.frame_ready;
    stats
}

/// Pure-interpreter frame, the differential oracle.
pub fn run_frame_interp(m: &mut Machine, max_steps: u64) -> FrameStats {
    m.run_frame(max_steps);
    FrameStats {
        native: 0,
        fallback: 0,
        stalled: !m.bus.frame_ready,
    }
}
