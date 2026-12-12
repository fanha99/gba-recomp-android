//! RGB555 (what the PPU writes) to RGBA8888 (what GL ES uploads).
//!
//! A 32768-entry table costs 128 KiB and turns the per-pixel work into one
//! load: 38 400 pixels a frame at 60 Hz is 2.3 M conversions a second, and the
//! arithmetic is not worth doing twice.

use std::sync::OnceLock;

pub const WIDTH: usize = 240;
pub const HEIGHT: usize = 160;
pub const PIXELS: usize = WIDTH * HEIGHT;

static TABLE: OnceLock<Box<[u32; 1 << 15]>> = OnceLock::new();

fn table() -> &'static [u32; 1 << 15] {
    TABLE.get_or_init(|| {
        let mut t = Box::new([0u32; 1 << 15]);
        for (color, out) in t.iter_mut().enumerate() {
            // GBA packs blue high, red low. 5 bits to 8 by replicating the
            // top 3, so 31 maps to 255 and the ramp stays even.
            let expand = |v: u32| ((v << 3) | (v >> 2)) & 0xFF;
            let r = expand(color as u32 & 0x1F);
            let g = expand((color as u32 >> 5) & 0x1F);
            let b = expand((color as u32 >> 10) & 0x1F);
            // Little-endian u32 whose bytes are R, G, B, A, which is what
            // GL_RGBA/GL_UNSIGNED_BYTE expects.
            *out = r | (g << 8) | (b << 16) | 0xFF00_0000;
        }
        t
    })
}

/// Convert a whole frame. `out` must hold [`PIXELS`] entries.
pub fn convert(framebuffer: &[u16], out: &mut [u32]) {
    let lut = table();
    for (src, dst) in framebuffer.iter().zip(out.iter_mut()).take(PIXELS) {
        *dst = lut[(*src & 0x7FFF) as usize];
    }
}
