#!/usr/bin/env python3
"""Shipping builds carry no development login, certificate or skip-verify.

Phase 2 (ADR-0079, ADR-0080). Each development-only path prints a fixed
warning string, so its presence in a binary shows the path was compiled in.
The development code itself is also looked for by symbol name (the debug
binaries keep their symbol tables): the self-signed certificate generators
and the client's skip-verification type, so a path that prints nothing is
still caught. This builds the server and client with default features (every
marker must be present, proving the search works) and then with
--no-default-features (every marker must be absent). On Windows (MSVC) the
symbol names live in the PDB, not the .exe, so there the default build is
checked for the string markers only; the shipping build is still checked for
every marker, which on Windows proves the strings are gone but not the
symbol-only code. The server also refuses
to compile a non-test build without `dev-login` that admits development
logins (a const assert in apps/server/src/network/abuse.rs). Run from the
repository root; used by scripts/check.sh and scripts/check.ps1.
"""

import os
import subprocess
import sys
from pathlib import Path

# Symbol names are in the binary only where the symbol table is: not in a
# Windows MSVC .exe (its names are in the PDB).
SYMBOLS_IN_BINARY = os.name != "nt"

# (marker, is_symbol). A string marker is a warning the code prints.
MARKERS = {
    "purgatory-server": [
        (b"development logins are enabled", False),
        (b"in-memory self-signed development certificate", False),
        # Symbols: rcgen's generator and the server's wrapper around it.
        (b"generate_simple_self_signed", True),
        (b"generate_dev_only_self_signed", True),
    ],
    "purgatory-client": [
        (b"server certificate verification is skipped", False),
        (b"PURGATORY multiplayer test mode slot", False),
        # Symbol: the rustls verifier that accepts any certificate.
        (b"DevOnlySkipServerVerification", True),
    ],
}


def binary(package: str) -> Path:
    target = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
    suffix = ".exe" if os.name == "nt" else ""
    return target / "debug" / f"{package}{suffix}"


def build(package: str, shipping: bool) -> bytes:
    args = ["cargo", "build", "--locked", "-q", "-p", package]
    if shipping:
        args.append("--no-default-features")
    subprocess.run(args, check=True)
    return binary(package).read_bytes()


def main() -> int:
    failures = []
    for package, markers in MARKERS.items():
        development = build(package, shipping=False)
        for marker, is_symbol in markers:
            if is_symbol and not SYMBOLS_IN_BINARY:
                continue
            if marker not in development:
                failures.append(f"{package} (default features) lacks {marker.decode()!r}")
        shipping = build(package, shipping=True)
        for marker, _ in markers:
            if marker in shipping:
                failures.append(f"{package} --no-default-features contains {marker.decode()!r}")
        print(f"{package}: development markers present, shipping build clean")
    for failure in failures:
        print(f"FAIL: {failure}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
