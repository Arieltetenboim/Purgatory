"""HTTP guard tests for Item Lab (Host / Origin / Content-Type / body size / labels / bind)."""

import http.client
import sys
import tempfile
import threading
import unittest
from http.server import ThreadingHTTPServer
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import server


class ItemLabGuardTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        (server.items_dir(self.root)).mkdir(parents=True)
        self.original_root = server.repo_root
        server.repo_root = lambda: self.root
        server.Handler.allow_remote = False
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), server.Handler)
        self.port = self.httpd.server_address[1]
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    def tearDown(self):
        self.httpd.shutdown()
        self.thread.join(3)
        self.httpd.server_close()
        server.repo_root = self.original_root
        server.Handler.allow_remote = False
        self.tmp.cleanup()

    def request(self, method, path, body=None, headers=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            conn.request(method, path, body=body, headers=headers or {})
            response = conn.getresponse()
            return response.status, response.read()
        finally:
            conn.close()

    def test_health_with_loopback_host_is_served(self):
        self.assertEqual(200, self.request("GET", "/api/health")[0])
        status, _ = self.request(
            "GET", "/api/health", headers={"Host": f"localhost:{self.port}"}
        )
        self.assertEqual(200, status)

    def test_rebinding_host_is_rejected(self):
        for host in (f"evil.example:{self.port}", "127.0.0.1", "127.0.0.1:1"):
            status, _ = self.request("GET", "/api/items", headers={"Host": host})
            self.assertEqual(403, status, host)

    def test_post_requires_json_content_type(self):
        body = b'{"label": "item.x"}'
        for content_type in ("text/plain", "application/x-www-form-urlencoded"):
            status, _ = self.request(
                "POST", "/api/items", body, {"Content-Type": content_type}
            )
            self.assertEqual(415, status, content_type)
        status, _ = self.request("POST", "/api/items", body)
        self.assertEqual(415, status)

    def test_post_rejects_cross_origin(self):
        status, _ = self.request(
            "POST",
            "/api/items",
            b"{}",
            {"Content-Type": "application/json", "Origin": "http://evil.example"},
        )
        self.assertEqual(403, status)

    def test_post_same_origin_passes_the_guard(self):
        status, _ = self.request(
            "POST",
            "/api/items",
            b"{}",
            {
                "Content-Type": "application/json",
                "Origin": f"http://localhost:{self.port}",
            },
        )
        # Past the guard: create_item itself rejects the empty payload.
        self.assertNotIn(status, (403, 415))

    def test_negative_empty_and_oversized_bodies_are_rejected(self):
        for length in ("-1", "0", str(4 * 1024 * 1024 + 1)):
            status, _ = self.request(
                "POST",
                "/api/items",
                b"{}",
                {"Content-Type": "application/json", "Content-Length": length},
            )
            self.assertEqual(400, status, length)

    def test_get_labels_must_match_the_item_label_pattern(self):
        for label in ("../../Cargo", "item.a/../b", "ITEM.X", "", "item.x%2f.."):
            status, _ = self.request("GET", f"/api/item?label={label}")
            self.assertEqual(400, status, label)
        for label in ("../../Cargo", "item.a/../b", "ITEM.X"):
            status, _ = self.request("GET", f"/api/where-used?id=1&label={label}")
            self.assertEqual(400, status, label)
        status, _ = self.request("GET", "/api/where-used?id=abc&label=item.x")
        self.assertEqual(400, status)

    def test_get_valid_label_reaches_the_handler(self):
        status, _ = self.request("GET", "/api/item?label=item.does_not_exist")
        self.assertEqual(404, status)
        status, _ = self.request("GET", "/api/where-used?id=30000&label=item.sample")
        self.assertEqual(200, status)

    def test_non_loopback_host_flag_is_refused_without_allow_remote(self):
        argv = ["server.py", "--host", "0.0.0.0"]
        with mock.patch.object(sys, "argv", argv):
            with self.assertRaises(SystemExit) as raised:
                server.main()
        self.assertIn("--allow-remote", str(raised.exception))


if __name__ == "__main__":
    unittest.main()
