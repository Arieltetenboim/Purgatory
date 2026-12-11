"""Request guards shared by the local authoring-lab HTTP servers.

Mob Lab, Item Lab and NPC Lab are localhost servers that write repository
content (JSON definitions and generated Rust source). A web page the developer
happens to visit must not be able to drive them, so every request is checked:

- Host header must be this server's loopback authority (DNS rebinding).
- State-changing requests must be ``application/json`` (a cross-site HTML form
  cannot send that without a CORS preflight, which these servers never grant).
- If an Origin header is present on a state-changing request it must be this
  server's own origin.
- JSON bodies have a bounded, validated Content-Length.
- The server refuses to bind a non-loopback address unless the operator passes
  ``--allow-remote`` explicitly.
"""

from __future__ import annotations

import ipaddress
import json
from typing import Any, Mapping

STATE_CHANGING_METHODS = frozenset({"POST", "PUT", "PATCH", "DELETE"})
MAX_JSON_BODY_BYTES = 4 * 1024 * 1024


def is_loopback_host(host: str) -> bool:
    if host.lower() == "localhost":
        return True
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


def check_bind_host(host: str, allow_remote: bool) -> None:
    """Raise ValueError if ``host`` is not loopback and remote was not allowed."""
    if allow_remote or is_loopback_host(host):
        return
    raise ValueError(
        f"Refusing to bind non-loopback host {host!r}: these labs write repository "
        "content without authentication. Pass --allow-remote to override."
    )


def allowed_authorities(port: int) -> frozenset[str]:
    return frozenset({f"127.0.0.1:{port}", f"localhost:{port}"})


def allowed_origins(port: int) -> frozenset[str]:
    return frozenset(f"http://{authority}" for authority in allowed_authorities(port))


def reject_reason(
    method: str,
    headers: Mapping[str, Any],
    port: int,
    allow_remote: bool = False,
) -> tuple[int, str] | None:
    """Return ``(http_status, message)`` when the request must be refused.

    ``allow_remote`` disables the Host/Origin checks (the operator opted out of
    loopback-only); the JSON content-type requirement still applies.
    """
    if not allow_remote:
        host = (headers.get("Host") or "").strip().lower()
        if host not in allowed_authorities(port):
            return 403, "Forbidden: unexpected Host header."

    if method.upper() in STATE_CHANGING_METHODS:
        content_type = (headers.get("Content-Type") or "").split(";", 1)[0].strip().lower()
        if content_type != "application/json":
            return 415, "State-changing requests must use Content-Type: application/json."
        origin = headers.get("Origin")
        if origin is not None and not allow_remote:
            if origin.strip().lower() not in allowed_origins(port):
                return 403, "Forbidden: cross-origin request."
    return None


def parse_content_length(
    headers: Mapping[str, Any], max_bytes: int = MAX_JSON_BODY_BYTES
) -> int:
    """Validated Content-Length for a JSON body; raises ValueError if unusable."""
    try:
        length = int(headers.get("Content-Length", "0"))
    except (TypeError, ValueError) as exc:
        raise ValueError("Invalid Content-Length.") from exc
    if length <= 0 or length > max_bytes:
        raise ValueError("Request body is empty or too large.")
    return length


def guard_request(handler: Any) -> bool:
    """Refuse an unsafe request on a ``BaseHTTPRequestHandler``.

    Returns True when the request was rejected (a JSON error has been sent and
    the caller must return). The port comes from the listening socket, and the
    handler's ``allow_remote`` class attribute (default False) relaxes the
    Host/Origin checks.
    """
    port = handler.server.server_address[1]
    reason = reject_reason(
        handler.command,
        handler.headers,
        port,
        bool(getattr(handler, "allow_remote", False)),
    )
    if reason is None:
        return False
    status, message = reason
    body = json.dumps({"error": message}).encode("utf-8")
    handler.send_response(status)
    handler.send_header("Content-Type", "application/json")
    handler.send_header("Content-Length", str(len(body)))
    handler.send_header("Connection", "close")
    handler.end_headers()
    handler.wfile.write(body)
    handler.close_connection = True
    return True
