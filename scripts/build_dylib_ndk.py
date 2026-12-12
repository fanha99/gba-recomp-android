"""The performance ceiling: translate on this PC, compile with NDK clang -O2.

`m0-probe --engine emit` (host build) writes the same C units the device would
compile with TinyCC; this compiles them with the optimizing cross-compiler and
links one .so. Running that with `--engine dylib` against the TinyCC number is
what tells us how much speed on-device compilation actually costs.

The translation is derived from your own ROM image and is not distributable.
"""
from pathlib import Path
import argparse
import concurrent.futures
import json
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common  # noqa: E402


def emit(rom, work, profile_frames, unit_bytes):
    cargo = shutil.which("cargo")
    if not cargo:
        raise SystemExit("cargo not found on PATH")
    work.mkdir(parents=True, exist_ok=True)
    common.run([
        cargo, "run", "--release", "-p", "m0-probe", "--",
        "--rom", rom, "--engine", "emit", "--out-c", work,
        "--profile-frames", profile_frames, "--unit-bytes", unit_bytes,
        "--json", work / "emit.json",
    ], cwd=common.ROOT)
    manifest = json.loads((work / "manifest.json").read_text())
    print(f"emitted {manifest['units']} units, {manifest['blocks']} blocks")
    return manifest


def compile_units(ndk, work, out, jobs, opt):
    clang = common.target_clang(ndk)
    sources = sorted(work.glob("*.c"))
    if not sources:
        raise SystemExit(f"no C units in {work}")
    objects = [source.with_suffix(".o") for source in sources]

    def one(pair):
        source, obj = pair
        subprocess.run(
            [str(clang), opt, "-fPIC", "-c", "-o", str(obj), str(source)], check=True
        )
        return obj

    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
        for i, obj in enumerate(pool.map(one, zip(sources, objects)), 1):
            print(f"  compiled {i}/{len(sources)}: {obj.name}", flush=True)
    out.parent.mkdir(parents=True, exist_ok=True)
    common.run([clang, "-shared", "-Wl,-z,max-page-size=16384", "-o", out, *objects])
    print(f"library: {out} ({out.stat().st_size / (1 << 20):.1f} MiB)")
    return out


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--rom", required=True)
    parser.add_argument("--sdk")
    parser.add_argument("--ndk")
    parser.add_argument("--profile-frames", default="240")
    parser.add_argument("--unit-bytes", default=str(16 << 20))
    parser.add_argument("--opt", default="-O2", help="-O1, -O2 or -Os (default -O2)")
    parser.add_argument("--jobs", type=int, default=0)
    args = parser.parse_args()
    sdk = common.sdk_root(args.sdk)
    ndk = common.ndk_root(sdk, args.ndk)
    work = common.ROOT / "target/emit"
    if work.is_dir():
        shutil.rmtree(work)
    manifest = emit(args.rom, work, args.profile_frames, args.unit_bytes)
    jobs = args.jobs or (len(list(work.glob("*.c"))) or 1)
    out = common.ROOT / "out/arm64-v8a" / f"{manifest['sha256'][:16]}.so"
    try:
        compile_units(ndk, work, out, min(jobs, 16), args.opt)
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"command failed with exit code {error.returncode}")
