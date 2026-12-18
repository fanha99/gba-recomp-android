# Building it

One command builds everything:

```sh
python scripts/build_apk.py --install
```

That is the whole story if the machine already has the tools below. The rest
of this page says what those are, what the command does on the way, and how
to check the result.

## What the machine needs

| Tool | Why | Notes |
|---|---|---|
| Rust (rustup) | the engine and the probe | the scripts add the `aarch64-linux-android` target themselves |
| Android SDK + NDK | the cross compiler and `adb` | r26 or newer; found automatically, or set `ANDROID_SDK_ROOT` |
| A JDK 17+ | Gradle | Android Studio's bundled `jbr` is used if `JAVA_HOME` is unset, because the `java` on PATH is usually too old |
| Gradle | the APK | taken from the wrapper cache; open `android/` in Android Studio once if there is none |
| Python 3 | the scripts | Pillow only for `make_icon.py` |
| A host C compiler | TinyCC's `tccdefs_.h`, once | MinGW, clang, anything; skipped if a phone is plugged in, which can generate it instead |
| A phone, USB debugging on | installing and measuring | arm64, Android 7.0 or newer |

Developed on Windows 11. The SDK search knows the usual Windows locations;
elsewhere, export `ANDROID_SDK_ROOT`.

## Getting the source

```sh
git clone --recurse-submodules <this repo>
# or, in a clone that already exists
git submodule update --init --depth 1
```

The engine is a pinned submodule of [gba-recomp](https://github.com/JRickey/gba-recomp)
with our changes applied to the checkout at build time (see
[Our changes to the engine](#our-changes-to-the-engine)).

## What the one command does

`scripts/build_apk.py` runs, in order:

1. `scripts/build_m0.py`
   - applies `patches/` to the submodule (idempotent),
   - writes `.cargo/config.toml` with this machine's NDK linker, so plain
     `cargo build --target aarch64-linux-android` works afterwards too,
   - cross-builds `libgba_android.so` and the headless probe,
   - builds `libtcc.so` for arm64 via `scripts/tinycc_android.py`, which
     downloads a pinned TinyCC tarball the first time and stages its licence
     and unmodified source beside the binary.
2. Copies both libraries into `android/app/src/main/jniLibs/arm64-v8a/`.
3. Writes `android/local.properties` and runs Gradle.
4. With `--install`, `adb install -r` on every attached device.

Useful flags: `--release` for `assembleRelease`, `--skip-rust` when only the
Java or resources changed (seconds instead of a minute).

## Checking it without a phone

```sh
python scripts/host_smoke.py
```

Builds the engine for the PC, generates a 512-byte test image (no game
needed), and runs the same frames through the interpreter, TinyCC, TinyCC
from its cache, and a clang-built shared object, comparing framebuffer
hashes at checkpoints. Any disagreement is a bug in the translation path.
Pass `--rom` to use a real image instead.

## Checking it on a phone

```sh
python scripts/run_device.py --rom "path/to/game.gba" --engines interp,tcc --frames 1200
```

Pushes the probe, runs each engine, prints speed, native share, worst frame
and peak memory, and compares the hashes between engines. To reproduce the
numbers in [compat.md](compat.md), use the app's own configuration:

```sh
python scripts/run_device.py --rom "game.gba" --engines tccso --cache \
    --frames 1200 --pin-big --profile-frames 0 "--extra=--seed-hits 64"
```

Save states are checked by replay - snapshot, play, restore, play the same
frames again, compare every frame and the whole machine:

```sh
python scripts/run_device.py --rom "game.gba" --engines tcc "--extra=--state-check 300"
```

Nothing from the device is kept unless you ask; `--clean` removes the probe
and its cache afterwards.

## Optional: translate on the PC instead

```sh
python scripts/build_dylib_ndk.py --rom "game.gba" --opt=-O2
```

Profiles the game, emits the C, and cross-compiles it with the NDK's clang
into `out/arm64-v8a/<sha16>.so`, which `run_device.py --engines dylib
--dylib <path>` will run. This is a measurement tool, not something the app
uses: the APK always translates on the phone. It is how we know what the
on-device compiler costs (see [compat.md](compat.md)).

## Our changes to the engine

The submodule stays pinned at upstream's own commit and is never committed
over. `scripts/patch_vendor.py` applies `patches/` to the checkout before
anything compiles; it is idempotent, detects an already-applied patch, and
every build script calls it.

```sh
python scripts/patch_vendor.py --status      # what is applied
python scripts/patch_vendor.py --reverse     # back to stock upstream
git submodule update --force                 # the bigger hammer
```

There are two patches. `0002` adds save-state hotkeys to the desktop
`recomp play` command (see [The Windows command line](#the-windows-command-line)).
`0001` is save states themselves, 932 lines added to `gba-core` and nothing
removed. It has to live inside that crate because the state it saves is
private to it - the banked registers, the timers' phase, the PSG envelopes.

To move to a newer upstream:

```sh
cd vendor/gba-recomp && git fetch origin && git checkout <their new commit>
cd ../.. && python scripts/patch_vendor.py
```

If the patch no longer applies, the conflict is in `gba-core`'s state; fix
the checkout by hand, then regenerate the patch with
`git -C vendor/gba-recomp diff`. With the submodule on the
`gba-core-save-states` branch, which already commits `0001`, that diff is
`0002` alone.

## The Windows command line

```sh
python scripts/patch_vendor.py
cd vendor/gba-recomp && cargo build --release -p recomp
target/release/recomp play path/to/game.gba
```

`gcc` or `clang` on PATH is needed at run time to translate a game; without
one it runs interpreted. F1-F4 select a slot, F5 saves, F8 loads. States are
written beside the image as `game.s1.state` to `game.s4.state`.

For scripted runs, `recomp frames` takes `--dump-at F1,F2` (a hash line, and
with `--out x.ppm` an `x_F.ppm`, at each of those frames), `--save-state FILE`
(written after the last frame), `--load-state FILE` (resume; `--frames` and
`--input` stay counted from power-on) and `--any-rom` (load a state onto a
different image, at your own risk).

## The icon

`python scripts/make_icon.py` rebuilds `android/app/src/main/res/mipmap-*`
from upstream's master icon. Only needed if that icon changes.

## Publishing

This repository can go to GitHub as it stands: the submodule points at
upstream's public commit, and `patches/` carries our change, so
`git clone --recurse-submodules` plus one build command works for anyone.
No fork is required for that.

A fork of gba-recomp is required only to push the engine change itself -
nobody can push to a repository they do not own. The branch is already
committed locally as `gba-core-save-states`:

```sh
# after forking JRickey/gba-recomp on GitHub
cd vendor/gba-recomp
git remote add fork https://github.com/<you>/gba-recomp.git
git push fork gba-core-save-states
```

That is also how the change would be offered upstream, as a pull request
from the fork. If you then want this repository to use the fork rather than
patch at build time:

```sh
git config -f .gitmodules submodule.vendor/gba-recomp.url https://github.com/<you>/gba-recomp.git
git submodule sync
git add .gitmodules vendor/gba-recomp
git commit -m "Point the submodule at the fork, which carries the save-state branch"
```

Keep upstream as a second remote inside the submodule (`git remote add
upstream https://github.com/JRickey/gba-recomp.git`) so their work can still
be pulled and the branch rebased onto it.

## Releasing it

[release.md](release.md) is the whole process: the signing key, the version
and changelog, `build_apk.py --release`, and what must never be attached to a
release.

## When it goes wrong

| Symptom | Cause |
|---|---|
| `cargo not found` | Rust is not on PATH; on Windows it lives in `~/.cargo/bin` |
| `Android SDK not found` | set `ANDROID_SDK_ROOT` or pass `--sdk` |
| `No JDK 17+ found` | set `JAVA_HOME` to Android Studio's `jbr` |
| `No Gradle in ...` | open `android/` in Android Studio once, or install Gradle |
| `libgba_android.so is missing` | you passed `--skip-rust` before a first full build |
| The app installs but exits on launch | check `adb logcat -s gba-recomp`; a library built for 4 KiB pages will not load on Android 15 devices, which is what the `max-page-size=16384` link flag is for |
| No device listed | `adb devices`, accept the USB debugging prompt on the phone |
