"""Reproduce the canonical standard Syzygy inventory, never during app startup."""
from __future__ import annotations

import hashlib
from pathlib import Path
import re
import urllib.request

ROOT = "https://tablebase.lichess.ovh/tables/standard/"
OUT = Path(__file__).resolve().parents[1] / "data" / "standard.tsv"
NAME = re.compile(r"K[QRBNP]*vK[QRBNP]*\.rtb[wz]")
FILES = ("bytes.tsv", "sha256", "download.txt")


def build():
    raw = {}
    for key in FILES:
        with urllib.request.urlopen(ROOT + key, timeout=30) as resp:
            body = resp.read(1_000_001)
        if len(body) > 1_000_000:
            raise ValueError(f"Oversize input: {key}")
        raw[key] = body
    data = {}
    for key in FILES:
        rows = {}
        for line in raw[key].decode("ascii").splitlines():
            if key == "download.txt":
                if not line.startswith(ROOT):
                    raise ValueError(line)
                value = line[len(ROOT):]
                name = value.rsplit("/", 1)[-1]
            else:
                value, name = line.split()
            if name in rows or not NAME.fullmatch(name):
                raise ValueError(name)
            rows[name] = value
        data[key] = rows
    names = set(data["bytes.tsv"])
    if len(names) != 3022 or any(set(table) != names for table in data.values()):
        raise ValueError("Unexpected or inconsistent official catalog; review before updating")
    header = "# Standard Syzygy: Lichess-relative path, exact bytes, SHA-256.\n"
    for key, body in raw.items():
        header += f"# {ROOT}{key} sha256={hashlib.sha256(body).hexdigest()}\n"
    lines = []
    for name in sorted(names):
        n = int(data["bytes.tsv"][name])
        digest = data["sha256"][name]
        path = data["download.txt"][name]
        if n < 16 or n % 64 != 16 or not re.fullmatch(r"[a-f0-9]{64}", digest):
            raise ValueError(name)
        if not re.fullmatch(r"(?:3-4-5-(?:wdl|dtz)|6-(?:wdl|dtz)|7/[456]v[123]_pawn(?:less|ful))/" + re.escape(name), path):
            raise ValueError(path)
        lines.append(f"{path}\t{n}\t{digest}\n")
    return (header + "".join(lines)).encode("ascii")


if __name__ == "__main__":
    body = build()
    OUT.write_bytes(body)
    print(f"{OUT.name}: {len(body)} bytes, SHA-256 {hashlib.sha256(body).hexdigest()}")
