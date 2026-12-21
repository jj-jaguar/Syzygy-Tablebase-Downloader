"""Syzygy Manager v1.1: interactive console and scriptable CLI."""
from __future__ import annotations

import argparse
from contextlib import contextmanager
import ctypes
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import threading
import urllib.request

from syzygy_core import (
    GROUPS, KINDS, VERSION, ManagerError, fetch, library_lock, load_catalog,
    select, space, verify,
)

REPO = "jj-jaguar/Syzygy-Tablebase-Downloader"
PROJECT = "https://github.com/" + REPO
NEW_VERSION = None
DONATIONS = (
    ("Bitcoin (BTC)", "Bitcoin / BTC", "12hpLsgfXGPoFjVf1oWsbjUMPiVaSavdTi"),
    ("Ethereum (ETH)", "ERC20", "0x11ddf9da829559a2451237fc640d245883ea2793"),
    ("USDT (Tether)", "TRC20 / Tron Only", "TB37wTAiKme7CygZsgebhqo4P8xuwkPgpC"),
)


class Back(Exception):
    pass


class Donate(Exception):
    pass


class Quit(Exception):
    pass


def tty():
    return sys.stdout.isatty() and os.environ.get("TERM") != "dumb"


def color(text, code):
    return f"\033[{code}m{text}\033[0m" if tty() and "NO_COLOR" not in os.environ else text


def header(title, context=()):
    if tty():
        print("\033[2J\033[H", end="")
    print(color(f"SYZYGY MANAGER {VERSION}  |  BY JJ_JAGUAR", "96;1"))
    print(f"{PROJECT}\n")
    for line in context:
        print("  " + line)
    print(color(title, "92;1"))


def prompt(label, default="", *, special=True):
    try:
        value = input(label).strip()
    except EOFError:
        raise Quit() from None
    if value.lower() == "q":
        raise Quit()
    if special:
        if value.lower() == "b":
            raise Back()
        if value.lower() == "d":
            raise Donate()
    return value or default


def choose(title, options, context=()):
    header(title, context)
    for i, label in enumerate(options, 1):
        print(f"  [{i}] {label}")
    print("  [Enter] first option   [B] Back   [D] Donate   [Q] Quit")
    while True:
        value = prompt("Choice: ", "1")
        if value in [str(i) for i in range(1, len(options) + 1)]:
            return int(value) - 1
        print("Choose a listed number.")


def donation():
    header("SUPPORT THE PROJECT")
    for coin, network, address in DONATIONS:
        print(f"  {coin} ({network}): {address}")
    print("Check the network before sending.")
    try:
        prompt("Press Enter or B to return: ")
    except (Back, Donate):
        pass


def format_size(n):
    v = float(n)
    for unit in ("B", "KiB", "MiB", "GiB", "TiB", "PiB"):
        if v < 1024 or unit == "PiB":
            return f"{v:.2f} {unit}" if unit != "B" else f"{int(v)} B"
        v /= 1024


def format_eta(seconds):
    if seconds is None:
        return "calculating..."
    h, rem = divmod(round(seconds), 3600)
    m, s = divmod(rem, 60)
    return f"{h}:{m:02d}:{s:02d} remaining"


def show_progress(done, total, speed, eta):
    if tty():
        rate = format_size(speed) + "/s" if speed else "calculating speed"
        print(f"\r    {done / total:6.1%}   {rate}   {format_eta(eta)}   ", end="", flush=True)


def show_hashing(name, done, total):
    if tty():
        print(f"\r    Checking SHA-256: {name}  {done / total:6.1%}       ",
              end="\n" if done == total else "", flush=True)


def numeric_version(tag):
    m = re.fullmatch(r"[vV]?(\d+(?:\.\d+){0,2})", tag or "")
    if not m:
        return ()
    values = tuple(map(int, m.group(1).split(".")))
    return values + (0,) * (3 - len(values))


def check_updates():
    global NEW_VERSION
    try:
        request = urllib.request.Request(
            "https://api.github.com/repos/" + REPO + "/releases/latest",
            headers={"Accept": "application/vnd.github+json", "User-Agent": "SyzygyManager/" + VERSION},
        )
        with urllib.request.urlopen(request, timeout=4) as response:
            data = json.loads(response.read(65536))
        tag = data.get("tag_name")
        if not data.get("prerelease") and not data.get("draft") and numeric_version(tag) > numeric_version(VERSION):
            NEW_VERSION = tag
    except (OSError, ValueError, TypeError, AttributeError):
        pass  # Optional notification; never executes or downloads an update.


@contextmanager
def keep_awake(requested):
    if not requested:
        yield "disabled"
        return
    release = None
    try:
        if platform.system() == "Windows":
            api = ctypes.windll.kernel32.SetThreadExecutionState
            if api(0x80000001):  # ES_CONTINUOUS | ES_SYSTEM_REQUIRED (display may sleep)
                release = lambda: api(0x80000000)
        elif platform.system() == "Darwin":
            # Parent-PID binding also ends the inhibitor if this manager is killed.
            proc = subprocess.Popen(["caffeinate", "-i", "-w", str(os.getpid())])
            def stop_caffeinate():
                proc.terminate()
                proc.wait(timeout=5)
            if proc.poll() is None:
                release = stop_caffeinate
        elif (hasattr(sys, "getandroidapilevel") or "TERMUX_VERSION" in os.environ) and (
            shutil.which("termux-wake-lock") and shutil.which("termux-wake-unlock")
        ):
            if subprocess.run(["termux-wake-lock"], check=False).returncode == 0:
                release = lambda: subprocess.run(["termux-wake-unlock"], check=False)
    except (AttributeError, OSError, subprocess.SubprocessError):
        pass
    try:
        yield "active" if release else "not available on this device"
    finally:
        if release:
            try:
                release()
            except (OSError, subprocess.SubprocessError) as e:
                print(f"Could not release sleep prevention: {e}", file=sys.stderr)


def run_download(path, rows, mirror, awake=False, *, allow_low_space=False, interactive=False):
    with library_lock(path):
        needed, free = space(path, rows)
        print(f"Catalog: {len(rows)} selected | Estimated additional: {format_size(needed)} | Free: {format_size(free)}")
        if needed > free and not allow_low_space:
            warning = "Low disk space for this selection."
            if not interactive:
                raise ManagerError(warning + " Choose fewer tables, free space, or explicitly use --allow-low-space.")
            if prompt(warning + " Continue anyway? [y/N]: ", "n").lower() != "y":
                raise Back()
        if mirror == "sesse":
            print("Sesse uses HTTP. All files must match the bundled Lichess SHA-256 before installation.")
        downloaded = existing = failed = consecutive = 0
        with keep_awake(awake) as state:
            print(f"Sleep prevention: {state}")
            for idx, t in enumerate(rows, 1):
                print(f"[{idx}/{len(rows)}] {t.name}", flush=True)
                try:
                    result = fetch(t, path / t.folder, mirror, progress=show_progress, checking=show_hashing)
                except (ManagerError, OSError) as exc:
                    print(f"    FAILED: {exc}")
                    failed += 1
                    consecutive += 1
                    if consecutive == 3 and idx < len(rows):
                        print("Stopped after three consecutive failures. Check storage or try the other mirror.")
                        break
                else:
                    print("    " + ("Existing, SHA-256 verified." if result == "existing" else "Installed, SHA-256 verified."))
                    existing += result == "existing"
                    downloaded += result == "downloaded"
                    consecutive = 0
        unattempted = len(rows) - existing - downloaded - failed
        print(f"Downloaded: {downloaded} | Existing verified: {existing} | Failed: {failed} | Not attempted: {unattempted}")
        if failed or unattempted:
            print("Download incomplete. Rerun to retry.")
            return 1
        print("All selected files verified.")
        return 0


def run_verify(path, rows):
    print(f"Checking {len(rows)} expected files offline against the built-in SHA-256 catalog.")
    result = verify(path, rows, checking=show_hashing)
    print(f"Verified copies: {result.valid} | Missing: {result.missing} | Partial: {result.partial} | "
          f"Invalid: {result.invalid} | Unchecked: {result.unchecked} | Extra copies: {result.duplicates}")
    print("All selected files verified." if result.ok else "Verification incomplete or failed.")
    return 0 if result.ok else 1


def wizard(tables, operation):
    # Walk back one screen, not to the start. Donation returns to the same prompt.
    fields = ["group", "mirror", "path", "kind", "material", "awake"] if operation == "download" else ["group", "path", "kind", "material"]
    values = {}
    i = 0
    while i < len(fields):
        field = fields[i]
        context = [operation.title()] + [f"{k.title()}: {values[k]}" for k in fields[:i]]
        try:
            if field == "group":
                value = (*GROUPS, "all")[choose("SELECT GENERATION", ("3-4-5 pieces", "6 pieces", "7 pieces", "All (3-7)"), context)]
            elif field == "mirror":
                value = ("lichess", "sesse")[choose("SELECT MIRROR", ("Lichess (HTTPS)", "Sesse (HTTP backup)"), context)]
            elif field == "path":
                header("STORAGE PATH", context)
                raw = prompt("Folder (B: back, D: donate, Q: quit): ")
                if not raw:
                    print("Please enter a folder path.")
                    continue
                if len(raw) >= 2 and raw[0] == raw[-1] and raw[0] in ('"', "'"):
                    raw = raw[1:-1]
                if not raw.strip():
                    continue
                value = Path(raw).expanduser()
            elif field == "kind":
                value = ("both", "wdl", "dtz")[choose("TABLE TYPES", ("Both (WDL + DTZ)", "WDL only", "DTZ only"), context)]
            elif field == "material":
                header("OPTIONAL ENDGAME FILTER", context)
                value = prompt("Material (e.g. KQvK), or Enter for all: ")
                try:
                    select(tables, values["group"], values["kind"], value)
                except ManagerError as exc:
                    print(exc)
                    continue
            else:
                value = (True, False)[choose("SLEEP PREVENTION", ("Keep awake during download", "Disabled"), context)]
            values[field] = value
            i += 1
        except Back:
            if i == 0:
                return
            i -= 1
        except Donate:
            donation()
    selected = select(tables, values["group"], values["kind"], values["material"])
    if operation == "download":
        run_download(values["path"], selected, values["mirror"], values["awake"], interactive=True)
    else:
        run_verify(values["path"], selected)
    print("Press D to support the project.")
    prompt("Press Enter to return: ")


def menu(tables, *, updates=True):
    if tty():
        if os.name == "nt":
            os.system("")  # Enable virtual terminal sequences on compatible consoles.
        print(f"\033]2;SYZYGY MANAGER {VERSION}\007", end="")
    if updates:
        threading.Thread(target=check_updates, daemon=True).start()
    while True:
        try:
            note = (f"New release: {NEW_VERSION}  {PROJECT}/releases/latest",) if NEW_VERSION else ()
            op = choose("MAIN MENU", ("Download / Resume", "Verify integrity (offline SHA-256)"), note)
            wizard(tables, ("download", "verify")[op])
        except Donate:
            donation()
        except Back:
            pass
        except (ManagerError, OSError) as e:
            print(f"ERROR: {e}")
            try:
                prompt("Press Enter to return: ")
            except Donate:
                donation()
            except Back:
                pass


def parser():
    p = argparse.ArgumentParser(description="Syzygy Tablebase Manager. With no command, open the interactive menu.")
    p.add_argument("-V", "--version", action="version", version=f"Syzygy Manager {VERSION}")
    p.add_argument("--no-update", action="store_true", help="Disable the optional menu update notification.")
    sub = p.add_subparsers(dest="command")
    for action in ("download", "verify", "catalog"):
        s = sub.add_parser(action)
        if action != "catalog":
            s.add_argument("--path", type=Path, required=True, help="Library folder")
        s.add_argument("--pieces", choices=(*GROUPS, "all"), default="all" if action == "catalog" else "345")
        s.add_argument("--type", choices=(*KINDS, "both"), default="both", dest="kind")
        s.add_argument("--material", help="One exact material name, for example KQvK")
        if action == "download":
            s.add_argument("--mirror", choices=("lichess", "sesse"), default="lichess")
            s.add_argument("--keep-awake", action="store_true")
            s.add_argument("--allow-low-space", action="store_true")
        if action == "catalog":
            s.add_argument("--list", action="store_true", help="List every selected file, its bytes and SHA-256")
    return p


def main(args=None):
    options = parser().parse_args(args)
    try:
        tables = load_catalog()
        if options.command is None:
            menu(tables, updates=not options.no_update)
            return 0
        rows = select(tables, options.pieces, options.kind, options.material)
        if options.command == "catalog":
            print(f"{len(rows)} files | {sum(t.size for t in rows)} bytes")
            if options.list:
                for t in rows:
                    print(t.name, t.size, t.digest, sep="\t")
            return 0
        if options.command == "download":
            return run_download(options.path.expanduser(), rows, options.mirror, options.keep_awake,
                                allow_low_space=options.allow_low_space)
        return run_verify(options.path.expanduser(), rows)
    except Quit:
        return 0
    except KeyboardInterrupt:
        print("\nInterrupted. Unfinished downloads remain resumable.", file=sys.stderr)
        return 130
    except (OSError, ManagerError, ValueError) as e:
        print(f"ERROR: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
