# Cutting a release

A release is one APK, built from a tagged commit, signed with a key that is
not in this repository and never will be. The whole process is four commands;
the only part that needs a decision is the key.

## 1. The signing key, once

Android installs nothing unsigned, and two APKs signed by different keys are
different applications to it - so the key you make now is the key every later
release has to use, or everyone reinstalls from scratch and loses nothing but
their save states. Keep it, back it up, do not commit it.

```sh
keytool -genkeypair -v \
  -keystore android/release.jks -alias release \
  -keyalg RSA -keysize 4096 -validity 36500 \
  -dname "CN=gba-recomp-android"
```

`keytool` asks for the store and key passwords rather than taking them on the
command line, which is the point: they stay out of your shell history. Run it
in a terminal you can type into, for the same reason.

It ships with the JDK and is not on `PATH` on Windows, where the JDK that
builds this project is Android Studio's:

```powershell
& "C:\Program Files\Android\Android Studio\jbr\bin\keytool.exe" -genkeypair -v `
  -keystore E:\BGA\android\release.jks -alias release `
  -keyalg RSA -keysize 4096 -validity 36500 -dname "CN=gba-recomp-android"
```

Then tell the build where it is, in `android/keystore.properties`:

```properties
storeFile=release.jks
storePassword=<the store password>
keyAlias=release
keyPassword=<the key password>
```

`storeFile` is relative to `android/`. Both that file and `*.jks` are in
`.gitignore`; check `git status` once anyway. For a build machine with no
such file, the same four values can come from the environment instead:
`GBA_KEYSTORE`, `GBA_KEYSTORE_PASSWORD`, `GBA_KEY_ALIAS`, `GBA_KEY_PASSWORD`.

With neither, a release build still succeeds and produces
`app-release-unsigned.apk`, which is good for a size check and will not
install on anything. The build says so rather than letting you find out on
the phone.

## 2. Version, notes, tag

Three things to bump, in `android/app/build.gradle.kts`:

* `versionCode` - a plain integer, up by one every release, what Android
  compares.
* `versionName` - what people see.
* the matching entry at the top of [../CHANGELOG.md](../CHANGELOG.md), which
  is also the body of the GitHub release.

```sh
git commit -am "Release v0.2.0"
git tag -a v0.2.0 -m "v0.2.0 - M2"
git push origin main --follow-tags
```

## 3. Build and check

```sh
python scripts/build_apk.py --release          # full build, from Rust up
python scripts/host_smoke.py                   # the correctness gate
```

The build prints the APK's path, its size, and the certificate it was signed
with. A release build that reports `UNSIGNED` means step 1 is not in place.
To check an APK you did not just build:

```sh
"$ANDROID_SDK_ROOT/build-tools/<version>/apksigner" verify --print-certs app-release.apk
```

Worth confirming before the APK leaves the machine:

* `unzip -l` shows `lib/arm64-v8a/libgba_android.so` and `libtcc.so`, and
  nothing ending `.gba`, `.agb`, `.bin` or `.sav`.
* It installs on a phone that has never had this app, and a game runs.

## 4. Publish

Create the release on GitHub from the tag, with the changelog entry as the
body, and attach the signed APK. Rename the file to carry the version -
`gba-recomp-android-0.2.0-arm64.apk` - because `app-release.apk` in a
downloads folder is anonymous.

Also publish, because the licences require it: TinyCC's unmodified source and
build settings, which `scripts/tinycc_android.py` stages beside the binary it
builds. LGPL-2.1 is satisfied by the library being a replaceable `.so` loaded
at runtime, but only if that source is available to whoever has the APK.

**Never attach**, and check the list before pressing the button: an image, a
BIOS, a translated `.so` built from one, a save file, or a keystore.
