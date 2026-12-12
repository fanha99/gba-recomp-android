"""Build libtcc for THIS PC, so the on-device compiler path can be tested here.

crates/m0-probe/src/tcc.rs is the code that will run on Android. Building the
same pinned TinyCC for the host lets us exercise it — symbol loading, chunked
tcc_compile_string, relocate, the .o cache round-trip — before a phone is
involved. Same source, same checksum, same licensing posture as the arm64
build; only the target differs.
"""
from pathlib import Path
import argparse
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common  # noqa: E402
import tinycc_android  # noqa: E402

CONFIG_WINDOWS = """#define TCC_VERSION "0.9.28-43c7708"
#define TCC_TARGET_X86_64 1
#define TCC_TARGET_PE 1
#define CONFIG_TCCDIR ""
#define CONFIG_TCC_PREDEFS 1
"""

CONFIG_UNIX = """#define TCC_VERSION "0.9.28-43c7708"
#define TCC_TARGET_X86_64 1
#define CONFIG_TCCDIR ""
#define CONFIG_TCC_SYSINCLUDEPATHS ""
#define CONFIG_TCC_LIBPATHS ""
#define CONFIG_TCC_CRTPREFIX ""
#define CONFIG_TCC_PREDEFS 1
"""


def build(out=None, with_chkstk=True):
    host_cc = common.host_c_compiler()
    if not host_cc:
        raise SystemExit("no host C compiler (cc/gcc/clang/zig cc) on PATH")
    cache = common.ROOT / "target/host-tcc"
    archive, source = tinycc_android.fetch(cache)
    windows = sys.platform == "win32"
    (source / "config.h").write_text(CONFIG_WINDOWS if windows else CONFIG_UNIX, encoding="utf-8")

    header = source / "tccdefs_.h"
    if not header.is_file():
        tinycc_android.predefs_with_host_cc(cache, source, host_cc)

    out = Path(out) if out else common.ROOT / "out/host"
    out.mkdir(parents=True, exist_ok=True)
    library = out / ("libtcc.dll" if windows else "libtcc.so")
    sources = [source / "libtcc.c"]
    # TinyCC's x86_64 PE code generator calls __chkstk for large stack frames;
    # with -nostdlib there is nothing to resolve it against, so its own
    # implementation goes into the library and m0-probe hands the symbol back.
    # Android (arm64, ELF) needs none of this.
    if windows and with_chkstk and (source / "lib/chkstk.S").is_file():
        sources.append(source / "lib/chkstk.S")
    common.run(host_cc + ["-O2", "-shared", "-fPIC", "-o", str(library), *[str(s) for s in sources], "-lm"])
    print(f"libtcc: {library} ({library.stat().st_size / 1024:.0f} KiB)")
    return library


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out")
    parser.add_argument("--no-chkstk", action="store_true")
    args = parser.parse_args()
    try:
        build(args.out, not args.no_chkstk)
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"command failed with exit code {error.returncode}")
