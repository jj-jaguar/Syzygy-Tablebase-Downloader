"""Opt-in real public mirror test. Three small WDL/DTZ pairs; never bulk."""
import argparse
from pathlib import Path
import subprocess
import tempfile

SETS = (("345", "KQvK"), ("6", "KPPPPvK"), ("7", "KPPPPPvK"))


def cli(exe, args):
    p = subprocess.run([exe, *args], capture_output=True, encoding="utf-8", errors="replace", timeout=150)
    print(p.stdout, p.stderr, flush=True)
    if p.returncode:
        raise SystemExit(p.returncode)
    return p.stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--smallest-only", action="store_true", help="Only KQvK, 5,664 bytes per mirror")
    args = parser.parse_args()
    exe = str(args.exe.resolve())
    pairs = SETS[:1] if args.smallest_only else SETS
    with tempfile.TemporaryDirectory() as work:
        for pieces, material in pairs:
            lichess = Path(work) / "Lichess library"
            sesse = Path(work) / "Sesse library"
            selector = ["--pieces", pieces, "--material", material, "--type", "both"]
            print(f"{pieces} {material}: Lichess HTTPS, then resume on Sesse", flush=True)
            result = cli(exe, ["download", "--path", str(lichess), "--mirror", "lichess", *selector])
            assert "Installed: 2" in result
            files = sorted(lichess.rglob(material + ".rtb?"))
            assert len(files) == 2, files
            for source in files:
                dest = sesse / source.relative_to(lichess)
                dest.parent.mkdir(parents=True, exist_ok=True)
                if dest.suffix == ".rtbz":
                    dest = dest.with_name(dest.name + ".part")
                with source.open("rb") as stream:
                    dest.write_bytes(stream.read(41))
            result = cli(exe, ["download", "--path", str(sesse), "--mirror", "sesse", *selector])
            assert "Installed: 2" in result
            assert "Verified: 2" in cli(exe, ["verify", "--path", str(sesse), *selector])
            assert "Already verified: 2" in cli(exe, ["download", "--path", str(sesse), *selector])
            # Real input check: fix exactly one same-size corruption, without changing the other table.
            wdl = next(sesse.rglob(material + ".rtbw"))
            with wdl.open("r+b") as f:
                f.seek(-1, 2)
                b = f.read(1)[0]
                f.seek(-1, 2)
                f.write(bytes([b ^ 1]))
            result = cli(exe, ["repair", "--path", str(sesse), *selector])
            assert "Installed: 1" in result and "Already verified: 1" in result
            assert "Verified: 2" in cli(exe, ["verify", "--path", str(sesse), *selector])
    print(f"PASS: {len(pairs)} catalog generations, WDL/DTZ, both public mirrors, legacy/.part resume, skip, repair and offline SHA-256.")


if __name__ == "__main__":
    main()
