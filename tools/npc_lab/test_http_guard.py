"""HTTP guard tests for NPC Lab (Host / Origin / Content-Type / body size / bind)."""

import http.client
import json
import sys
import tempfile
import threading
import unittest
from http.server import ThreadingHTTPServer
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).parent))
import server
import server_n6


class NpcLabGuardTests(unittest.TestCase):
    handler_class = server_n6.NpcLabN6Handler

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        web = root / "web"
        web.mkdir()
        (web / "index.html").write_text("<html></html>", encoding="utf-8")
        authoring = root / "authoring"
        authoring.mkdir()
        self.authoring = authoring
        handler = self.handler_class
        handler.repo_root = root
        handler.web_root = web
        handler.authoring_root = authoring
        handler.allow_remote = False
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.port = self.httpd.server_address[1]
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    def tearDown(self):
        self.httpd.shutdown()
        self.thread.join(3)
        self.httpd.server_close()
        self.handler_class.allow_remote = False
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
            status, _ = self.request("GET", "/api/npcs", headers={"Host": host})
            self.assertEqual(403, status, host)
        status, _ = self.request("GET", "/index.html", headers={"Host": "evil.example"})
        self.assertEqual(403, status)

    def test_post_requires_json_content_type(self):
        body = json.dumps({"id": "npc.welcome.guard"}).encode("utf-8")
        for content_type in ("text/plain", "application/x-www-form-urlencoded"):
            status, _ = self.request(
                "POST", "/api/new", body, {"Content-Type": content_type}
            )
            self.assertEqual(415, status, content_type)
        status, _ = self.request("POST", "/api/test-preview", body)
        self.assertEqual(415, status)
        self.assertEqual([], list(self.authoring.rglob("*.json")))

    def test_post_rejects_cross_origin_and_writes_nothing(self):
        body = json.dumps({"id": "npc.welcome.guard"}).encode("utf-8")
        status, _ = self.request(
            "POST",
            "/api/new",
            body,
            {"Content-Type": "application/json", "Origin": "http://evil.example"},
        )
        self.assertEqual(403, status)
        self.assertEqual([], list(self.authoring.rglob("*.json")))

    def test_post_same_origin_json_is_accepted(self):
        body = json.dumps({"id": "npc.welcome.guard"}).encode("utf-8")
        status, _ = self.request(
            "POST",
            "/api/new",
            body,
            {
                "Content-Type": "application/json; charset=utf-8",
                "Origin": f"http://127.0.0.1:{self.port}",
            },
        )
        self.assertEqual(201, status)
        self.assertEqual(1, len(list(self.authoring.rglob("*.json"))))

    def test_negative_empty_and_oversized_bodies_are_rejected(self):
        for length in ("-1", "0", str(4 * 1024 * 1024 + 1)):
            status, _ = self.request(
                "POST",
                "/api/new",
                b"{}",
                {"Content-Type": "application/json", "Content-Length": length},
            )
            self.assertEqual(400, status, length)

    def test_non_loopback_host_flag_is_refused_without_allow_remote(self):
        for module in (server, server_n6):
            with tempfile.TemporaryDirectory() as tmp:
                argv = ["server.py", "--root", tmp, "--host", "0.0.0.0"]
                with mock.patch.object(sys, "argv", argv):
                    with self.assertRaises(SystemExit) as raised:
                        module.main()
                self.assertIn("--allow-remote", str(raised.exception))


class NpcLabBaseHandlerGuardTests(NpcLabGuardTests):
    """The N4 base handler is runnable on its own (server.py) and must be guarded too."""

    handler_class = server.NpcLabHandler


if __name__ == "__main__":
    unittest.main()
