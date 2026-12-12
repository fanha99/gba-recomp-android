# gba-recomp-android (working name)

A multi-game Android port of GBA static recompilation: upstream
[gba-recomp](https://github.com/JRickey/gba-recomp)'s engine, the Android host
layer approach proven by [FFTARecomp](https://github.com/Jorge262007/FFTARecomp),
and no per-game patching.

**Status: M0 passed — proceeding to M1.** On a Redmi Note 7 (Snapdragon 660,
Android 15), Fire Emblem 6 recompiles *on the phone* in 22 s and runs at 3.8x
real hardware with output bit-identical to the interpreter; the cached object
reloads in 2.2 s. Full numbers and the one real finding (profile window drives
coverage) in [docs/M0.md](docs/M0.md). Nothing is playable yet — no UI, audio
or input.

```sh
python scripts/host_smoke.py          # correctness gate, no phone needed
python scripts/build_m0.py            # cross-build for arm64 + libtcc.so
python scripts/run_device.py --rom <image>   # the actual measurement
```

## Layout

| Path | What it is |
|---|---|
| `vendor/gba-recomp` | upstream engine, pinned submodule, unmodified |
| `crates/m0-probe` | headless on-device probe (M0) |
| `scripts/` | cross-build, TinyCC build, host gate, device runner |
| `tools/make_test_rom.py` | our own 512-byte test image, so no game is needed to smoke-test |
| `docs/` | milestone notes and measurements |

Clone with submodules:

```sh
git clone --recurse-submodules <this repo>
# or, in an existing clone
git submodule update --init --depth 1
```

## Licensing and content

* Our code: MIT OR Apache-2.0, matching upstream.
* `vendor/gba-recomp`: MIT OR Apache-2.0 (c) JRickey. Unmodified.
* Code adapted from FFTARecomp (MIT, (c) Jorge262007) is marked per file —
  currently `crates/m0-probe/src/tcc.rs`.
* TinyCC: LGPL-2.1-or-later, built as a replaceable shared object loaded at
  runtime, never statically linked; unmodified source and build settings are
  staged beside the binary by `scripts/tinycc_android.py`.
* **No ROM, BIOS or game data is included or downloaded.** You supply your own
  legally obtained image; the translation it produces is a derivative of that
  image and is not distributable.
