"""Run the built native desktop app on a real display, with a tiny loopback mirror."""
import argparse
import base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tests" / "fixtures" / "kqvk.json"


class Server(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        target = urlsplit(self.path)
        name = target.path.rsplit("/", 1)[-1]
        if (target.hostname != "tablebase.sesse.net" or target.path != "/syzygy/3-4-5/" + name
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
        try:
            self.wfile.write(data[:35])
            self.wfile.flush()
            if name.endswith(".rtbw") and sum(n == name for n, _ in self.server.transfers) == 1:
                deadline = time.monotonic() + 8
                while not (self.server.evidence / "pause-requested.txt").exists() and time.monotonic() < deadline:
                    time.sleep(0.03)
                self.wfile.write(data[35:40])
                return  # Keep the first exchange short; subsequent byte ranges are real.
            self.wfile.write(data[35:])
        except (BrokenPipeError, ConnectionResetError):
            pass  # The application's paused connection is closed intentionally.


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--evidence", required=True, type=Path)
    args = parser.parse_args()
    evidence = args.evidence.resolve()
    evidence.mkdir(parents=True, exist_ok=True)

    tables = {k: base64.b64decode(v, validate=True) for k, v in json.loads(FIXTURE.read_text()).items()}
    server = ThreadingHTTPServer(("127.0.0.1", 0), Server)
    server.tables = tables
    server.transfers = []
    server.evidence = evidence
    for cached in ("PASS.txt", "FAILED.txt", "pause-requested.txt"):
        (evidence / cached).unlink(missing_ok=True)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        env = os.environ.copy()
        for key in list(env):
            if key.lower() in ("http_proxy", "https_proxy", "all_proxy", "no_proxy", "request_method"):
                del env[key]
        addr = "http://127.0.0.1:" + str(server.server_port)
        env.update(all_proxy=addr, ALL_PROXY=addr, http_proxy=addr, https_proxy=addr, SYZYGY_DESKTOP_SMOKE="1")
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work) / "library with spaces"
            wdl = folder / "Syzygy345WDL" / "KQvK.rtbw"
            wdl.parent.mkdir(parents=True)
            wdl.write_bytes(tables[wdl.name][:17])
            result = subprocess.run(
                [str(args.exe.resolve()), "--no-update", "--library", str(folder), "--desktop-smoke", str(evidence)],
                cwd=work, env=env, capture_output=True, timeout=100, check=False,
            )
            (evidence / "window-log.txt").write_bytes(result.stdout + result.stderr)
            assert result.returncode == 0, (result.returncode, result.stdout, result.stderr,
                (evidence / "FAILED.txt").read_text() if (evidence / "FAILED.txt").exists() else "")
            assert (evidence / "PASS.txt").is_file(), "native smoke did not run"
            for name in ("library.png", "transfers.png", "settings.png"):
                assert (evidence / name).read_bytes().startswith(b"\x89PNG\r\n\x1a\n"), f"missing rendered frame: {name}"
            for name, blob in tables.items():
                dests = list(folder.rglob(name))
                assert len(dests) == 1 and dests[0].read_bytes() == blob and not list(folder.rglob(name + ".part")), name
            wdl_ranges = [r for n, r in server.transfers if n == "KQvK.rtbw"]
            assert len(wdl_ranges) == 2 and wdl_ranges[0] == "bytes=17-" and wdl_ranges[1], (
                f"Expected legacy resume, then a second byte range after desktop Pause/Resume: {server.transfers}"
            )
            (evidence / "requests.json").write_text(json.dumps(server.transfers, indent=2) + "\n")
            print((evidence / "PASS.txt").read_text().strip())
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


if __name__ == "__main__":
    main()
