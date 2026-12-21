"""Opt-in real-mirror smoke. Only three named pairs; never fetches a whole generation."""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SETS = (("345", "KQvK"), ("6", "KPPPPvK"), ("7", "KPPPPPvK"))


def run(cmd):
    proc = subprocess.run(cmd, check=False, capture_output=True, text=True, timeout=360)
    print(proc.stdout, proc.stderr, flush=True)
    if proc.returncode:
        raise SystemExit(proc.returncode)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, help="Run the real mirrors against this packaged executable")
    parser.add_argument("--smallest-only", action="store_true", help="Only KQvK (5,664 bytes per mirror)")
    args = parser.parse_args()
    cli = [str(args.exe.resolve())] if args.exe else [sys.executable, str(ROOT / "syzygy_manager.py")]
    selected = SETS[:1] if args.smallest_only else SETS
    with tempfile.TemporaryDirectory() as work:
        for group, material in selected:
            source, backup = Path(work) / "lichess", Path(work) / "sesse"
            common = ["--pieces", group, "--material", material, "--type", "both"]
            print(group, material, "Lichess", flush=True)
            run(cli + ["download", "--path", str(source), *common, "--mirror", "lichess"])
            # Simulate both v1.0-style partials and v1.1 partials, across mirrors.
            for partial in source.rglob(material + ".rtb?"):
                dest = backup / partial.relative_to(source)
                dest.parent.mkdir(parents=True, exist_ok=True)
                if dest.suffix == ".rtbz":
                    dest = dest.with_name(dest.name + ".part")
                with partial.open("rb") as f:
                    dest.write_bytes(f.read(41))
            print(group, material, "Sesse (resume or whole-file fallback)", flush=True)
            run(cli + ["download", "--path", str(backup), *common, "--mirror", "sesse"])
            run(cli + ["verify", "--path", str(backup), *common])
    print(f"Both formats for {len(selected)} selected generation(s) matched the published SHA-256 on both mirrors.")


if __name__ == "__main__":
    main()
