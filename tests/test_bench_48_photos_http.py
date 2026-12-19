import http.server
from pathlib import Path
import sys
import threading
import time
import unittest
from urllib.parse import parse_qs, urlsplit

SCRIPTS_DIR = Path(__file__).resolve().parents[1] / "scripts"
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import bench_48_photos_http as bench


class _TestHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, format, *args):  # noqa: A002
        return

    def do_GET(self):  # noqa: N802
        parsed = urlsplit(self.path)
        if parsed.path == "/delayed":
            self.send_response(200)
            self.send_header("Content-Length", "5")
            self.send_header("Content-Type", "application/octet-stream")
            self.end_headers()
            self.wfile.flush()
            time.sleep(0.05)
            self.wfile.write(b"A")
            self.wfile.flush()
            time.sleep(0.05)
            self.wfile.write(b"BCDE")
            self.wfile.flush()
            return

        if parsed.path == "/api/file/view":
            qs = parse_qs(parsed.query)
            msg_id = qs.get("msg_id", [""])[0]
            if not msg_id:
                self.send_response(400)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            etag = f'"{msg_id}-v1"'
            inm = self.headers.get("If-None-Match")
            if inm == etag:
                self.send_response(304)
                self.send_header("ETag", etag)
                self.send_header("Vary", "Cookie")
                self.end_headers()
                return
            payload = b"X" * 1000
            self.send_response(200)
            self.send_header("Content-Type", "image/jpeg")
            self.send_header("Content-Length", str(len(payload)))
            self.send_header("ETag", etag)
            self.send_header("Vary", "Cookie")
            self.send_header("Cache-Control", "private, max-age=60")
            self.end_headers()
            self.wfile.write(payload)
            return

        self.send_response(404)
        self.send_header("Content-Length", "0")
        self.end_headers()


class Bench48PhotosHttpTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _TestHandler)
        cls.port = cls.server.server_address[1]
        cls.base_url = f"http://127.0.0.1:{cls.port}"
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.thread.join(timeout=5.0)

    def test_measure_one_records_ttfb_at_first_body_byte(self):
        res = bench.measure_one(self.base_url, "/delayed", timeout=5.0)
        self.assertEqual(res["status"], 200)
        self.assertEqual(res["bytes"], 5)
        self.assertGreaterEqual(res["ttfb_ms"], 40.0)
        self.assertGreaterEqual(res["total_ms"], res["ttfb_ms"] + 35.0)

    def test_run_batch_48_paths_and_conditional_304(self):
        paths = bench.build_photo_paths("group", "g1", count=48, prefix="p-", thumb=1)
        first = bench.run_batch(self.base_url, paths, cookie="sid=abc", concurrency=20, timeout=5.0)
        self.assertEqual(first["total_bytes"], 48000)
        self.assertEqual(first["statuses"], {"200": 48})
        self.assertEqual(len(first["etags"]), 48)

        second = bench.run_batch(
            self.base_url,
            paths,
            cookie="sid=abc",
            concurrency=20,
            etags=first["etags"],
            timeout=5.0,
        )
        self.assertEqual(second["total_bytes"], 0)
        self.assertEqual(second["statuses"], {"304": 48})

    def test_parse_timing_log_identifies_bottleneck_step(self):
        log_text = "\n".join(
            [
                "noise line",
                "[file_view_timing] thread=group:g1 msg_id=p-01 thumb=1 source=thumb_disk status=200 bytes=12000 auth_ms=0.20 alias_ms=0.30 lookup_ms=1.10 hydrate_ms=98.50 open_ms=0.80 head_ms=0.40 thumb_ms=1.50 send_ms=0.60 total_ms=103.40",
                "[file_view_timing] thread=group:g1 msg_id=p-02 thumb=1 source=thumb_disk status=200 bytes=13000 auth_ms=0.25 alias_ms=0.35 lookup_ms=1.20 hydrate_ms=102.10 open_ms=0.90 head_ms=0.45 thumb_ms=1.80 send_ms=0.70 total_ms=107.75",
                "[file_view_timing] thread=group:g1 msg_id=p-03 thumb=1 source=thumb_cache status=200 bytes=12500 auth_ms=0.22 alias_ms=0.28 lookup_ms=1.00 hydrate_ms=99.40 open_ms=0.75 head_ms=0.38 thumb_ms=2.00 send_ms=0.65 total_ms=104.68",
            ]
        )
        parsed = bench.parse_timing_log(log_text)
        self.assertEqual(parsed["count"], 3)
        self.assertEqual(parsed["bottleneck_step"], "hydrate_ms")
        self.assertAlmostEqual(parsed["steps"]["hydrate_ms"]["avg_ms"], 100.0, places=2)
        self.assertEqual(parsed["sources"], {"thumb_disk": 2, "thumb_cache": 1})

    def test_build_photo_paths_respects_thumb_and_account(self):
        with_thumb = bench.build_photo_paths("group", "g 1", account="two", count=2, prefix="img-", thumb=1)
        self.assertEqual(len(with_thumb), 2)
        self.assertIn("thumb=1", with_thumb[0])
        self.assertIn("account=two", with_thumb[0])
        self.assertIn("thread_id=g+1", with_thumb[0])

        without_thumb = bench.build_photo_paths("group", "g1", account="two", count=2, prefix="img-", thumb=0)
        self.assertEqual(len(without_thumb), 2)
        self.assertNotIn("thumb=1", without_thumb[0])
        self.assertIn("account=two", without_thumb[0])


if __name__ == "__main__":
    unittest.main()
