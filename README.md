# gba-recomp-android (working name)

A multi-game Android port of GBA static recompilation: upstream
[gba-recomp](https://github.com/JRickey/gba-recomp)'s engine, the Android host
layer approach proven by [FFTARecomp](https://github.com/Jorge262007/FFTARecomp),
and no per-game patching.

**Status: M1 - it plays.** Import any GBA image through the app; it is
translated to native ARM64 *on the phone* and runs. Fire Emblem 6: 49 s the
first time, 236 ms after that, 100% of dispatches native, 2.6-3.0x real time,
output bit-identical to the interpreter. See [docs/M1.md](docs/M1.md) for what
was measured, and [docs/M0.md](docs/M0.md) for how the approach was chosen.

```sh
python scripts/host_smoke.py          # correctness gate, no phone needed
python scripts/build_m0.py            # cross-build for arm64 + libtcc.so
python scripts/run_device.py --rom <image>   # the actual measurement
python scripts/build_apk.py --install        # build and install the app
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
