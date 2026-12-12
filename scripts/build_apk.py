#!/usr/bin/env python3
"""Build the APK: Rust engine + libtcc staged into jniLibs, then Gradle.

Nothing here downloads a toolchain. It uses the NDK and SDK already installed
(see common.py), Gradle out of the wrapper cache, and the JDK that ships with
Android Studio, because the `java` on PATH is usually far too old for AGP.
"""

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

import common

ROOT = Path(__file__).resolve().parent.parent
ANDROID = ROOT / "android"
JNILIBS = ANDROID / "app" / "src" / "main" / "jniLibs" / "arm64-v8a"


def gradle_binary() -> Path:
    """The newest Gradle in the wrapper cache."""
    dists = Path.home() / ".gradle" / "wrapper" / "dists"
    found = sorted(dists.glob("gradle-*/*/gradle-*/bin/gradle.bat" if os.name == "nt"
                              else "gradle-*/*/gradle-*/bin/gradle"))
    if not found:
        raise SystemExit(
            "No Gradle in %s. Install one, or open the android/ project in "
            "Android Studio once so it caches a distribution." % dists)
    return found[-1]


def jdk_home() -> Path:
    """A JDK new enough for AGP 9. Android Studio's is the likeliest one."""
    candidates = []
    if os.environ.get("JAVA_HOME"):
        candidates.append(Path(os.environ["JAVA_HOME"]))
    candidates += [
        Path("C:/Program Files/Android/Android Studio/jbr"),
        Path("C:/Program Files/Android/Android Studio/jre"),
        Path.home() / "AppData/Local/Programs/Android Studio/jbr",
    ]
    for c in candidates:
        if (c / "bin" / ("java.exe" if os.name == "nt" else "java")).is_file():
            return c
    raise SystemExit("No JDK 17+ found. Set JAVA_HOME to one.")


def apksigner(sdk: Path):
    """The newest build-tools apksigner, or None if the SDK has no build-tools."""
    names = ("apksigner.bat", "apksigner") if os.name == "nt" else ("apksigner",)
    found = [d / n for d in sorted((sdk / "build-tools").glob("*")) for n in names
             if (d / n).is_file()]
    return found[-1] if found else None


def report_signature(apk: Path, sdk: Path) -> None:
    """Say plainly whether a release APK is signed. An unsigned one installs
    nowhere, and Gradle reports success either way."""
    tool = apksigner(sdk)
    if tool is None:
        print("no apksigner in the SDK; cannot check the signature")
        return
    done = subprocess.run([str(tool), "verify", "--print-certs", str(apk)],
                          capture_output=True, text=True)
    if done.returncode != 0:
        print("UNSIGNED - no phone will install this APK. docs/release.md says "
              "how to make a key and point the build at it.")
        return
    for line in done.stdout.splitlines():
        if "certificate DN" in line or "SHA-256 digest" in line:
            print(line.strip())
    print("signed, and the signature verifies")


def stage_libraries(args) -> None:
    JNILIBS.mkdir(parents=True, exist_ok=True)
    engine = ROOT / "target" / common.TARGET / "release" / "libgba_android.so"
    tcc = ROOT / "out" / "arm64-v8a" / "libtcc.so"
    if not engine.is_file():
        raise SystemExit("%s is missing: run build_m0.py first" % engine)
    if not tcc.is_file():
        raise SystemExit("%s is missing: run tinycc_android.py first" % tcc)
    for src in (engine, tcc):
        dst = JNILIBS / src.name
        shutil.copy2(src, dst)
        print("staged %s (%.1f MiB)" % (dst.name, dst.stat().st_size / (1 << 20)))


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--release", action="store_true",
                        help="assembleRelease instead of assembleDebug")
    parser.add_argument("--install", action="store_true", help="adb install the result")
    parser.add_argument("--skip-rust", action="store_true",
                        help="reuse the libraries already built")
    args = parser.parse_args()

    if not args.skip_rust:
        common.run([sys.executable, str(ROOT / "scripts" / "build_m0.py")], cwd=ROOT)
    stage_libraries(args)

    sdk = common.sdk_root()
    (ANDROID / "local.properties").write_text(
        "sdk.dir=%s\n" % str(sdk).replace("\\", "\\\\"), encoding="utf-8")

    env = dict(os.environ)
    env["JAVA_HOME"] = str(jdk_home())
    env["ANDROID_HOME"] = str(sdk)
    task = "assembleRelease" if args.release else "assembleDebug"
    common.run([str(gradle_binary()), "--project-dir", str(ANDROID), task,
                "--console=plain"], env=env)

    flavour = "release" if args.release else "debug"
    apk = ANDROID / "app" / "build" / "outputs" / "apk" / flavour / ("app-%s.apk" % flavour)
    if not apk.is_file():
        found = sorted((ANDROID / "app" / "build" / "outputs" / "apk").rglob("*.apk"))
        if not found:
            raise SystemExit("Gradle reported success but produced no APK")
        apk = found[-1]
    print("APK: %s (%.1f MiB)" % (apk, apk.stat().st_size / (1 << 20)))

    if args.release:
        report_signature(apk, sdk)

    if args.install:
        serials = common.devices()
        if not serials:
            raise SystemExit("No device; plug one in with USB debugging on")
        for serial in serials:
            common.run([common.adb(), "-s", serial, "install", "-r", str(apk)])
            print("installed on %s" % serial)
    return 0


if __name__ == "__main__":
    sys.exit(main())
