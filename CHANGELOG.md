# Changelog

## v0.2.0 - M2 (2026-12-13)

First release: an arm64 Android app that plays your own GBA images by
translating each one to native code on the phone, with no game-specific code
anywhere in it.

`versionCode 2`, `versionName 0.2.0`, arm64-v8a only, Android 7.0 (API 24) or
newer. The APK is 4.3 MiB; a translated game needs a few hundred MiB of
storage while you play it, and that is reclaimed when you open another.

### What it does

* **Nine commercial games measured**, 1.2x to 12.7x real time, 97-99.8% of
  dispatches native, framebuffers identical to the interpreter at every
  checkpoint. [docs/compat.md](docs/compat.md) has the table and the method.
* **Playable from the first second.** The interpreter runs the game while the
  translation is built on another thread, then the block table is swapped in
  mid-play - 42 seconds of first-run work on Final Fantasy Tactics Advance,
  every one of them playable, slowest tick 0.97x.
* **Save states**, four slots per game, and battery saves for all four backup
  media plus the GPIO real-time clock.
* **Your games stay where they are.** Point the app at a folder, including one
  on an SD card; only the game being played is copied in, and only one
  translation exists at a time.
* On-screen controls with eight-way resolution, fast-forward, four screen
  modes, magnification and optional vibration.

### Since M1

* Translating in slices took peak memory from **806 MiB to 289 MiB** in the
  app, with byte-identical output, and made the build faster.
* Emulation moved off the GL thread, which is what made the music hiccup
  every 3.7 seconds: 60.00 Hz against the hardware's 59.7275 Hz.
* Only entry points hit 64 times or more are translated: 72% fewer blocks,
  219 MiB instead of 308 for Fire Emblem 6, and no measurable loss of speed.
* Translations from a superseded recipe are now swept per game - they used to
  accumulate, 439 MB of one phone.
* Vibration needs `android.permission.VIBRATE`; without it the first button
  press killed the game.

### Known issues

* Golden Sun stalls for about two thirds of a second in the translated
  dispatch path. The interpreter on the same frames has a worst frame of
  19.6 ms. Not bisected.
* A TinyCC translation is far larger than it needs to be - 66.7 MiB where
  clang `-O2` takes 17.3 for the same game.
* Screen mode, smoothing and vibration are chosen again every launch.
* No rewind yet.

### Not in the release

No ROM, BIOS or game data, in the APK or anywhere in this repository. You
supply your own legally obtained images; the translation the phone builds
from one is a derivative of it and is not distributable.

### Installing it

Sideload the APK (allow installs from your browser or file manager when it
asks), open the app, and pick the folder your images live in. A phone that
already has a debug build of this app installed has to uninstall it first:
the signing keys differ, and Android refuses the upgrade.
