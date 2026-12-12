"""Shared toolchain discovery for the M0 scripts."""
from pathlib import Path
import os
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
TARGET = "aarch64-linux-android"
# Bionic API level of the oldest device we intend to support (Android 7.0).
API = 24


def run(args, **kwargs):
    args = [str(a) for a in args]
    print("+ " + " ".join(args), flush=True)
    return subprocess.run(args, check=True, **kwargs)


def sdk_root(explicit=None):
    for candidate in (
        explicit,
        os.environ.get("ANDROID_SDK_ROOT"),
        os.environ.get("ANDROID_HOME"),
        "D:/Android/sdk",
        str(Path.home() / "AppData/Local/Android/Sdk"),
    ):
        if candidate and Path(candidate).is_dir():
            return Path(candidate)
    raise SystemExit("Android SDK not found: pass --sdk or set ANDROID_SDK_ROOT")


def ndk_root(sdk, explicit=None):
    """Newest NDK we can find. Rust's Android targets link libunwind, which
    only exists from NDK r23 on, so r22 and older are rejected outright."""
    if explicit:
        root = Path(explicit)
        if not root.is_dir():
            raise SystemExit(f"--ndk {root} is not a directory")
        return check_ndk(root)
    candidates = []
    side_by_side = sdk / "ndk"
    if side_by_side.is_dir():
        candidates += [p for p in side_by_side.iterdir() if p.is_dir()]
    bundle = sdk / "ndk-bundle"
    if bundle.is_dir():
        candidates.append(bundle)
    env = os.environ.get("ANDROID_NDK_HOME") or os.environ.get("ANDROID_NDK_ROOT")
    if env and Path(env).is_dir():
        candidates.append(Path(env))
    usable = []
    for root in candidates:
        try:
            usable.append((ndk_revision(root), root))
        except SystemExit:
            continue
    usable = [(rev, root) for rev, root in usable if rev[0] >= 23]
    if not usable:
        found = ", ".join(f"{p.name} (r{ndk_revision(p)[0]})" for p in candidates) or "none"
        raise SystemExit(
            "No NDK r23 or newer found; present: " + found + "\n"
            "Rust's aarch64-linux-android target needs libunwind, added in r23.\n"
            "Install one (NDK 27.2.12479018 or 28.2.13676358) or pass --ndk."
        )
    usable.sort()
    return check_ndk(usable[-1][1])


def ndk_revision(root):
    props = root / "source.properties"
    if not props.is_file():
        raise SystemExit(f"{root}: no source.properties — not an NDK")
    for line in props.read_text().splitlines():
        if line.startswith("Pkg.Revision"):
            parts = line.split("=", 1)[1].strip().split(".")
            return tuple(int(p) for p in parts if p.isdigit())
    raise SystemExit(f"{root}: no Pkg.Revision")


def check_ndk(root):
    if not ndk_bin(root).is_dir():
        raise SystemExit(f"{root}: no windows-x86_64 llvm toolchain")
    return root


def ndk_bin(root):
    host = {"win32": "windows-x86_64", "linux": "linux-x86_64", "darwin": "darwin-x86_64"}[
        sys.platform if sys.platform in ("win32", "linux", "darwin") else "linux"
    ]
    return root / "toolchains/llvm/prebuilt" / host / "bin"


def exe(name):
    return name + ".exe" if sys.platform == "win32" else name


def cmd(name):
    """NDK wrapper scripts are .cmd on Windows, plain files elsewhere."""
    return name + ".cmd" if sys.platform == "win32" else name


def ndk_clang(root):
    return ndk_bin(root) / exe("clang")


def target_clang(root):
    return ndk_bin(root) / cmd(f"{TARGET}{API}-clang")


def host_c_compiler():
    for name in ("cc", "gcc", "clang"):
        found = shutil.which(name)
        if found:
            return [found]
    zig = shutil.which("zig")
    if zig:
        return [zig, "cc"]
    return None


def adb():
    found = shutil.which("adb")
    if found:
        return found
    sdk = os.environ.get("ANDROID_SDK_ROOT") or os.environ.get("ANDROID_HOME") or "D:/Android/sdk"
    candidate = Path(sdk) / "platform-tools" / exe("adb")
    if candidate.is_file():
        return str(candidate)
    raise SystemExit("adb not found: add platform-tools to PATH")


def devices():
    out = subprocess.run([adb(), "devices"], check=True, capture_output=True, text=True).stdout
    found = []
    for line in out.splitlines()[1:]:
        if "\tdevice" in line:
            found.append(line.split("\t")[0])
    return found
