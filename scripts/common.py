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


def sdk_candidates(explicit=None):
    """Every SDK root on this machine, in preference order. Several are normal:
    Android Studio installs under AppData while a hand-made SDK often sits on
    another drive, and the NDK can live in either."""
    found = []
    for candidate in (
        explicit,
        os.environ.get("ANDROID_SDK_ROOT"),
        os.environ.get("ANDROID_HOME"),
        str(Path.home() / "AppData/Local/Android/Sdk"),
        "D:/Android/sdk",
        "C:/Android/sdk",
    ):
        if candidate and Path(candidate).is_dir():
            root = Path(candidate).resolve()
            if root not in found:
                found.append(root)
    return found


def sdk_root(explicit=None):
    """Prefer an SDK that actually carries a usable NDK; else the first one."""
    candidates = sdk_candidates(explicit)
    if not candidates:
        raise SystemExit("Android SDK not found: pass --sdk or set ANDROID_SDK_ROOT")
    for root in candidates:
        if ndk_candidates(root):
            return root
    return candidates[0]


def ndk_installs(sdk=None):
    """Every NDK directory we can see, from all SDK roots plus the env vars."""
    roots = []
    for base in sdk_candidates(str(sdk) if sdk else None):
        side_by_side = base / "ndk"
        if side_by_side.is_dir():
            roots += [p for p in side_by_side.iterdir() if p.is_dir()]
        bundle = base / "ndk-bundle"
        if bundle.is_dir():
            roots.append(bundle)
    for name in ("ANDROID_NDK_HOME", "ANDROID_NDK_ROOT"):
        env = os.environ.get(name)
        if env and Path(env).is_dir():
            roots.append(Path(env))
    unique = []
    for root in roots:
        resolved = root.resolve()
        if resolved not in unique:
            unique.append(resolved)
    return unique


def ndk_candidates(sdk=None):
    """Installs new enough to build for Android with Rust, newest last."""
    usable = []
    for root in ndk_installs(sdk):
        try:
            revision = ndk_revision(root)
        except SystemExit:
            continue
        # Rust's Android targets link libunwind, which arrived in r23.
        if revision[0] >= 23 and ndk_bin(root).is_dir():
            usable.append((revision, root))
    usable.sort()
    return [root for _, root in usable]


def ndk_root(sdk=None, explicit=None):
    if explicit:
        root = Path(explicit)
        if not root.is_dir():
            raise SystemExit(f"--ndk {root} is not a directory")
        return check_ndk(root)
    usable = ndk_candidates(sdk)
    if not usable:
        seen = ", ".join(f"{p} (r{ndk_revision(p)[0]})" for p in ndk_installs(sdk)) or "none"
        raise SystemExit(
            "No NDK r23 or newer found; present: " + seen + "\n"
            "Rust's aarch64-linux-android target needs libunwind, added in r23.\n"
            "Install one from Android Studio's SDK Manager, or pass --ndk."
        )
    return check_ndk(usable[-1])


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
