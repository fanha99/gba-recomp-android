"""Generate a tiny homebrew GBA image to smoke-test the pipeline.

Not a game and not anyone's property: a few dozen hand-encoded ARMv4T words,
written here, that exercise exactly the paths M0 has to prove work after
translation:

  * MMIO reads  (VCOUNT polling, the classic beam race)
  * MMIO writes (DISPCNT) and VRAM writes the PPU then renders (mode 3)
  * a conditional backward branch (the block's own loop edge)
  * BL + `pop {pc}`: a call whose return is an *indirect* branch, which is
    the recompiler's runtime address-lookup path
  * an ARM -> Thumb interworking call (`mov lr, pc` + `bx r3`) and a Thumb
    `bx lr` back, i.e. both ISAs and a mode switch through the same table
  * per-frame changing pixels, so the framebuffer hash is a real function of
    execution and a translation bug shows up as a hash mismatch

Usage: python tools/make_test_rom.py [--out out/smoke.gba]
"""
from pathlib import Path
import argparse
import struct
import sys

ROM_BASE = 0x0800_0000
ENTRY = 0xC0


def arm_imm(value):
    """Encode an ARM data-processing immediate (imm8 rotated right by 2*rot)."""
    for rot in range(16):
        rotated = ((value << (2 * rot)) | (value >> (32 - 2 * rot))) & 0xFFFF_FFFF
        if rotated <= 0xFF:
            return (rot << 8) | rotated
    raise ValueError(f"{value:#x} is not an ARM immediate")


class Assembler:
    """Two-pass: collect words with pending label fixups, then resolve."""

    def __init__(self, origin):
        self.origin = origin
        self.words = []
        self.labels = {}
        self.fixups = []

    @property
    def pc(self):
        return self.origin + 4 * len(self.words)

    def label(self, name):
        self.labels[name] = self.pc

    def word(self, value):
        self.words.append(value & 0xFFFF_FFFF)

    def branch(self, cond, link, target):
        self.fixups.append((len(self.words), cond, link, target))
        self.words.append(0)

    def pc_relative_load(self, rd, target):
        """ldr rd, [pc, #imm12] — imm resolved once the pool address is known."""
        self.fixups.append((len(self.words), "ldr", rd, target))
        self.words.append(0)

    def resolve(self):
        for index, a, b, target in self.fixups:
            at = self.origin + 4 * index
            if a == "ldr":
                offset = self.labels[target] - (at + 8)
                if not 0 <= offset <= 0xFFF:
                    raise ValueError(f"ldr pool too far: {offset}")
                self.words[index] = 0xE59F_0000 | (b << 12) | offset
            else:
                offset = (self.labels[target] - (at + 8)) >> 2
                self.words[index] = (
                    (a << 28) | (0xA << 24) | ((1 << 24) if b else 0) | (offset & 0xFF_FFFF)
                )
        return b"".join(struct.pack("<I", w) for w in self.words)


def program():
    a = Assembler(ROM_BASE + ENTRY)
    MMIO, VRAM = 0x0400_0000, 0x0600_0000

    a.word(0xE3A0_0000 | arm_imm(MMIO))          # mov  r0, #0x04000000
    a.word(0xE3A0_1000 | arm_imm(0x400))         # mov  r1, #0x400
    a.word(0xE381_1003)                          # orr  r1, r1, #3   (mode 3 + BG2)
    a.word(0xE1C0_10B0)                          # strh r1, [r0]     (DISPCNT)
    a.word(0xE3A0_4000 | arm_imm(VRAM))          # mov  r4, #0x06000000
    a.word(0xE3A0_5000)                          # mov  r5, #0       (frame counter)

    a.label("loop")
    a.word(0xE1D0_20B6)                          # ldrh r2, [r0, #6] (VCOUNT)
    a.word(0xE352_0000 | 160)                    # cmp  r2, #160     (first VBlank line)
    a.branch(0x1, False, "loop")                 # bne  loop
    a.branch(0xE, True, "sub")                   # bl   sub
    a.word(0xE285_5001)                          # add  r5, r5, #1
    a.word(0xE1C4_50B0)                          # strh r5, [r4]     (VRAM[0] = frame)
    a.word(0xE1C4_70B2)                          # strh r7, [r4, #2] (VRAM[1] = thumb's value)
    a.branch(0xE, False, "wait")                 # b    wait

    a.label("sub")
    a.word(0xE92D_4000)                          # push {lr}
    a.pc_relative_load(3, "thumb_ptr")           # ldr  r3, [pc, #..] -> thumb|1
    a.word(0xE1A0_E00F)                          # mov  lr, pc       (ARMv4T interworking)
    a.word(0xE12F_FF13)                          # bx   r3           (-> Thumb)
    a.word(0xE8BD_8000)                          # pop  {pc}         (indirect return)

    a.label("thumb_ptr")
    a.fixups.append((len(a.words), "word_label", "thumb", 1))
    a.word(0)

    a.label("thumb")
    # movs r7, #42 ; bx lr — two Thumb halfwords in one little-endian word.
    a.word((0x4770 << 16) | 0x272A)

    a.label("wait")
    a.word(0xE1D0_20B6)                          # ldrh r2, [r0, #6]
    a.word(0xE352_0000)                          # cmp  r2, #0
    a.branch(0x1, False, "wait")                 # bne  wait
    a.branch(0xE, False, "loop")                 # b    loop

    # The data-word fixup is not a branch; handle it before resolve().
    rest = []
    for fixup in a.fixups:
        if fixup[1] == "word_label":
            index, _, target, bit = fixup
            a.words[index] = a.labels[target] | bit
        else:
            rest.append(fixup)
    a.fixups = rest
    return a.resolve()


def build():
    rom = bytearray(0x200)
    code = program()
    rom[ENTRY : ENTRY + len(code)] = code
    # Entry branch at 0x00: b <ENTRY>
    struct.pack_into("<I", rom, 0, 0xEA00_0000 | (((ENTRY - 8) >> 2) & 0xFF_FFFF))
    # Logo area (0x04..0x9F) stays zero: BIOS HLE boots straight to the image.
    rom[0xA0:0xAC] = b"M0SMOKETEST"[:12].ljust(12, b"\0")
    rom[0xAC:0xB0] = b"M0SM"
    rom[0xB0:0xB2] = b"00"
    rom[0xB2] = 0x96
    rom[0xBC] = 0  # version
    total = sum(rom[0xA0:0xBD])
    rom[0xBD] = (0x100 - ((total + 0x19) & 0xFF)) & 0xFF
    return bytes(rom)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out", default="out/smoke.gba")
    args = parser.parse_args()
    data = build()
    path = Path(args.out)
    if not path.is_absolute():
        path = Path(__file__).resolve().parents[1] / path
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    import hashlib

    print(f"{path} — {len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()}")
    words = len(program()) // 4
    print(f"{words} instruction words at {ROM_BASE + ENTRY:#010x}")
