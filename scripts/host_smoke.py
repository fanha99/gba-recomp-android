"""Run the whole pipeline on this PC and prove the engines agree.

The device is the point of M0, but every part except ARM64 code generation can
be checked here in seconds: profile, analyze, emit, compile (both with libtcc
in memory — the exact code path Android uses — and with the system compiler),
load, dispatch. All engines must produce identical framebuffer hashes; this
exits non-zero if they do not, so it works as a regression gate.

  python scripts/host_smoke.py                 # self-made smoke ROM
  python scripts/host_smoke.py --rom your.gba  # a real image
"""
from pathlib import Path
import argparse
import json
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common  # noqa: E402
import patch_vendor  # noqa: E402
import tinycc_host  # noqa: E402

EXE = common.exe("m0-probe")


def cargo_build():
    patch_vendor.main()
    cargo = shutil.which("cargo")
    if not cargo:
        raise SystemExit("cargo not found on PATH")
    common.run([cargo, "build", "--release", "-p", "m0-probe"], cwd=common.ROOT)
    return common.ROOT / "target/release" / EXE


def probe(binary, rom, reports, name, *extra):
    report = reports / f"{name}.json"
    common.run([binary, "--rom", rom, "--json", report, *extra], cwd=common.ROOT)
    return json.loads(report.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--rom", help="default: a freshly generated out/smoke.gba")
    parser.add_argument("--frames", default="180")
    parser.add_argument("--profile-frames", default="60")
    parser.add_argument("--hash-every", default="60")
    parser.add_argument("--keep", action="store_true", help="keep the tcc object cache")
    args = parser.parse_args()

    rom = args.rom
    if not rom:
        common.run([sys.executable, common.ROOT / "tools/make_test_rom.py"], cwd=common.ROOT)
        rom = common.ROOT / "out/smoke.gba"

    binary = cargo_build()
    libtcc = tinycc_host.build()
    reports = common.ROOT / "out/reports/host"
    reports.mkdir(parents=True, exist_ok=True)
    cache = common.ROOT / "target/tcc-cache"
    if not args.keep and cache.is_dir():
        shutil.rmtree(cache)

    shared = ["--frames", args.frames, "--profile-frames", args.profile_frames,
              "--hash-every", args.hash_every, "--quiet"]
    results = {}
    results["interp"] = probe(binary, rom, reports, "interp", "--engine", "interp", *shared)
    results["tcc"] = probe(binary, rom, reports, "tcc", "--engine", "tcc",
                           "--tcc", libtcc, "--cache", cache, *shared)
    # Second tcc run: the warm start, loading the object the first run cached.
    results["tcc-cached"] = probe(binary, rom, reports, "tcc-cached", "--engine", "tcc",
                                  "--tcc", libtcc, "--cache", cache, *shared)

    # System compiler, through the same emit -> compile -> dlopen path the
    # NDK cross-build uses for the device's performance ceiling.
    work = common.ROOT / "target/emit-host"
    if work.is_dir():
        shutil.rmtree(work)
    probe(binary, rom, reports, "emit", "--engine", "emit", "--out-c", work,
          "--profile-frames", args.profile_frames, "--unit-bytes", str(16 << 20), "--quiet")
    host_cc = common.host_c_compiler()
    if host_cc:
        objects = []
        for index, source in enumerate(sorted(work.glob("*.c"))):
            obj = work / f"unit{index}.o"
            common.run(host_cc + ["-O2", "-fPIC", "-c", "-o", str(obj), str(source)])
            objects.append(str(obj))
        library = common.ROOT / "out/host" / ("smoke.dll" if sys.platform == "win32" else "smoke.so")
        common.run(host_cc + ["-shared", "-o", str(library), *objects])
        results["dylib"] = probe(binary, rom, reports, "dylib", "--engine", "dylib",
                                 "--dylib", library, *shared)

    print("\n==================== HOST SMOKE ====================")
    reference = results["interp"]["frame_hashes"]
    expected = {frame: value for frame, value in reference}
    failures = []
    for name, data in results.items():
        run = data["run"]
        actual = {frame: value for frame, value in data["frame_hashes"]}
        shared_frames = sorted(set(actual) & set(expected))
        bad = [f for f in shared_frames if actual[f] != expected[f]]
        verdict = "MATCH" if (shared_frames and not bad) else "MISMATCH"
        if verdict != "MATCH":
            failures.append((name, bad))
        print(f"{name:12s} {run['fps']:8.1f} fps  native {run['native_share_pct']:5.1f}%  "
              f"build {data['build']['ms']:7.1f} ms  {verdict}")
    print("====================================================")
    if failures:
        for name, bad in failures:
            print(f"{name}: hashes differ at frames {bad[:8]}")
        print("A translated engine disagrees with the interpreter: that is a bug, not noise.")
        return 1
    print(f"all engines agree on {len(expected)} checkpoints; reports in {reports}")
    print("fps here says little: it is x86_64 and, by default, a 512-byte test image.")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"command failed with exit code {error.returncode}")
