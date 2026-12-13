"""HTTP guard tests for Mob Lab (Host / Origin / Content-Type / body size / bind)."""

import http.client
import sys
import tempfile
import threading
import unittest
from http.server import ThreadingHTTPServer
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import lab_http_guard
import server


class GuardFunctionTests(unittest.TestCase):
    def test_loopback_hosts(self):
        for host in ("127.0.0.1", "localhost", "LOCALHOST", "::1", "127.0.0.2"):
            self.assertTrue(lab_http_guard.is_loopback_host(host), host)
        for host in ("0.0.0.0", "192.168.1.5", "example.com", "", "::"):
            self.assertFalse(lab_http_guard.is_loopback_host(host), host)

    def test_bind_host_requires_explicit_opt_in(self):
        lab_http_guard.check_bind_host("127.0.0.1", False)
        with self.assertRaises(ValueError):
            lab_http_guard.check_bind_host("0.0.0.0", False)
        lab_http_guard.check_bind_host("0.0.0.0", True)

    def test_reject_reason_host(self):
        ok = {"Host": "127.0.0.1:8766"}
        self.assertIsNone(lab_http_guard.reject_reason("GET", ok, 8766))
        self.assertIsNone(
            lab_http_guard.reject_reason("GET", {"Host": "LocalHost:8766"}, 8766)
        )
        for host in ("evil.example:8766", "127.0.0.1", "127.0.0.1:9999", ""):
            reason = lab_http_guard.reject_reason("GET", {"Host": host}, 8766)
            self.assertEqual(403, reason[0], host)
        self.assertEqual(403, lab_http_guard.reject_reason("GET", {}, 8766)[0])

    def test_reject_reason_post_content_type_and_origin(self):
        base = {"Host": "127.0.0.1:8766", "Content-Type": "application/json"}
        self.assertIsNone(lab_http_guard.reject_reason("POST", base, 8766))
        self.assertIsNone(
            lab_http_guard.reject_reason(
                "POST",
                {**base, "Content-Type": "application/json; charset=utf-8"},
                8766,
            )
        )
        for content_type in ("text/plain", "application/x-www-form-urlencoded", ""):
            reason = lab_http_guard.reject_reason(
                "POST", {**base, "Content-Type": content_type}, 8766
            )
            self.assertEqual(415, reason[0], content_type)
        self.assertIsNone(
            lab_http_guard.reject_reason(
                "POST", {**base, "Origin": "http://localhost:8766"}, 8766
            )
        )
        for origin in ("http://evil.example", "null", "https://127.0.0.1:8766"):
            reason = lab_http_guard.reject_reason("POST", {**base, "Origin": origin}, 8766)
            self.assertEqual(403, reason[0], origin)

    def test_allow_remote_relaxes_host_and_origin_only(self):
        headers = {
            "Host": "lab.internal:8766",
            "Content-Type": "application/json",
            "Origin": "http://lab.internal:8766",
        }
        self.assertIsNone(lab_http_guard.reject_reason("POST", headers, 8766, True))
        headers["Content-Type"] = "text/plain"
        self.assertEqual(415, lab_http_guard.reject_reason("POST", headers, 8766, True)[0])

    def test_content_length_bounds(self):
        self.assertEqual(5, lab_http_guard.parse_content_length({"Content-Length": "5"}))
        for value in ("-1", "0", "abc", "", str(lab_http_guard.MAX_JSON_BODY_BYTES + 1)):
            with self.assertRaises(ValueError, msg=value):
                lab_http_guard.parse_content_length({"Content-Length": value})
        with self.assertRaises(ValueError):
            lab_http_guard.parse_content_length({})


class MobLabGuardTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        web = root / "web"
        web.mkdir()
        (web / "index.html").write_text("<html></html>", encoding="utf-8")
        definitions = root / "content" / "definitions" / "monsters"
        definitions.mkdir(parents=True)
        self.saved = (
            server.MobLabHandler.repo_root
            if hasattr(server.MobLabHandler, "repo_root")
            else None,
            server.MobLabHandler.definitions_root
            if hasattr(server.MobLabHandler, "definitions_root")
            else None,
            server.MobLabHandler.allow_remote,
        )
        server.MobLabHandler.repo_root = root
        server.MobLabHandler.definitions_root = definitions
        server.MobLabHandler.allow_remote = False
        self.httpd = ThreadingHTTPServer(
            ("127.0.0.1", 0),
            lambda *a, **k: server.MobLabHandler(*a, directory=str(web), **k),
        )
        self.port = self.httpd.server_address[1]
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    def tearDown(self):
        self.httpd.shutdown()
        self.thread.join(3)
        self.httpd.server_close()
        self.tmp.cleanup()
        repo_root, definitions_root, allow_remote = self.saved
        if repo_root is not None:
            server.MobLabHandler.repo_root = repo_root
        if definitions_root is not None:
            server.MobLabHandler.definitions_root = definitions_root
        server.MobLabHandler.allow_remote = allow_remote

    def request(self, method, path, body=None, headers=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            conn.request(method, path, body=body, headers=headers or {})
            response = conn.getresponse()
            return response.status, response.read()
        finally:
            conn.close()

    def test_health_with_loopback_host_is_served(self):
        status, _ = self.request("GET", "/api/health")
        self.assertEqual(200, status)
        status, _ = self.request(
            "GET", "/api/health", headers={"Host": f"localhost:{self.port}"}
        )
        self.assertEqual(200, status)

    def test_rebinding_host_is_rejected(self):
        for host in (f"evil.example:{self.port}", "127.0.0.1", "127.0.0.1:1"):
            status, _ = self.request("GET", "/api/health", headers={"Host": host})
            self.assertEqual(403, status, host)
        status, _ = self.request(
            "GET", "/index.html", headers={"Host": "evil.example"}
        )
        self.assertEqual(403, status)

    def test_post_requires_json_content_type(self):
        body = b'{"content_id": 1}'
        for content_type in ("text/plain", "application/x-www-form-urlencoded"):
            status, _ = self.request(
                "POST",
                "/api/open-item-lab",
                body,
                {"Content-Type": content_type, "Content-Length": str(len(body))},
            )
            self.assertEqual(415, status, content_type)

    def test_post_rejects_cross_origin(self):
        body = b"{}"
        status, _ = self.request(
            "POST",
            "/api/validate",
            body,
            {"Content-Type": "application/json", "Origin": "http://evil.example"},
        )
        self.assertEqual(403, status)

    def test_post_same_origin_passes_the_guard(self):
        body = b"{}"
        status, _ = self.request(
            "POST",
            "/api/open-item-lab",
            body,
            {
                "Content-Type": "application/json",
                "Origin": f"http://127.0.0.1:{self.port}",
            },
        )
        # Past the guard: the handler itself rejects the empty content_id.
        self.assertEqual(400, status)

    def test_negative_and_oversized_content_length_are_rejected(self):
        for length in ("-5", str(lab_http_guard.MAX_JSON_BODY_BYTES + 1)):
            status, _ = self.request(
                "POST",
                "/api/new",
                b"{}",
                {"Content-Type": "application/json", "Content-Length": length},
            )
            self.assertIn(status, (400, 422), length)

    def test_non_loopback_host_flag_is_refused_without_allow_remote(self):
        with tempfile.TemporaryDirectory() as tmp:
            argv = ["server.py", "--root", tmp, "--host", "0.0.0.0"]
            with mock.patch.object(sys, "argv", argv):
                with self.assertRaises(SystemExit) as raised:
                    server.main()
            self.assertIn("--allow-remote", str(raised.exception))

    def test_item_lab_launch_command_is_platform_safe(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            lab = root / "tools" / "item_lab"
            lab.mkdir(parents=True)
            (lab / "server.py").write_text("", encoding="utf-8")
            (lab / "run.ps1").write_text("", encoding="utf-8")

            argv, kwargs = server.item_lab_launch_command(root, windows=False)
            self.assertEqual(sys.executable, argv[0])
            self.assertEqual(str(lab / "server.py"), argv[1])
            self.assertNotIn("creationflags", kwargs)
            self.assertEqual({"start_new_session": True}, kwargs)

            argv, kwargs = server.item_lab_launch_command(root, windows=True)
            self.assertEqual("powershell.exe", argv[0])
            self.assertEqual({"creationflags": 0x10}, kwargs)


if __name__ == "__main__":
    unittest.main()
