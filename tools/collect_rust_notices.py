"""Preserve applicable Cargo dependency notices alongside a portable build."""
import argparse
import json
from pathlib import Path
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True, help="Cargo target triple used for the staged build")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    captured = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1",
         "--features", "desktop", "--filter-platform", args.target],
        encoding="utf-8",
    )
    metadata = json.loads(captured)
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    root = metadata["resolve"]["root"]
    active = {root}
    queue = [root]
    while queue:
        for dep in nodes[queue.pop()]["deps"]:
            if dep["pkg"] not in active and any(x["kind"] is None for x in dep["dep_kinds"]):
                active.add(dep["pkg"])
                queue.append(dep["pkg"])
    packages = sorted(
        (p for p in metadata["packages"] if p["id"] in active and p.get("source")),
        key=lambda p: (p["name"], p["version"]),
    )
    notes = ["Cargo dependencies used by the bundled GUI and CLI:", f"Target: {args.target}", ""]
    for package in packages:
        here = Path(package["manifest_path"]).parent
        files = {path for path in here.iterdir()
                 if path.is_file() and path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT"))}
        if package.get("license_file"):
            files.add(here / package["license_file"])
        key = f'{package["name"]}-{package["version"]}'
        notes += [f'{key} — {package.get("license") or "see included license file"}',
                  str(package.get("repository") or package.get("homepage") or "")]
        for f in sorted(files):
            if f.is_file() and f.stat().st_size <= 2_000_000:
                directory = args.out / key
                directory.mkdir(exist_ok=True)
                (directory / f.name).write_bytes(f.read_bytes())
                notes.append(f"  {key}/{f.name}")
        notes.append("")
    (args.out / "DEPENDENCIES.txt").write_text("\n".join(notes), encoding="utf-8")
    print(f"Recorded {len(packages)} dependency notices for {args.target}.")


if __name__ == "__main__":
    main()
