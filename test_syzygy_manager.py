"""Offline regression tests; never download a generation or depend on a public mirror."""
from collections import Counter
import contextlib
import hashlib
import io
from pathlib import Path
import tempfile
import unittest
import urllib.error
from unittest.mock import Mock, patch

import syzygy_core as c
import syzygy_manager as app


class Response(io.BytesIO):
    def __init__(self, data, status=200, **headers):
        super().__init__(data)
        self.headers = headers
        self.status = status
    def info(self):
        return self.headers
    def getcode(self):
        return self.status


class FailRead(Response):
    def read(self, n):
        raise ConnectionResetError("connection closed")


def response(data, status=200, **headers):
    headers.setdefault("Content-Length", str(len(data)))
    return Response(data, status, **headers)


class DownloadTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.d = Path(tmp.name)
        self.data = c.WDL_MAGIC + bytes(range(76))
        self.t = c.Table("3-4-5-wdl/KQvK.rtbw", len(self.data), hashlib.sha256(self.data).hexdigest())
        self.path = self.d / self.t.name
        self.part = self.d / (self.t.name + ".part")
        self.notes = []
    def fetch(self, *responses, tries=1, mirror="lichess"):
        self.open = Mock(side_effect=responses)
        return c.fetch(self.t, self.d, mirror, attempts=tries, opener=self.open,
                       pause=lambda _: None, report=self.notes.append)
    def ranged(self, offset):
        return response(self.data[offset:], 206, **{"Content-Range": f"bytes {offset}-79/80"})

    def test_short_body_is_not_published(self):
        with self.assertRaisesRegex(c.TransferError, "Short response"):
            self.fetch(response(self.data[:19], **{"Content-Length": "80"}))
        self.assertFalse(self.path.exists())
        self.assertEqual(self.part.read_bytes(), self.data[:19])

    def test_missing_length_uses_known_catalog_and_digest(self):
        self.assertEqual(self.fetch(Response(self.data)), "downloaded")
        self.assertEqual(self.path.read_bytes(), self.data)
        self.assertFalse(self.part.exists())

    def test_full_size_existing_hash_skips_without_network(self):
        self.path.write_bytes(self.data)
        self.assertEqual(self.fetch(), "existing"); self.open.assert_not_called()

    def test_complete_part_recovers_without_network(self):
        self.part.write_bytes(self.data)
        self.assertEqual(self.fetch(), "downloaded"); self.open.assert_not_called()
        self.assertEqual(self.path.read_bytes(), self.data)

    def test_v1_partial_migrated_and_resumed(self):
        self.path.write_bytes(self.data[:3])
        self.assertEqual(self.fetch(self.ranged(3), mirror="sesse"), "downloaded")
        req = self.open.call_args.args[0]
        self.assertEqual(req.get_header("Range"), "bytes=3-")
        self.assertIn("tablebase.sesse.net", req.full_url)
        self.assertEqual(self.path.read_bytes(), self.data)

    def test_no_final_name_before_full_hash(self):
        self.path.write_bytes(self.data[:19])
        with self.assertRaises(c.TransferError):
            self.fetch(TimeoutError("timeout"))
        self.assertFalse(self.path.exists())
        self.assertEqual(self.part.read_bytes(), self.data[:19])

    def test_incomplete_v1_header_never_treated_as_complete(self):
        self.path.write_bytes(self.data[:4])
        self.assertFalse(c.is_verified(self.path, self.t))

    def test_invalid_full_file_preserved_if_download_fails(self):
        invalid = self.data[:-1] + b"!"
        self.path.write_bytes(invalid)
        with self.assertRaisesRegex(c.TransferError, "SHA-256"):
            self.fetch(response(invalid))
        self.assertEqual(self.path.read_bytes(), invalid)

    def test_same_size_corrupt_repairs_not_skips(self):
        self.path.write_bytes(self.data[:-1] + b"!")
        self.assertEqual(self.fetch(response(self.data)), "downloaded")
        self.assertEqual(self.path.read_bytes(), self.data)

    def test_oversized_final_or_partial_restarts_without_stale_range(self):
        for where in (self.path, self.part):
            with self.subTest(where=where):
                where.write_bytes(self.data + b"extra")
                self.assertEqual(self.fetch(response(self.data)), "downloaded")
                self.assertIsNone(self.open.call_args.args[0].get_header("Range"))
                self.assertEqual(self.path.read_bytes(), self.data)
                self.path.unlink()

    def test_bad_partial_header_restarts_without_range(self):
        self.part.write_bytes(b"bad")
        self.fetch(response(self.data))
        self.assertIsNone(self.open.call_args.args[0].get_header("Range"))

    def test_wrong_magic_in_full_response_rejected(self):
        with self.assertRaisesRegex(c.TransferError, "header"):
            self.fetch(response(b"bad!" + self.data[4:]))
        self.assertFalse(self.path.exists())

    def test_valid_length_wrong_digest_never_published(self):
        with self.assertRaisesRegex(c.TransferError, "SHA-256"):
            self.fetch(response(self.data[:-1] + b"!"))
        self.assertFalse(self.path.exists())

    def test_hash_failure_retry_starts_clean(self):
        self.part.write_bytes(self.data[:4] + b"!")
        self.fetch(self.ranged(5), response(self.data), tries=2)
        offsets = [call.args[0].get_header("Range") for call in self.open.call_args_list]
        self.assertEqual(offsets, ["bytes=5-", None]); self.assertEqual(self.path.read_bytes(), self.data)

    def test_ignored_range_overwrites_from_zero(self):
        self.part.write_bytes(self.data[:7])
        self.assertEqual(self.fetch(response(self.data)), "downloaded")
        self.assertEqual(self.path.read_bytes(), self.data)

    def test_ignored_range_interrupted_does_not_destroy_old_tail(self):
        self.part.write_bytes(self.data[:41])
        with self.assertRaisesRegex(c.TransferError, "Short"):
            self.fetch(response(self.data[:9], **{"Content-Length": "80"}))
        self.assertEqual(self.part.read_bytes(), self.data[:41]); self.assertFalse(self.path.exists())

    def test_malformed_range_keeps_old_partial(self):
        self.part.write_bytes(self.data[:5])
        with self.assertRaisesRegex(c.TransferError, "Content-Range"):
            self.fetch(response(self.data[5:], 206, **{"Content-Range": "bytes 4-78/80"}))
        self.assertEqual(self.part.read_bytes(), self.data[:5])

    def test_416_falls_back_to_full_get(self):
        self.part.write_bytes(self.data[:5])
        self.fetch(urllib.error.HTTPError("http://example.invalid", 416, "Range", {}, None),
                   response(self.data), tries=2)
        self.assertIsNone(self.open.call_args.args[0].get_header("Range"))

    def test_invalid_or_zero_length_rejected(self):
        for value in ("0", "bogus", "-5", "81"):
            with self.subTest(value=value), self.assertRaisesRegex(c.TransferError, "length"):
                self.fetch(response(self.data, **{"Content-Length": value}))
        self.assertFalse(self.path.exists())

    def test_encoded_body_or_extra_bytes_rejected(self):
        for r in (response(self.data, **{"Content-Encoding": "gzip"}), Response(self.data + b"x")):
            with self.assertRaises(c.TransferError):
                self.fetch(r)
        self.assertFalse(self.path.exists())

    def test_http_failure_classification(self):
        for code in (404, 403):
            with self.assertRaises(c.TransferError):
                self.fetch(urllib.error.HTTPError("http://example.invalid", code, "Unavailable", {}, None), tries=3)
            self.assertEqual(self.open.call_count, 1)
        self.fetch(urllib.error.HTTPError("http://example.invalid", 503, "Busy", {}, None),
                   TimeoutError("timed out"), response(self.data), tries=3)
        self.assertEqual(self.open.call_count, 3)

    def test_read_failure_retries_without_masking_user_interrupt(self):
        self.fetch(FailRead(b""), response(self.data), tries=2)
        self.path.unlink()
        with self.assertRaises(KeyboardInterrupt):
            self.fetch(KeyboardInterrupt(), tries=3)
        self.assertEqual(self.open.call_count, 1)

    def test_filesystem_failure_not_retried_as_network(self):
        self.part.mkdir()
        with self.assertRaisesRegex(c.ManagerError, "regular"):
            self.fetch(response(self.data), tries=3)
        self.open.assert_not_called()

    def test_file_lock_excludes_another_manager_and_is_reusable(self):
        with c.library_lock(self.d):
            with self.assertRaises(c.ManagerError), c.library_lock(self.d):
                self.fail("unexpected second writer")
        with c.library_lock(self.d):
            pass

    def test_offline_verify_destinations_duplicates_partial_missing_corruption(self):
        notes = []
        self.assertEqual(c.verify(self.d, [self.t], notes.append).missing, 1)
        self.part.write_bytes(self.data[:8])
        res = c.verify(self.d, [self.t], notes.append)
        self.assertEqual((res.partial, res.missing, res.ok), (1, 0, False))
        self.part.unlink()
        self.path.write_bytes(self.data)
        another = self.d / "legacy"; another.mkdir()
        (another / self.t.name).write_bytes(self.data[:-1] + b"x")
        res = c.verify(self.d, [self.t], notes.append)
        self.assertEqual((res.valid, res.invalid, res.duplicates, res.ok), (1, 1, 1, False))

    def test_unreadable_is_not_validated(self):
        self.path.write_bytes(self.data)
        with patch.object(c, "is_verified", side_effect=PermissionError("unreadable")):
            res = c.verify(self.d, [self.t], self.notes.append)
        self.assertEqual((res.unchecked, res.valid, res.ok), (1, 0, False))
        with self.assertRaises(c.ManagerError):
            c.verify(self.d / "not-a-folder", [self.t])

    def test_space_counts_reusable_bytes(self):
        dest = self.d / self.t.folder; dest.mkdir()
        (dest / (self.t.name + ".part")).write_bytes(self.data[:9])
        needed, free = c.space(self.d, [self.t])
        self.assertEqual(needed, 71); self.assertGreaterEqual(free, 0)


class CatalogAndMenuTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = c.load_catalog()

    def test_every_format_and_generation_and_all(self):
        actual = Counter((t.group, t.kind) for t in self.rows)
        self.assertEqual(actual, {(g, k): n for g, n in zip(c.GROUPS, (145, 365, 1001)) for k in c.KINDS})
        for group in (*c.GROUPS, "all"):
            for kind in (*c.KINDS, "both"):
                rows = c.select(self.rows, group, kind)
                self.assertEqual([r.name for r in rows], sorted(r.name for r in rows))
        self.assertEqual(sum(r.size for r in self.rows), 18550113699360)

    def test_per_material_types_and_mirror_layouts(self):
        for group, material, prefix in (("345", "KQvK", "3-4-5"), ("6", "KPPPPvK", "6"), ("7", "KPPPPPvK", "7")):
            for t in c.select(self.rows, group, "both", material.lower()):
                self.assertTrue(t.url("lichess").startswith(c.LICHESS + prefix))
                self.assertTrue(t.url("sesse").startswith(c.SESSE + prefix))
                self.assertEqual(t.folder, "Syzygy" + group + t.kind.upper())
        with self.assertRaisesRegex(c.ManagerError, "No matching"):
            c.select(self.rows, "6", "both", "KQvK")

    def test_truncated_catalog_does_not_yield_partial_queue(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "index.tsv"; p.write_bytes(c.CATALOG.read_bytes()[:-79])
            with self.assertRaisesRegex(c.ManagerError, "altered"):
                c.load_catalog(p)

    def test_smoothed_eta_uses_only_new_bytes(self):
        rate = c.Rate(50, 0)
        self.assertEqual(rate.sample(50, 100, 1), (None, None))
        self.assertEqual(rate.sample(70, 100, 2), (10.0, 3.0))
        self.assertEqual(rate.sample(90, 100, 3), (12.0, 10 / 12))
        self.assertEqual(app.format_eta(3661), "1:01:01 remaining")
        self.assertEqual(app.format_eta(None), "calculating...")

    def test_stable_release_comparison(self):
        self.assertGreater(app.numeric_version("v2.0.0"), app.numeric_version("1.11"))
        self.assertEqual(app.numeric_version("v1.1.0"), app.numeric_version("1.1"))
        self.assertEqual(app.numeric_version("v2.0-rc.1"), ())

    def test_update_notification_never_downgrades_or_runs_code(self):
        for tag, expected in (("v1.0", None), ("v1.1.0", None), ("v2.0", "v2.0")):
            with patch.object(app, "NEW_VERSION", None), patch.object(app.urllib.request, "urlopen", return_value=Response(
                ('{"tag_name":"' + tag + '","prerelease":false}').encode()
            )):
                app.check_updates()
                self.assertEqual(app.NEW_VERSION, expected)

    def test_sleep_prevention_restored_on_cancellation(self):
        api = Mock(return_value=1)
        fake = type("Windll", (), {"kernel32": type("Kernel", (), {"SetThreadExecutionState": api})()})()
        with patch.object(app.platform, "system", return_value="Windows"), patch.object(app.ctypes, "windll", fake, create=True):
            with self.assertRaises(KeyboardInterrupt), app.keep_awake(True) as state:
                self.assertEqual(state, "active")
                raise KeyboardInterrupt
        self.assertEqual([x.args[0] for x in api.call_args_list], [0x80000001, 0x80000000])

    def test_macos_sleep_helper_stopped_and_termux_unlocked(self):
        proc = Mock(); proc.poll.return_value = None
        with patch.object(app.platform, "system", return_value="Darwin"), patch.object(app.subprocess, "Popen", return_value=proc):
            with app.keep_awake(True) as state:
                self.assertEqual(state, "active")
        proc.terminate.assert_called_once(); proc.wait.assert_called_once()
        with patch.object(app.platform, "system", return_value="Linux"), patch.dict(app.os.environ, TERMUX_VERSION="1"), \
             patch.object(app.shutil, "which", return_value="termux-tool"), patch.object(app.subprocess, "run") as run:
            run.return_value.returncode = 0
            with app.keep_awake(True) as state:
                self.assertEqual(state, "active")
            self.assertEqual([x.args[0][0] for x in run.call_args_list], ["termux-wake-lock", "termux-wake-unlock"])

    def test_unsupported_sleep_never_claims_active(self):
        with patch.object(app.platform, "system", return_value="Unlisted"), patch.object(app.shutil, "which", return_value=None):
            with app.keep_awake(True) as state:
                self.assertNotEqual(state, "active")
            with app.keep_awake(False) as state:
                self.assertEqual(state, "disabled")

    def test_disk_warning_and_honest_incomplete_summary(self):
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()) as out, \
             patch.object(app, "space", return_value=(90, 9)), patch.object(app, "fetch", side_effect=c.TransferError("offline")) as fetch:
            with self.assertRaisesRegex(c.ManagerError, "Low disk space"):
                app.run_download(Path(d), self.rows[:5], "lichess")
            with patch("builtins.input", return_value="n"), self.assertRaises(app.Back):
                app.run_download(Path(d), self.rows[:5], "lichess", interactive=True)
            self.assertEqual(app.run_download(Path(d), self.rows[:5], "lichess", allow_low_space=True), 1)
            self.assertEqual(fetch.call_count, 3)
            self.assertIn("Failed: 3 | Not attempted: 2", out.getvalue())
            self.assertNotIn("All selected files verified.", out.getvalue())


if __name__ == "__main__":
    unittest.main()
