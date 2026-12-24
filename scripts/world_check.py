#!/usr/bin/env python3
"""Checks that an optimization changed no pixel, and what it gained.

  python scripts/world_check.py baseline          before the change
  python scripts/world_check.py compare           after it
  python scripts/world_check.py bench             timings only

Options after the verb go to the world, e.g. `baseline preset=low`.
Results are kept in results/world-check, which git ignores. A baseline only
counts for the same GPU, driver, size and quality.
"""
import hashlib
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
KEPT = ROOT / "results" / "world-check"
EXE = ROOT / "target" / "release" / ("world.exe" if sys.platform == "win32" else "world")
# One start each, as building the world takes the longest. The films cross the
# garden, the forest, open air and the sea, by day and at dusk.
FILMS = {
    "tour": ["tour=0..60", "frames=16"],
    "dusk": ["hour=17..21", "wind=0.8", "clouds=0.6", "orbit=0..40", "frames=8"],
    "coast": ["at=250,14,-930", "look=215,6,-820", "hour=10", "wind=0.7", "orbit=0..20", "frames=8"],
}
BENCHES = {
    "glade": [],
    "coast": ["at=250,14,-930", "look=215,6,-820"],
    "above": ["at=106,160,-552", "look=200,10,-300"],
}


def run(arguments):
    done = subprocess.run([str(EXE), *arguments], cwd=ROOT, capture_output=True, text=True)
    if done.returncode:
        sys.exit(f"{' '.join(arguments)} failed:\n{done.stdout[-800:]}\n{done.stderr[-2000:]}")
    return done.stdout


def film(place, extra):
    for name, arguments in FILMS.items():
        folder = place / name
        folder.mkdir(parents=True, exist_ok=True)
        for old in folder.glob("*.png"):
            old.unlink()
        # GPUs fill their queues in any order, which decides ties between surfels.
        # Three frames each are enough to see a change.
        run([*extra, *arguments, "stable=on", "settle=3", f"movie={folder}"])
        print(f"filmed {name}")


def digests(place):
    return {str(path.relative_to(place)).replace("\\", "/"): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in sorted(place.rglob("*.png"))}


def bench(extra):
    for name, arguments in BENCHES.items():
        lines = run([*extra, *arguments, "bench=120"]).splitlines()
        start = next((i for i, line in enumerate(lines) if line.startswith("BENCH")), 0)
        print(f"--- {name}")
        print("\n".join(lines[start:]))


def main():
    verb, extra = (sys.argv[1] if len(sys.argv) > 1 else ""), sys.argv[2:]
    if verb == "baseline":
        film(KEPT / "baseline", extra)
        (KEPT / "options.json").write_text(json.dumps(extra))
        # Some GPUs may not repeat themselves; then nothing can be bit-equal.
        film(KEPT / "again", extra)
        moved = [name for name, digest in digests(KEPT / "again").items() if digests(KEPT / "baseline")[name] != digest]
        print(f"NOT REPEATABLE, find out why first: {moved}" if moved else "The baseline repeats exactly.")
    elif verb == "compare":
        extra = extra or json.loads((KEPT / "options.json").read_text())
        film(KEPT / "now", extra)
        before, now = digests(KEPT / "baseline"), digests(KEPT / "now")
        moved = sorted(name for name in before.keys() | now.keys() if before.get(name) != now.get(name))
        print(f"DIFFERENT in {len(moved)} of {len(before)} images: {moved}" if moved else f"BIT-EQUAL in all {len(before)} images.")
        sys.exit(bool(moved))
    elif verb == "bench":
        bench(extra)
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
