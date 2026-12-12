"""Build libtcc.so for arm64 Android from pinned, checksum-verified upstream.

libtcc is LGPL-2.1: it is built as a standalone shared object that the app
loads at runtime and the user can replace, and its unmodified source plus the
exact build settings are staged next to the binary. Nothing is statically
linked against it, and no TinyCC code is modified.

The one awkward step upstream needs is `c2str`, a host program that turns
include/tccdefs.h into a C string. Three ways to get it, tried in order:
  1. a host C compiler (cc/gcc/clang/zig cc), the usual way,
  2. no host compiler but a connected device: build c2str for arm64 with the
     NDK and run it there over adb (same upstream code, just elsewhere),
  3. --tccdefs FILE, a previously generated tccdefs_.h.
The result is cached in target/android-tcc, so it happens once per revision.
"""
from pathlib import Path
import argparse
import hashlib
import io
import shutil
import subprocess
import sys
import urllib.request
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common  # noqa: E402

REV = "43c7708b85681a2fd4451c8a541af4494a8919b2"
ARCHIVE_SHA256 = "f660447b16d6e0efe27ba8a9122aa45ee950f84b574eeb8dd1e86bc8ad34c0ea"
URL = f"https://codeload.github.com/TinyCC/tinycc/zip/{REV}"

CONFIG_H = """#define TCC_VERSION "0.9.28-43c7708"
#define TCC_TARGET_ARM64 1
#define TCC_TARGET_ANDROID 1
#define CONFIG_TCCDIR ""
#define CONFIG_TCC_SYSINCLUDEPATHS ""
#define CONFIG_TCC_LIBPATHS ""
#define CONFIG_TCC_CRTPREFIX ""
#define CONFIG_TCC_ELFINTERP "/system/bin/linker64"
#define CONFIG_TCC_PREDEFS 1
"""


def fetch(cache):
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache / "source.zip"
    if not archive.exists():
        print(f"downloading TinyCC {REV[:8]}", flush=True)
        with urllib.request.urlopen(URL, timeout=120) as response:
            archive.write_bytes(response.read())
    data = archive.read_bytes()
    actual = hashlib.sha256(data).hexdigest()
    if actual != ARCHIVE_SHA256:
        archive.unlink()
        raise SystemExit(f"TinyCC archive checksum mismatch ({actual}); refusing to build")
    source = cache / f"tinycc-{REV}"
    if not source.is_dir():
        with zipfile.ZipFile(io.BytesIO(data)) as files:
            base = cache.resolve()
            for name in files.namelist():
                if not (base / name).resolve().is_relative_to(base):
                    raise SystemExit(f"archive escapes its directory: {name}")
            files.extractall(cache)
    return archive, source


def predefs_with_host_cc(cache, source, host_cc):
    tool = cache / common.exe("c2str")
    common.run(host_cc + ["-DC2STR", source / "conftest.c", "-o", tool])
    common.run([tool, source / "include/tccdefs.h", source / "tccdefs_.h"])


def predefs_on_device(cache, source, ndk):
    """No host compiler: run upstream's own c2str on the phone."""
    serials = common.devices()
    if not serials:
        raise SystemExit("no host C compiler and no device connected (see --help)")
    adb = common.adb()
    tool = cache / "c2str-arm64"
    common.run([
        common.target_clang(ndk), "-O1", "-o", tool, source / "conftest.c", "-DC2STR",
    ])
    remote = "/data/local/tmp/m0-c2str"
    common.run([adb, "push", tool, remote])
    common.run([adb, "push", source / "include/tccdefs.h", remote + ".in"])
    common.run([adb, "shell", "chmod", "755", remote])
    common.run([adb, "shell", remote, remote + ".in", remote + ".out"])
    common.run([adb, "pull", remote + ".out", source / "tccdefs_.h"])
    common.run([adb, "shell", "rm", "-f", remote, remote + ".in", remote + ".out"])


def build(sdk=None, ndk=None, out=None, tccdefs=None):
    sdk = common.sdk_root(sdk)
    ndk = common.ndk_root(sdk, ndk)
    print(f"ndk: {ndk} (r{common.ndk_revision(ndk)[0]})")
    cache = common.ROOT / "target/android-tcc"
    archive, source = fetch(cache)
    (source / "config.h").write_text(CONFIG_H, encoding="utf-8")

    header = source / "tccdefs_.h"
    if not header.is_file():
        if tccdefs:
            shutil.copy2(tccdefs, header)
        else:
            host_cc = common.host_c_compiler()
            if host_cc:
                predefs_with_host_cc(cache, source, host_cc)
            else:
                predefs_on_device(cache, source, ndk)
    shutil.copy2(header, cache / "tccdefs_.h")  # reusable across clean builds

    out = Path(out) if out else common.ROOT / "out/arm64-v8a"
    out.mkdir(parents=True, exist_ok=True)
    library = out / "libtcc.so"
    common.run([
        common.ndk_clang(ndk),
        f"--target={common.TARGET}{common.API}",
        "-shared", "-fPIC", "-O2",
        # 16 KiB pages: required for Android 15+ devices, harmless elsewhere.
        "-Wl,-z,max-page-size=16384",
        "-Wl,-soname,libtcc.so",
        "-o", library,
        source / "libtcc.c",
        "-ldl", "-lm",
    ])

    notices = out / "licenses/tinycc"
    notices.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source / "COPYING", notices / "COPYING")
    shutil.copy2(archive, notices / "source.zip")
    (notices / "config.h").write_text(CONFIG_H, encoding="utf-8")
    shutil.copy2(Path(__file__), notices / Path(__file__).name)
    (notices / "SOURCE.txt").write_text(
        f"TinyCC {REV}\nhttps://github.com/TinyCC/tinycc/tree/{REV}\n"
        "LGPL-2.1-or-later, loaded at runtime as libtcc.so and replaceable.\n"
        "Unmodified upstream source is in source.zip; build settings alongside it.\n"
    , encoding="utf-8")
    print(f"libtcc.so: {library} ({library.stat().st_size / 1024:.0f} KiB)")
    return library


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--sdk")
    parser.add_argument("--ndk")
    parser.add_argument("--out")
    parser.add_argument("--tccdefs", help="a tccdefs_.h generated earlier")
    args = parser.parse_args()
    try:
        build(args.sdk, args.ndk, args.out, args.tccdefs)
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"command failed with exit code {error.returncode}")
