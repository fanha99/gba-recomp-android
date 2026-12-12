# What runs, and how well

Nine commercial images, measured on one phone. No game-specific code exists
anywhere in this project: every number below comes from the same binary doing
the same thing, told only the path to an image.

**No ROM, BIOS or game data is in this repository.** These are the owner's own
images; they were pushed to their own phone and the measurements are all that
came back.

## The table

Phone: `c93e33a`, arm64, big cores pinned. Engine: on-device TinyCC compiling
to shared objects, which is what the app does - not the in-memory engine the
M0 probe defaults to, and not a PC cross-compile. Seed threshold 64 and the
app's own profile rule, again as the app runs them. 1200 frames measured after
the profile.

| Game | ROM | Backup | Blocks | Translation | Native | Speed | Worst frame | Peak RSS |
|---|---|---|---|---|---|---|---|---|
| Doom II | 16 MB | EEPROM | 4 951 | 8.8 MiB | 97.2% | 12.72x | 4.8 ms | 173 MiB |
| Mother 3 (JP) | 32 MB | Flash 64K | 11 797 | 14.0 MiB | 98.8% | 8.29x | 5.4 ms | 191 MiB |
| Fire Emblem 6 | 16 MB | SRAM | 15 363 | 219.2 MiB | 98.0% | 4.48x | 8.6 ms | 137 MiB |
| Castlevania: Aria of Sorrow | 8 MB | SRAM | 14 826 | 16.7 MiB | 98.3% | 3.81x | 8.3 ms | 96 MiB |
| Pokemon Emerald | 16 MB | Flash 128K + RTC | 27 788 | 211.3 MiB | 99.8% | 3.46x | 39.8 ms | 163 MiB |
| F-Zero: GP Legend | 16 MB | SRAM | 9 074 | 17.6 MiB | 99.8% | 3.08x | 62.0 ms | 180 MiB |
| Final Fantasy Tactics Advance | 16 MB | Flash 64K | 39 969 | 38.1 MiB | 99.6% | 2.99x | 12.9 ms | 85 MiB |
| Golden Sun | 8 MB | Flash 64K | 23 912 | 37.6 MiB | 99.6% | 1.64x | 665 ms | 79 MiB |
| Golden Sun: The Lost Age | 16 MB | Flash 64K | 36 251 | 66.7 MiB | 99.7% | 1.21x | 632 ms | 121 MiB |

Speed is against the hardware's 59.7275 Hz, so 1.00x is full speed. Every title
clears it; the question for the two Golden Sun games is how much headroom is
left when the phone is warm.

All four backup media and the GPIO clock chip are covered: EEPROM (Doom II),
SRAM (Fire Emblem, Castlevania, F-Zero), Flash 64K (FFTA, both Golden Suns,
Mother 3), Flash 128K with a real-time clock (Emerald).

## Correctness

The translated run is checked against the interpreter, which is the oracle:
same image, same inputs, framebuffer hashed every 60 frames.

| Check | Result |
|---|---|
| Doom II, phone, 1800 frames | identical over 30 checkpoints |
| F-Zero GP Legend, phone, 1200 frames | identical over 20 checkpoints |
| Golden Sun, PC interpreter vs phone translated, 1800 frames | identical (`a350ff81526f5dc5`) |
| Fire Emblem 6, FFTA (M0, M1) | identical at every shared checkpoint |

No mismatch has been seen on any title, on either machine. Nothing stalled: no
run failed to complete a frame within its step budget.

## What the numbers do not say

* **The measuring harness only presses Start and A** (upstream's `demo_keys`).
  That is enough to get an RPG into its menus, and nowhere near enough to get
  Doom II out of its title screen - its 12.72x is a menu, not a deathmatch.
  A number from a title the harness cannot drive is a lower bound on work and
  an upper bound on speed.
* **One checkpoint hash can be degenerate.** Emerald and Golden Sun: The Lost
  Age produce the same hash at frame 1200 because both are mid-fade and the
  frame is black. The run-long comparisons above are what the correctness
  claim rests on.
* **A measured title is not a finished title.** Sound, input latency and the
  save file are judged by playing, not by `fps`; so far FFTA and Fire Emblem 6
  have been played by hand, the rest only measured.

## The slowest game is not waiting on the compiler

Golden Sun: The Lost Age is the only title near the line, so it was taken
apart. Same image, same inputs, same 1200 frames, same phone:

| What runs the game | Speed | Worst frame |
|---|---|---|
| Interpreter, no translation at all | **1.40x** | 19.6 ms |
| TinyCC on the phone (what the app does) | 1.21x | 632 ms |
| NDK clang `-O2`, cross-compiled on a PC | **1.39x** | 631 ms |

The interpreter is as fast as the best translation. Translating the game's
code buys nothing here, which can only mean the time is going somewhere both
paths share: the emulated hardware - the scanline renderer, the mixer, the
DMA and timer machinery in `gba-core`. Golden Sun draws with effects on most
scanlines, and that cost is the same whoever is executing the guest's
instructions.

So the 1.2x is not the on-device compiler's fault and a better compiler does
not fix it; the headroom is in upstream's renderer. It also sets the honest
expectation for this architecture: static recompilation speeds up the CPU
half of an emulator, and on a title that is PPU-bound, that half is not where
the time is.

The same comparison says something about the stall, too. It is present with
TinyCC *and* with clang `-O2`, and absent from the interpreter - so it is in
the translated dispatch path, not in TinyCC's code quality and not in the
hardware model.

For the record, clang `-O2` compiled all 50 082 blocks of that game into
**17.3 MiB**, against TinyCC's 66.7 MiB for 36 251 blocks.

## Two open problems these nine exposed

**Golden Sun stalls for two thirds of a second.** Both Golden Sun games hit a
665 ms / 632 ms frame and ~37 frames over budget; no other title goes past
62 ms. It is in the translated dispatch path and nowhere else: the same game,
same frames, runs with a worst frame of 19.6 ms under the interpreter on the
same phone, and stalls identically whether the translation came from TinyCC
or from clang `-O2`. Not bisected further.

**Two games cost ten times what the others do to store.** Emerald and Fire
Emblem 6 are 211 and 219 MiB; the other seven are 9 to 67 MiB, 630 MiB for all
nine. Both outliers have about 1.09 million translated instructions where the
rest have 50 000 to 412 000. The storage is TinyCC's doing, not the engine's:
M0 measured the same Fire Emblem 6 translation at **12.7 MiB** when clang
`-O2` compiled it on a PC, roughly twenty times smaller, and 1.45x faster on
FFTA. That one fact is behind both the storage problem and the two titles
under 2x.

**The seed threshold costs the slowest games.** Translating only entry points
the profile hit 64 times or more saves a great deal of storage, but Golden Sun
runs at 1.64x that way against 1.98x when everything the profile saw is
translated - 0.2 points of native share, 21% of the speed, because what is
left behind is inside a hot loop. For the seven games that are under 70 MiB
anyway, the threshold is buying very little. A size budget that only raises
the threshold when a translation would be too large looks better than a fixed
number, and is measurable against this table.

## Reproducing a row

```sh
python scripts/run_device.py --rom <image> --engines tccso --cache \
    --frames 1200 --pin-big --profile-frames 0 "--extra=--seed-hits 64"
```

`--profile-frames 0` is the app's own profile rule; the script's default of 240
is upstream's fixed window and measures something else. Add `interp` to
`--engines` for the correctness comparison.
