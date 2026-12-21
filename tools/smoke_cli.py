"""Exercise the actual console entry point, source or frozen. Loopback only."""
import argparse
import base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tests" / "kqvk-fixture.json"


class Proxy(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        parts = urlsplit(self.path)
        name = parts.path.rsplit("/", 1)[-1]
        if (parts.hostname != "tablebase.sesse.net" or parts.path != "/syzygy/3-4-5/" + name
                or name not in self.server.tables):
            self.send_error(404)
            return
        data = self.server.tables[name]
        r = self.headers.get("Range")
        self.server.transfers.append((name, r))
        self.send_response(206 if r else 200)
        if r:
            start = int(r.removeprefix("bytes=").removesuffix("-"))
            self.send_header("Content-Range", f"bytes {start}-{len(data)-1}/{len(data)}")
            data = data[start:]
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def check_cli(cli):
    blobs = {k: base64.b64decode(v, validate=True) for k, v in json.loads(FIXTURE.read_text()).items()}
    server = ThreadingHTTPServer(("127.0.0.1", 0), Proxy)
    server.tables = blobs.copy()
    server.transfers = []
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        # Force every child request to a localhost fixture. No external service or CI secrets.
        env = os.environ.copy()
        for key in list(env):
            if key.lower() in ("http_proxy", "https_proxy", "all_proxy", "no_proxy", "request_method"):
                del env[key]
        addr = "http://127.0.0.1:" + str(server.server_port)
        env.update(http_proxy=addr, https_proxy=addr, all_proxy=addr, no_proxy="localhost,127.0.0.1",
                   TERM="dumb", NO_COLOR="1")
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work) / "library with spaces"
            def run(args, *, code=0, lines="", has=()):
                p = subprocess.run(cli + args, input=lines, cwd=work, env=env, encoding="utf-8",
                                   errors="replace", capture_output=True, timeout=60)
                output = p.stdout + p.stderr
                assert p.returncode == code, (args, code, p.returncode, output)
                for fragment in has:
                    assert fragment in output, (args, fragment, output)
                return output

            run(["--version"], has=["1.1"])
            run(["catalog"], has=["3022 files | 18550113699360 bytes"])
            run(["catalog", "--material", "KQvK", "--list"], has=["2 files | 5664 bytes", "KQvK.rtbw", "KQvK.rtbz"])
            run(["--no-update"], lines="", has=["MAIN MENU"])  # EOF must not start a default job
            run(["--no-update"], lines="bad\nd\nb\n1\nb\nq\n", has=["Choose a listed", "SUPPORT THE PROJECT", "SELECT GENERATION"])
            # User's normal menu with quoted path, material filter, both formats, and no sleep lock.
            run(["--no-update"], lines=f'1\n1\n2\n"{folder}"\n1\nKQvK\n2\n\nq\n',
                has=["Downloaded: 2", "All selected files verified."])
            assert len(server.transfers) == 2, server.transfers
            common = ["--path", str(folder), "--material", "KQvK"]
            for name, data in blobs.items():
                target = next(folder.rglob(name))
                assert target.read_bytes() == data
            # Noninteractive validation, actual menu verification; no HEAD or index request.
            run(["verify", *common], has=["Verified copies: 2", "Missing: 0"])
            run(["--no-update"], lines=f"2\n1\n{folder}\n1\nKQvK\n\nq\n", has=["Verified copies: 2"])
            run(["download", *common, "--mirror", "sesse"], has=["Existing verified: 2"])
            assert len(server.transfers) == 2
            # A v1.0-style partial and a same-length corruption with a plausible header.
            wdl = next(folder.rglob("KQvK.rtbw")); dtz = next(folder.rglob("KQvK.rtbz"))
            wdl.write_bytes(wdl.read_bytes()[:31])
            data = dtz.read_bytes()
            dtz.write_bytes(data[:-1] + bytes([data[-1] ^ 1]))
            run(["verify", *common], code=1, has=["Invalid: 2"])
            sleep_state = "Sleep prevention: active" if sys.platform in ("win32", "darwin") else "Sleep prevention:"
            run(["download", *common, "--mirror", "sesse", "--keep-awake"], has=["Downloaded: 2", sleep_state])
            assert ("KQvK.rtbw", "bytes=31-") in server.transfers, server.transfers
            run(["verify", *common, "--type", "dtz"], has=["Verified copies: 1"])
            # Permanent HTTP error must not masquerade as success; only .part is visible to us.
            part = wdl.with_name(wdl.name + ".part")
            wdl.replace(part)
            part.write_bytes(part.read_bytes()[:8])
            del server.tables["KQvK.rtbw"]
            run(["download", *common, "--type", "wdl", "--mirror", "sesse"], code=1, has=["HTTP 404", "Failed: 1"])
            assert part.stat().st_size == 8 and not wdl.exists()
            run(["verify", *common], code=1, has=["Partial: 1", "Verified copies: 1"])
            part.unlink()
            run(["verify", *common], code=1, has=["Missing: 1"])
            run(["catalog", "--material", "NoSuchEnding"], code=1, has=["No matching table"])
    finally:
        server.shutdown(); server.server_close(); thread.join(timeout=5)
    print("PASS: actual CLI/menu, catalog, fixture download, resume, repair, skip, offline verify, failed mirror, missing and partial.")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--exe", type=Path, help="Test the packaged native executable instead of source")
    args = p.parse_args()
    check_cli([str(args.exe.resolve())] if args.exe else [sys.executable, str(ROOT / "syzygy_manager.py")])
