import contextlib
import io
from pathlib import Path
import tempfile
import unittest
import urllib.error
from unittest.mock import patch

import syzygy_manager as manager


class Response(io.BytesIO):
    def __init__(self, data=b"", status=200, **headers):
        super().__init__(data)
        self.headers = headers
        self.status = status

    def info(self):
        return self.headers

    def getcode(self):
        return self.status


class DownloadTests(unittest.TestCase):
    url = "https://example.invalid/KQvK.rtbw"
    data = b"\x71\xe8\x23\x5dabcdefgh"

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "KQvK.rtbw"
        redirect = contextlib.redirect_stdout(io.StringIO())
        redirect.__enter__()
        self.addCleanup(redirect.__exit__, None, None, None)

    def download(self, *responses):
        with patch.object(manager.urllib.request, "urlopen", side_effect=responses) as mock:
            return manager.download_file(self.url, str(self.path)), mock

    def head(self):
        return Response(**{"Content-Length": str(len(self.data))})

    def test_short_body_is_not_complete(self):
        status, _ = self.download(self.head(), Response(self.data[:5], **{"Content-Length": "12"}))
        self.assertEqual(status, manager.STATUS_FAILED)
        self.assertEqual(self.path.read_bytes(), self.data[:5])

    def test_valid_range_resumes_and_preserves_bytes(self):
        self.path.write_bytes(self.data[:5])
        status, mock = self.download(self.head(), Response(self.data[5:], 206, **{
            "Content-Length": "7", "Content-Range": "bytes 5-11/12",
        }))
        self.assertEqual(status, manager.STATUS_DOWNLOADED)
        self.assertEqual(mock.call_args.args[0].get_header("Range"), "bytes=5-")
        self.assertEqual(self.path.read_bytes(), self.data)

    def test_mismatched_range_keeps_existing_bytes(self):
        self.path.write_bytes(self.data[:5])
        status, _ = self.download(self.head(), Response(self.data[5:], 206, **{
            "Content-Length": "7", "Content-Range": "bytes 4-10/12",
        }))
        self.assertEqual(status, manager.STATUS_FAILED)
        self.assertEqual(self.path.read_bytes(), self.data[:5])

    def test_oversized_file_restarts_without_range(self):
        self.path.write_bytes(self.data + b"extra")
        status, mock = self.download(self.head(), Response(self.data))
        self.assertEqual(status, manager.STATUS_DOWNLOADED)
        self.assertIsNone(mock.call_args.args[0].get_header("Range"))
        self.assertEqual(self.path.read_bytes(), self.data)

    def test_mirror_ignoring_range_replaces_partial(self):
        self.path.write_bytes(self.data[:5])
        status, _ = self.download(self.head(), Response(self.data))
        self.assertEqual(status, manager.STATUS_DOWNLOADED)
        self.assertEqual(self.path.read_bytes(), self.data)

    def test_complete_table_is_skipped(self):
        self.path.write_bytes(self.data)
        status, mock = self.download(self.head())
        self.assertEqual(status, manager.STATUS_SKIPPED)
        self.assertEqual(mock.call_count, 1)

    def test_truncated_table_with_valid_header_fails_check(self):
        self.path.write_bytes(self.data[:4])
        self.assertFalse(manager.table_is_complete(str(self.path), len(self.data)))

    def test_bad_header_fails_even_at_correct_length(self):
        self.path.write_bytes(b"bad!" + self.data[4:])
        self.assertFalse(manager.table_is_complete(str(self.path), len(self.data)))

    def test_index_retries_network_errors(self):
        with patch.object(manager.urllib.request, "urlopen", side_effect=[
            urllib.error.URLError("offline"), TimeoutError(),
            Response(b'<a href="KQvK.rtbw">table</a>'),
        ]) as mock, patch.object(manager.time, "sleep"):
            self.assertEqual(list(manager.get_server_files_generator(
                "https://example.invalid/", ".rtbw")), [(self.url, "KQvK.rtbw")])
        self.assertEqual(mock.call_count, 3)


if __name__ == "__main__":
    unittest.main()
