"""Smoke-test that each NPC Lab entry point starts as a fresh process.

Unit tests import ``server`` first, which puts ``tools/`` on ``sys.path`` and
can hide import-order bugs in the real entry points (run.ps1 and the Hub
launch ``server_n6.py`` directly).
"""

from __future__ import annotations

import subprocess
import sys
import unittest
from pathlib import Path

LAB_DIR = Path(__file__).resolve().parent


class EntrypointTests(unittest.TestCase):
    def test_entrypoints_start(self) -> None:
        for name in ("server.py", "server_n6.py"):
            with self.subTest(entrypoint=name):
                result = subprocess.run(
                    [sys.executable, str(LAB_DIR / name), "--help"],
                    capture_output=True,
                    text=True,
                    timeout=60,
                    check=False,
                )
                self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
