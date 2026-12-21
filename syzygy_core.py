"""Standard Syzygy inventory, verified transfers and offline checks (stdlib only)."""
from __future__ import annotations

from collections import defaultdict
from contextlib import contextmanager
from dataclasses import dataclass
import hashlib
import http.client
import os
from pathlib import Path
import re
import shutil
import stat
import time
import urllib.error
import urllib.request

VERSION = "1.1"
LICHESS = "https://tablebase.lichess.ovh/tables/standard/"
SESSE = "http://tablebase.sesse.net/syzygy/"
WDL_MAGIC = bytes.fromhex("71 e8 23 5d")
DTZ_MAGIC = bytes.fromhex("d7 66 0c a5")
CHUNK = 256 * 1024
TIMEOUT = 30
CATALOG = Path(__file__).resolve().parent / "data" / "standard.tsv"
CATALOG_SHA256 = "b5ebbbaaf0477778a5502b33f1f77f2d4d634e16236cfa356f7983e86f17d1b6"
TABLE = re.compile(r"(K[QRBNP]*vK[QRBNP]*)\.(rtbw|rtbz)")
GROUPS = ("345", "6", "7")
KINDS = ("wdl", "dtz")


class ManagerError(Exception):
    """Report a recoverable operation error without claiming completion."""


class TransferError(ManagerError):
    def __init__(self, message, *, retry=True, restart=False):
        super().__init__(message)
        self.retry, self.restart = retry, restart


@dataclass(frozen=True)
class Table:
    relative: str
    size: int
    digest: str

    @property
    def name(self):
        return self.relative.rsplit("/", 1)[-1]

    @property
    def group(self):
        pieces = len(self.name.split(".")[0]) - 1
        return "345" if pieces <= 5 else str(pieces)

    @property
    def kind(self):
        return "wdl" if self.name.endswith(".rtbw") else "dtz"

    @property
    def folder(self):
        return "Syzygy" + self.group + self.kind.upper()

    def url(self, mirror):
        if mirror == "lichess":
            return LICHESS + self.relative
        if mirror != "sesse":
            raise ValueError(f"Unknown mirror: {mirror}")
        prefix = "3-4-5" if self.group == "345" else self.group + "-" + self.kind.upper()
        return SESSE + prefix + "/" + self.name

    @property
    def magic(self):
        return WDL_MAGIC if self.kind == "wdl" else DTZ_MAGIC


def load_catalog(path=CATALOG):
    """Refuse an incomplete, ambiguous or nonstandard built-in catalog."""
    tables = []
    names = set()
    raw = Path(path).read_bytes()
    if hashlib.sha256(raw).hexdigest() != CATALOG_SHA256:
        raise ManagerError("Missing or altered table catalog. Restore it from the same release.")
    for line in raw.decode("ascii").splitlines():
        if line.startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) != 3:
            raise ManagerError("Malformed built-in table catalog.")
        rel, size, digest = cols
        if not size.isdecimal() or not re.fullmatch(r"[a-f0-9]{64}", digest):
            raise ManagerError("Malformed size or digest in the catalog.")
        t = Table(rel, int(size), digest)
        if (not TABLE.fullmatch(t.name) or t.name in names or t.group not in GROUPS
                or t.size < 16 or t.size % 64 != 16):
            raise ManagerError("Invalid or duplicate table in the catalog.")
        if t.group == "7":
            parts = rel.split("/")
            if len(parts) != 3 or parts[0] != "7" or not re.fullmatch(
                r"(?:4v3|5v2|6v1)_pawn(?:ful|less)", parts[1]
            ):
                raise ManagerError("Invalid 7-piece mirror directory.")
        else:
            directory = "3-4-5" if t.group == "345" else t.group
            if rel != f"{directory}-{t.kind}/{t.name}":
                raise ManagerError("Invalid table directory.")
        names.add(t.name)
        tables.append(t)
    if len(tables) != 3022 or any(
        name[:-1] + ("w" if name.endswith("z") else "z") not in names for name in names
    ):
        raise ManagerError("Incomplete built-in WDL / DTZ catalog.")
    return tuple(sorted(tables, key=lambda x: x.name))


def select(tables, group, kind, material=None):
    rows = [t for t in tables if (group == "all" or t.group == group)
            and (kind == "both" or t.kind == kind)
            and (not material or t.name.split(".")[0].lower() == material.lower())]
    if not rows:
        raise ManagerError("No matching table. Use a standard material name, e.g. KQvK.")
    return rows


def regular_size(path, *, mutable=False):
    """None is missing. Never write through an unexpected file link/device."""
    try:
        s = path.lstat()
    except FileNotFoundError:
        return None
    if not stat.S_ISREG(s.st_mode) or (mutable and s.st_nlink > 1):
        raise ManagerError(f"Not a regular {'unlinked partial ' if mutable else ''}file: {path}")
    return s.st_size


def is_verified(path, t, checking=None):
    if regular_size(path) != t.size:
        return False
    h = hashlib.sha256()
    with path.open("rb") as f:
        first = f.read(4)
        if first != t.magic:
            return False
        h.update(first)
        done, last_update = 4, time.monotonic()
        if checking:
            checking(t.name, done, t.size)
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
            done += len(block)
            if checking and (time.monotonic() - last_update >= 1 or done == t.size):
                checking(t.name, done, t.size)
                last_update = time.monotonic()
    return h.hexdigest() == t.digest


def _prefix_ok(path, magic):
    with path.open("rb") as f:
        return magic.startswith(f.read(4))


class Rate:
    """Per-file exponential smoothing; use new bytes, not pre-existing data (PR #1)."""
    def __init__(self, offset, now=None):
        self.done = offset
        self.when = time.monotonic() if now is None else now
        self.speed = None

    def sample(self, done, total, now=None):
        now = time.monotonic() if now is None else now
        elapsed, delta = now - self.when, done - self.done
        if elapsed > 0 and delta > 0:
            instant = delta / elapsed
            self.speed = instant if self.speed is None else 0.2 * instant + 0.8 * self.speed
            self.when, self.done = now, done
        eta = (max(0, total - done) / self.speed) if self.speed and total else None
        return self.speed, eta


def _open(url, offset, opener):
    headers = {"User-Agent": f"SyzygyManager/{VERSION}", "Accept-Encoding": "identity"}
    if offset:
        headers["Range"] = f"bytes={offset}-"
    try:
        return opener(urllib.request.Request(url, headers=headers), timeout=TIMEOUT)
    except urllib.error.HTTPError as e:
        with e:
            code = e.code
        raise TransferError(f"HTTP {code}", retry=code in (408, 416, 425, 429) or 500 <= code < 600,
                            restart=code == 416) from e
    except (OSError, http.client.HTTPException) as e:
        raise TransferError(f"Cannot connect: {e}") from e


def _transfer(t, url, part, offset, progress, opener):
    with _open(url, offset, opener) as r:
        headers, code = r.info(), r.getcode()
        if headers.get("Content-Encoding", "identity").lower() != "identity":
            raise TransferError("Unexpected content encoding; no bytes appended.", retry=False)
        if code == 206:
            crange = headers.get("Content-Range", "")
            if not offset or crange.lower() != f"bytes {offset}-{t.size-1}/{t.size}":
                raise TransferError("Incorrect Content-Range; no bytes appended.", restart=True)
        elif code == 200 and not headers.get("Content-Range"):
            # A server ignoring Range is sending the whole file. Overwrite from zero
            # without truncating first: an interrupted fallback won't erase the old tail.
            offset = 0
        else:
            raise TransferError(f"Unexpected response HTTP {code}.", restart=True)
        length = headers.get("Content-Length")
        if length is not None and (not length.isdecimal() or int(length) != t.size - offset):
            raise TransferError("Advertised length disagrees with catalog; no bytes appended.", restart=True)
        already = regular_size(part, mutable=True)
        if offset and already != offset:
            raise ManagerError("Partial changed while preparing transfer; another writer?")
        mode = "r+b" if already is not None else "xb"
        with part.open(mode) as f:
            f.seek(offset)
            position = offset
            rate = Rate(offset)
            while True:
                try:
                    block = r.read(CHUNK)
                except (OSError, http.client.HTTPException) as e:
                    raise TransferError(f"Interrupted response: {e}") from e
                if not block:
                    break
                if len(block) > t.size - position:
                    raise TransferError("Body exceeds the catalog size.", restart=True)
                magic_bytes = min(len(block), max(0, 4 - position))
                if magic_bytes and block[:magic_bytes] != t.magic[position:position + magic_bytes]:
                    raise TransferError("Wrong table header; response not installed.", restart=True)
                f.write(block)
                position += len(block)
                now = time.monotonic()
                if progress and (now - rate.when >= 0.4 or position == t.size):
                    speed, eta = rate.sample(position, t.size, now)
                    progress(position, t.size, speed, eta)
            if position != t.size:
                raise TransferError(f"Short response: {position}/{t.size} bytes; partial kept.")
            f.truncate(t.size)
            f.flush()
            os.fsync(f.fileno())


def fetch(t, directory, mirror, *, attempts=3, report=print, progress=None,
          opener=None, pause=time.sleep, checking=None):
    """Return 'downloaded' or 'existing' only after complete SHA-256 validation."""
    directory = Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    if directory.is_symlink() or not directory.is_dir():
        raise ManagerError(f"Invalid managed directory: {directory}")
    final = directory / t.name
    part = directory / (t.name + ".part")
    n = regular_size(final)
    if n == t.size and is_verified(final, t, checking):
        return "existing"
    p = regular_size(part, mutable=True)
    if p is None and n is not None and 0 < n < t.size and _prefix_ok(final, t.magic):
        # v1.0 saved incomplete bytes under the engine-visible filename.
        os.replace(final, part)
    restart = False
    if attempts < 1:
        raise ValueError("attempts must be positive")
    for attempt in range(1, attempts + 1):
        p = regular_size(part, mutable=True) or 0
        if not restart and p == t.size and is_verified(part, t, checking):
            os.replace(part, final)
            return "downloaded"
        offset = p if not restart and 0 < p < t.size and _prefix_ok(part, t.magic) else 0
        try:
            _transfer(t, t.url(mirror), part, offset, progress, opener or urllib.request.urlopen)
            if not is_verified(part, t, checking):
                raise TransferError("SHA-256 or header mismatch. Not installed.", restart=True)
            os.replace(part, final)
            return "downloaded"
        except TransferError as e:
            if not e.retry or attempt >= attempts:
                raise
            restart = e.restart
            report(f"{e} Retrying ({attempt + 1}/{attempts})" + (" from byte zero." if restart else "."))
            pause(min(2 ** (attempt - 1), 8))
    raise AssertionError("unreachable")


@contextmanager
def library_lock(base):
    """Coordinate downloads by this app. A persistent lockfile has no stale-lock issue."""
    base = Path(base)
    base.mkdir(parents=True, exist_ok=True)
    path = base / ".syzygy-manager.lock"
    regular_size(path, mutable=True)
    with path.open("a+b") as f:
        if os.name == "nt":
            import msvcrt
            if f.seek(0, os.SEEK_END) == 0:
                f.write(b"0"); f.flush()
            f.seek(0)
            try:
                msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
            except OSError as e:
                raise ManagerError("Another download already holds this folder lock.") from e
            try:
                yield
            finally:
                f.seek(0); msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)
        else:
            import fcntl
            try:
                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as e:
                raise ManagerError("Another download already holds this folder lock.") from e
            try:
                yield
            finally:
                fcntl.flock(f, fcntl.LOCK_UN)


def space(base, tables):
    root = Path(base).absolute()
    probe = root
    while not probe.exists() and probe != probe.parent:
        probe = probe.parent
    needed = 0
    for t in tables:
        directory = root / t.folder
        if directory.is_symlink():
            raise ManagerError(f"Refusing a linked output directory: {directory}")
        n = regular_size(directory / t.name)
        p = regular_size(directory / (t.name + ".part"), mutable=True)
        if n == t.size:
            continue
        if p is not None:
            reusable = min(t.size, p)  # .part may be safely overwritten without duplication
        elif n is not None and 0 < n < t.size and _prefix_ok(directory / t.name, t.magic):
            reusable = n  # old v1.0-style partial can be renamed in place
        else:
            reusable = 0
        needed += t.size - reusable
    return needed, shutil.disk_usage(probe).free


@dataclass
class Verification:
    valid: int = 0
    missing: int = 0
    partial: int = 0
    invalid: int = 0
    unchecked: int = 0
    duplicates: int = 0

    @property
    def ok(self):
        return not (self.missing or self.partial or self.invalid or self.unchecked)


def verify(base, tables, report=print, checking=None):
    """Find files recursively, including arbitrary engine layouts, without a network request."""
    base = Path(base)
    if not base.is_dir():
        raise ManagerError(f"Not a directory: {base}")
    selected = {t.name: t for t in tables}
    copies = defaultdict(list)
    partials = set()
    result = Verification()

    def onerror(exc):
        result.unchecked += 1
        report(f"UNCHECKED: {exc}")

    for root, dirs, names in os.walk(base, onerror=onerror, followlinks=False):
        dirs.sort()
        for name in sorted(names):
            if name in selected:
                copies[name].append(Path(root) / name)
            elif name.endswith(".part") and name[:-5] in selected:
                partials.add(name[:-5])
    for name in sorted(selected):
        paths = copies[name]
        if not paths:
            if name in partials:
                result.partial += 1; report(f"PARTIAL: {name}")
            else:
                result.missing += 1; report(f"MISSING: {name}")
            continue
        if len(paths) > 1:
            result.duplicates += len(paths) - 1
            report(f"DUPLICATE: {name} has {len(paths)} copies; checking each.")
        for path in paths:
            try:
                valid = is_verified(path, selected[name], checking)
            except (ManagerError, OSError) as exc:
                onerror(exc)
                continue
            if valid:
                result.valid += 1
            else:
                result.invalid += 1; report(f"INVALID (size, header or SHA-256): {path}")
    return result
