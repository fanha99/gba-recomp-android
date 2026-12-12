#!/usr/bin/env python3
"""Apply this repo's patches to the pinned upstream engine.

`vendor/gba-recomp` is a submodule at a fixed upstream commit, and this is
how it stops being byte-identical to it: every change we need in the engine
lives in `patches/` as a file you can read, and is applied to the checkout
before anything is built. The submodule itself is never committed to, so a
clone still gets upstream's own history and `git submodule update` still
works - the patches simply go on again.

Idempotent: a patch already in the tree is recognised (it reverse-applies)
and skipped, so running this twice, or building twice, changes nothing.

Run it directly to see what is applied:

    python scripts/patch_vendor.py --status
"""
from pathlib import Path
import argparse
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
VENDOR = ROOT / "vendor" / "gba-recomp"
PATCHES = ROOT / "patches"


def git(*args, check=True):
    return subprocess.run(
        ["git", "-C", str(VENDOR), *args],
        capture_output=True,
        text=True,
        check=False,
    ) if not check else subprocess.run(
        ["git", "-C", str(VENDOR), *args],
        capture_output=True,
        text=True,
        check=True,
    )


def applies(patch, reverse=False):
    """Would this patch apply (or un-apply) cleanly to the checkout?"""
    args = ["apply", "--check"]
    if reverse:
        args.append("--reverse")
    args.append(str(patch))
    return git(*args, check=False).returncode == 0


def apply_one(patch):
    """-> 'already there' | 'applied' | raises"""
    if applies(patch, reverse=True):
        return "already there"
    if applies(patch):
        git("apply", str(patch))
        return "applied"
    # Line endings are the usual reason a patch written on one machine will
    # not go on cleanly on another; it is worth one more try before giving up.
    if git("apply", "--check", "--ignore-whitespace", str(patch), check=False).returncode == 0:
        git("apply", "--ignore-whitespace", str(patch))
        return "applied (whitespace ignored)"
    raise SystemExit(
        f"{patch.name} does not apply to {VENDOR}.\n"
        "The submodule is probably at a different commit than the patch was "
        "written against, or someone has edited it by hand. Reset it with\n"
        "    git submodule update --init --force vendor/gba-recomp\n"
        "and run this again."
    )


def main(status_only=False):
    if not (VENDOR / ".git").exists():
        raise SystemExit(
            f"{VENDOR} is not checked out. Run:\n"
            "    git submodule update --init --depth 1"
        )
    patches = sorted(PATCHES.glob("*.patch")) if PATCHES.is_dir() else []
    if not patches:
        print("no patches")
        return
    for patch in patches:
        if status_only:
            state = "applied" if applies(patch, reverse=True) else "not applied"
            print(f"{patch.name}: {state}")
        else:
            print(f"{patch.name}: {apply_one(patch)}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--status", action="store_true", help="report, change nothing")
    args = parser.parse_args()
    sys.exit(main(args.status))
