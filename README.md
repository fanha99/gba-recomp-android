# gba-recomp-android (working name)

A multi-game Android port of GBA static recompilation: upstream
[gba-recomp](https://github.com/JRickey/gba-recomp)'s engine, the Android host
layer approach proven by [FFTARecomp](https://github.com/Jorge262007/FFTARecomp),
and no per-game patching.

**Status: M2 - nine games measured, and it keeps your place.** Point the app
at the folder your images live in and play; each one is translated to native
ARM64 *on the phone* the first time, and starts straight away after that.
Save states, battery saves, four slots. Nine commercial games run at 1.2x to
12.7x real time with 97-99.8% of dispatches native and output identical to
the interpreter: [docs/compat.md](docs/compat.md) says what was measured on
each. [docs/M1.md](docs/M1.md) and [docs/M2.md](docs/M2.md) are the milestone
notes, [docs/M0.md](docs/M0.md) is how the approach was chosen, and
[CHANGELOG.md](CHANGELOG.md) is what each release contains.

Building it is one command, with [docs/build.md](docs/build.md) for what that
command needs and how to check the result:

```sh
python scripts/build_apk.py --install        # build and install the app
python scripts/host_smoke.py                 # correctness gate, no phone needed
python scripts/run_device.py --rom <image>   # measure one game on the phone
```

## Layout

| Path | What it is |
|---|---|
| `vendor/gba-recomp` | upstream engine, pinned submodule |
| `patches/` | our changes to that engine, applied to the checkout at build time |
| `crates/m0-probe` | headless on-device probe (M0) |
| `scripts/` | cross-build, TinyCC build, host gate, device runner |
| `tools/make_test_rom.py` | our own 512-byte test image, so no game is needed to smoke-test |
| `scripts/make_icon.py` | re-targets upstream's app icon for Android's densities |
| `docs/` | [how to build it](docs/build.md), [how to cut a release](docs/release.md), milestone notes, and [the compatibility table](docs/compat.md) |

Clone with submodules:

```sh
git clone --recurse-submodules <this repo>
# or, in an existing clone
git submodule update --init --depth 1
```

The build then applies `patches/` to the submodule before compiling anything
(`scripts/patch_vendor.py`, idempotent, run for you by the build scripts).
Upstream is still pinned at its own commit and is never committed to, so
`git submodule update` keeps working; the patches just go on again. There is
one so far: save states, which need the engine's private state - the banked
registers, the timer phases, the PSG - and so cannot be written from outside
it. Run `python scripts/patch_vendor.py --status` to see what is applied.
The same change is also a commit on the submodule's local
`gba-core-save-states` branch, ready to push to a fork of upstream;
[docs/build.md](docs/build.md#publishing) explains when that is worth doing.

## Licensing and content

* Our code: MIT OR Apache-2.0, matching upstream.
* `vendor/gba-recomp`: MIT OR Apache-2.0 (c) JRickey. Patched at build time
  by `patches/`; every change is in that directory to read.
* Code adapted from FFTARecomp (MIT, (c) Jorge262007) is marked per file —
  currently `crates/m0-probe/src/tcc.rs`.
* The launcher icon is upstream's `assets/icon/app-icon.png` (MIT OR
  Apache-2.0, (c) JRickey), which their launcher draws procedurally; this
  build only resizes and masks it for Android, with
  `python scripts/make_icon.py`. Same project, same face.
* TinyCC: LGPL-2.1-or-later, built as a replaceable shared object loaded at
  runtime, never statically linked; unmodified source and build settings are
  staged beside the binary by `scripts/tinycc_android.py`.
* **No ROM, BIOS or game data is included or downloaded.** You supply your own
  legally obtained image; the translation it produces is a derivative of that
  image and is not distributable.
