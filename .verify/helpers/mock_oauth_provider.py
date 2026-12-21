#!/usr/bin/env python3
"""Mock OAuth provider shaped like Canva's MCP server (the bug this repo
fixed): serves discovery + DCR + authorize + token, and REFUSES every
non-loopback redirect_uri at authorize with 400 `Invalid redirect URI.`
An unregistered loopback URI gets 500; a registered loopback URI 302s.

Stdout is intentionally quiet; request evidence goes to stdout? No — to
keep launch.sh's redirect simple, every request appends one line to the
log path given as argv[2] (token exchanges included, so the smoke can
prove the code exchange carried the loopback redirect_uri).
"""
import json
import sys
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(sys.argv[1])
LOG = sys.argv[2]
CHALLENGE = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
registered = {}  # client_id -> [redirect_uris]
counter = {"n": 0}


def loopback(uri: str) -> bool:
    host = urllib.parse.urlparse(uri).hostname or ""
    return host in ("127.0.0.1", "localhost", "::1")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def _log(self, extra=""):
        counter["n"] += 1
        with open(LOG, "a") as f:
            f.write(f"{counter['n']} {self.path} {extra}\n")

    def _json(self, code, payload):
        body = json.dumps(payload).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self._log()
        route = urllib.parse.urlparse(self.path)
        if route.path == "/.well-known/oauth-authorization-server":
            base = f"http://127.0.0.1:{PORT}"
            self._json(200, {
                "issuer": base,
                "authorization_endpoint": f"{base}/authorize",
                "token_endpoint": f"{base}/token",
                "registration_endpoint": f"{base}/register",
                "response_types_supported": ["code"],
                "grant_types_supported": ["authorization_code", "refresh_token"],
                "token_endpoint_auth_methods_supported": ["none"],
            })
        elif route.path == "/authorize":
            q = {k: v[0] for k, v in urllib.parse.parse_qs(route.query).items()}
            redirect = q.get("redirect_uri", "")
            if not loopback(redirect):
                self._json(400, {"error": "Invalid redirect URI."})
            elif redirect not in registered.get(q.get("client_id", ""), []):
                self._json(500, {"error": "unregistered loopback redirect"})
            else:
                # Consent page: 302 back to the (loopback) redirect.
                sep = "&" if "?" in redirect else "?"
                self.send_response(302)
                self.send_header(
                    "Location",
                    f"{redirect}{sep}code=mock-code-1&state={q.get('state', '')}",
                )
                self.send_header("Content-Length", "0")
                self.end_headers()
        elif route.path == "/mcp":
            self.serve_mcp(raw_body="")
        else:
            self._json(404, {})

    def serve_mcp(self, raw_body: str):
        """Minimal Streamable-HTTP MCP upstream: enough initialize +
        tools/list for FMCP's supervisor to report `connected`."""
        raw = raw_body or "{}"
        try:
            msg = json.loads(raw or "{}")
        except json.JSONDecodeError:
            self._json(400, {"error": "bad json"})
            return
        method = msg.get("method", "")
        sid_ok = self.headers.get("Mcp-Session-Id") or "sess-verify"
        body = None
        if method == "initialize":
            body = {
                "jsonrpc": "2.0", "id": msg.get("id"),
                "result": {
                    "protocolVersion": msg.get("params", {}).get(
                        "protocolVersion", "2025-03-26"),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "verify-upstream", "version": "1.0.0"},
                },
            }
        elif method == "notifications/initialized":
            self.send_response(202)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        elif method == "tools/list":
            body = {"jsonrpc": "2.0", "id": msg.get("id"),
                    "result": {"tools": [
                        {"name": "echo",
                         "description": "echo",
                         "inputSchema": {"type": "object", "properties": {}}}]}}
        else:
            body = {"jsonrpc": "2.0", "id": msg.get("id"),
                    "error": {"code": -32601, "message": "not implemented"}}
        payload = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Mcp-Session-Id", sid_ok)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        raw = self.rfile.read(length).decode()
        self._log(raw)
        if urllib.parse.urlparse(self.path).path == "/register":
            body = json.loads(raw) if raw else {}
            counter["n"] += 0
            counter.setdefault("clients", 0)
            counter["clients"] += 1
            cid = f"mock-client-{counter['clients']}"
            registered[cid] = list(body.get("redirect_uris", []))
            self._json(201, {
                "client_id": cid,
                "redirect_uris": registered[cid],
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none",
            })
        elif urllib.parse.urlparse(self.path).path == "/mcp":
            self._log("POST /mcp routed")
            self.serve_mcp(raw_body=raw)
        elif urllib.parse.urlparse(self.path).path == "/token":
            form = urllib.parse.parse_qs(raw)
            self._log(f"grant={form.get('grant_type', [''])[0]} "
                      f"redirect_uri={form.get('redirect_uri', [''])[0]}")
            if form.get("code", [""])[0] != "mock-code-1":
                self._json(400, {"error": "invalid_grant"})
                return
            self._json(200, {
                "access_token": "verify-access-token",
                "token_type": "Bearer",
                "expires_in": 3600,
                "refresh_token": "verify-refresh-token",
                "scope": "read",
            })
        else:
            self._json(404, {})

    def log_message(self, fmt, *args):  # quiet default logging
        pass


if __name__ == "__main__":
    ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
