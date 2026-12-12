"""Push the probe to a phone, run the engines, compare the results.

Everything lands in /data/local/tmp/m0 (app-private storage is not needed for
a shell binary) and is removed with --clean. The ROM never leaves your
machines: it is pushed to your own device and deleted on request.

Default sequence: interpreter oracle, then on-device TinyCC, then the
PC-compiled library if one is given. The framebuffer hashes of all three must
agree frame for frame; a mismatch is the headline finding, not a footnote.
"""
from pathlib import Path
import argparse
import json
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import common  # noqa: E402

REMOTE = "/data/local/tmp/m0"


def adb_run(serial, *args, check=True):
    command = [common.adb()]
    if serial:
        command += ["-s", serial]
    command += list(args)
    if check:
        return common.run(command)
    print("+ " + " ".join(str(a) for a in command), flush=True)
    return subprocess.run([str(a) for a in command], check=False)


def shell(serial, command):
    base = [common.adb()]
    if serial:
        base += ["-s", serial]
    print("+ adb shell " + command, flush=True)
    done = subprocess.run(base + ["shell", command], text=True, capture_output=True)
    sys.stdout.write(done.stdout)
    if done.returncode != 0:
        sys.stderr.write(done.stderr)
        raise SystemExit(f"device command failed: {command}")
    return done.stdout


def push(serial, rom, dylib):
    out = common.ROOT / "out/arm64-v8a"
    probe = out / "m0-probe"
    tcc = out / "libtcc.so"
    if not probe.is_file():
        raise SystemExit(f"{probe} missing — run scripts/build_m0.py first")
    shell(serial, f"mkdir -p {REMOTE}/cache")
    adb_run(serial, "push", probe, f"{REMOTE}/m0-probe")
    if tcc.is_file():
        adb_run(serial, "push", tcc, f"{REMOTE}/libtcc.so")
    adb_run(serial, "push", rom, f"{REMOTE}/image.gba")
    if dylib:
        adb_run(serial, "push", dylib, f"{REMOTE}/translation.so")
    shell(serial, f"chmod 755 {REMOTE}/m0-probe")


def probe(serial, engine, frames, extra, reports):
    name = f"{engine}.json"
    command = (
        f"cd {REMOTE} && LD_LIBRARY_PATH={REMOTE} ./m0-probe --rom image.gba "
        f"--engine {engine} --frames {frames} --json {name} {extra}"
    )
    shell(serial, command)
    local = reports / name
    # Some modes answer in words and run nothing measurable (--seed-census,
    # --state-check): no report is written, and there is nothing to pull.
    written = shell(serial, f"ls {REMOTE}/{name} >/dev/null 2>&1 && echo yes || echo no")
    if "yes" not in written:
        print(f"{engine}: no report written (the run answered on stdout)")
        return {}
    adb_run(serial, "pull", f"{REMOTE}/{name}", local)
    return json.loads(local.read_text())


def summarize(results):
    print("\n==================== M0 RESULT ====================")
    rows = []
    for engine, data in results.items():
        run = data.get("run")
        if not run:
            continue
        rows.append((
            engine,
            run["fps"],
            run["speed_vs_hardware"],
            run["native_share_pct"],
            data["build"]["ms"] / 1000.0,
            data["peak_rss_kb"]["final"] / 1024.0,
            run["frames_over_budget"],
        ))
    width = max((len(r[0]) for r in rows), default=6)
    print(f"{'engine'.ljust(width)}   fps   x60Hz  native%   build s   RSS MiB  slow frames")
    for engine, fps, speed, share, build_s, rss, slow in rows:
        print(f"{engine.ljust(width)} {fps:6.1f}  {speed:5.2f}x  {share:6.1f}%  {build_s:7.1f}  {rss:8.1f}  {slow:11d}")

    hashes = {e: {f: h for f, h in d.get("frame_hashes", [])} for e, d in results.items() if d.get("run")}
    if len(hashes) > 1:
        reference = "interp" if "interp" in hashes else next(iter(hashes))
        for engine, table in hashes.items():
            if engine == reference:
                continue
            shared = sorted(set(table) & set(hashes[reference]))
            bad = [f for f in shared if table[f] != hashes[reference][f]]
            if not shared:
                print(f"hashes: {engine} vs {reference}: no overlapping frames")
            elif bad:
                print(f"hashes: {engine} vs {reference}: MISMATCH at frames {bad[:8]} of {len(shared)} compared")
            else:
                print(f"hashes: {engine} vs {reference}: identical over {len(shared)} checkpoints")
    print("===================================================")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--rom", required=True)
    parser.add_argument("--serial", help="adb device serial, if several are attached")
    parser.add_argument("--frames", type=int, default=1800)
    parser.add_argument("--interp-frames", type=int, default=600,
                        help="the oracle is slow; measure it over fewer frames")
    parser.add_argument("--engines", default="interp,tcc",
                        help="comma separated: interp,tcc,tccso,dylib")
    parser.add_argument("--dylib", help="PC-compiled translation library for engine dylib")
    parser.add_argument("--pin-big", action="store_true")
    parser.add_argument("--cache", action="store_true", help="let tcc reuse its compiled object")
    parser.add_argument("--hash-every", type=int, default=60)
    parser.add_argument("--profile-frames", type=int, default=240,
                        help="boot profile window; too short and the game's IWRAM code "
                             "is not installed yet, so it never gets translated")
    parser.add_argument("--part-instrs", type=int, default=None,
                        help="instructions per separately linked library; 0 = one library")
    parser.add_argument("--extra", default="",
                        help="extra flags passed straight to the probe")
    parser.add_argument("--clean", action="store_true", help="remove everything from the device after")
    args = parser.parse_args()

    serials = common.devices()
    if not serials:
        raise SystemExit("no device: connect a phone with USB debugging on and run `adb devices`")
    serial = args.serial or serials[0]
    if len(serials) > 1 and not args.serial:
        print(f"several devices attached; using {serial} (--serial to choose)")

    engines = [e.strip() for e in args.engines.split(",") if e.strip()]
    if "dylib" in engines and not args.dylib:
        raise SystemExit("--engines dylib needs --dylib <file> (scripts/build_dylib_ndk.py)")

    reports = common.ROOT / "out/reports" / serial.replace(":", "_")
    reports.mkdir(parents=True, exist_ok=True)
    push(serial, args.rom, args.dylib)

    common_flags = f"--hash-every {args.hash_every} --profile-frames {args.profile_frames}"
    if args.pin_big:
        common_flags += " --pin-big"

    results = {}
    try:
        for engine in engines:
            frames = args.interp_frames if engine == "interp" else args.frames
            extra = common_flags
            if args.extra:
                extra += " " + args.extra
            if engine == "tccso" and args.part_instrs is not None:
                extra += f" --part-instrs {args.part_instrs}"
            if engine in ("tcc", "tccso") and (args.cache or engine == "tccso"):
                # tccso writes its shared object there, so it is not optional.
                extra += " --cache cache"
            if engine == "dylib":
                extra += " --dylib translation.so"
            results[engine] = probe(serial, engine, frames, extra, reports)
    finally:
        if args.clean:
            shell(serial, f"rm -rf {REMOTE}")
    summarize(results)
    print(f"reports: {reports}")
