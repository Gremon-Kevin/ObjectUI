#!/usr/bin/env python3
"""Local HTTP proxy for cargo sparse index + crate downloads.

Cargo's bundled libcurl cannot complete the TLS handshake against USTC (and
all other mirrors). Python's OpenSSL (3.6.3) handles it fine. So we run a
local HTTP server that cargo talks to via `sparse+http://127.0.0.1:PORT/`,
and forward each request to USTC HTTPS via http.client.

Each worker thread keeps a dict of host->HTTPSConnection (keepalive) so TLS
handshakes are amortized across many requests (cargo makes hundreds of
parallel crate downloads). Retries with backoff handle USTC connection
resets under load. 3xx redirects (e.g. wasip2 -> static-crates.proxy.ustclug.org)
are followed automatically, reusing or creating a connection for the
redirect target host.
"""
import http.client
import socket
import ssl
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

MIRROR_HOST = "mirrors.ustc.edu.cn"
LISTEN_HOST = "127.0.0.1"
LISTEN_PORT = 4242  # configurable via argv[1]
MAX_REDIRECTS = 5

# cargo sparse+ base is http://127.0.0.1:PORT/crates.io-index/
# cargo fetches:  /crates.io-index/config.json
#                 /crates.io-index/<a>/<b>/<crate-name>
# after rewrite:  /crates.io/api/v1/crates/<name>/<ver>/download
REWRITTEN_CONFIG = (
    "{\n"
    f'    "dl": "http://{LISTEN_HOST}:{LISTEN_PORT}/crates.io/api/v1/crates",\n'
    f'    "api": "http://{LISTEN_HOST}:{LISTEN_PORT}/"\n'
    "}\n"
)

_tls_ctx = ssl.create_default_context()
_thread_local = threading.local()

# Connection errors that should trigger a retry (after dropping the conn).
RETRYABLE = (
    ConnectionResetError,
    BrokenPipeError,
    ConnectionAbortedError,
    http.client.RemoteDisconnected,
    socket.timeout,
    TimeoutError,
    OSError,
)


def _get_conns_dict():
    """Return this thread's {host: HTTPSConnection} dict."""
    d = getattr(_thread_local, "conns", None)
    if d is None:
        d = {}
        _thread_local.conns = d
    return d


def _get_conn(host):
    conns = _get_conns_dict()
    conn = conns.get(host)
    if conn is None:
        conn = http.client.HTTPSConnection(host, 443, timeout=120, context=_tls_ctx)
        conns[host] = conn
    return conn


def _drop_conn(host):
    conns = _get_conns_dict()
    conn = conns.pop(host, None)
    if conn is not None:
        try:
            conn.close()
        except Exception:
            pass


def _do_request(host, path):
    """Single GET on {host}/{path}, following redirects. Does NOT retry.

    Returns (status, body, ctype, final_host, final_path). Raises on
    connection errors (caller retries).
    """
    while True:
        conn = _get_conn(host)
        conn.request("GET", path, headers={
            "Host": host,
            "User-Agent": "ustc-proxy/0.4",
            "Accept": "*/*",
            "Connection": "keep-alive",
        })
        resp = conn.getresponse()
        if 300 <= resp.status < 400 and resp.headers.get("Location"):
            loc = resp.headers.get("Location", "")
            resp.read()  # drain so conn is reusable
            parts = urlsplit(loc)
            new_host = parts.hostname or host
            new_path = parts.path
            if parts.query:
                new_path += "?" + parts.query
            host = new_host
            path = new_path
            continue
        body = resp.read()
        ctype = resp.headers.get("Content-Type", "application/octet-stream")
        return resp.status, body, ctype, host, path


def fetch_upstream(path, host=MIRROR_HOST, attempts=4):
    """GET {path} on {host}, following redirects, retrying on reset/timeout.

    Returns (status, body, ctype).

    If USTC returns 4xx (e.g. its static mirror 403s), fall back to
    crates.io direct download, which redirects to static.crates.io
    that serves the file with 200.
    """
    last_err = None
    for attempt in range(attempts):
        try:
            status, body, ctype, _h, _p = _do_request(host, path)
            if 400 <= status < 500 and path.startswith("/crates.io/api/v1/crates/"):
                # USTC's static mirror is unreliable (wasip2 -> 403).
                # Fall back to crates.io direct download.
                fb_status, fb_body, fb_ctype = _crates_io_fallback(path)
                if fb_status == 200:
                    return fb_status, fb_body, fb_ctype
            return status, body, ctype
        except RETRYABLE as e:
            last_err = e
            _drop_conn(host)
            if attempt < attempts - 1:
                time.sleep(0.5 * (attempt + 1))
            continue
    raise last_err if last_err else RuntimeError("upstream failed")


def _crates_io_fallback(path):
    """Fetch {path} (a /crates.io/api/v1/crates/.../download URL) from
    crates.io directly. The local "/crates.io" prefix is stripped: cargo
    rewrote the crates.io dl URL to point at our proxy, so the request
    path starts with /crates.io/api/v1/crates/...; the real crates.io
    endpoint is /api/v1/crates/.../download. crates.io redirects to
    static.crates.io which serves the file with 200.
    """
    if path.startswith("/crates.io/"):
        real_path = path[len("/crates.io"):]
    else:
        real_path = path
    try:
        status, body, ctype, _h, _p = _do_request("crates.io", real_path)
        return status, body, ctype
    except RETRYABLE:
        return 502, b"crates.io fallback failed", "text/plain"


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        sys.stderr.write(f"[{self.command}] {self.path} -> {fmt % args}\n")
        sys.stderr.flush()

    def _send(self, code, body, content_type="text/plain"):
        try:
            if isinstance(body, str):
                body = body.encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError,
                OSError):
            pass

    def do_GET(self):
        path = self.path
        try:
            if path in ("/config.json", "/crates.io-index/config.json"):
                self._send(200, REWRITTEN_CONFIG, "application/json")
                return
            try:
                status, data, ctype = fetch_upstream(path)
            except Exception as e:
                sys.stderr.write(f"[ERROR] {self.path}: {e!r}\n")
                sys.stderr.flush()
                self._send(502, f"upstream error: {e}", "text/plain")
                return
            self._send(status, data, ctype)
        except Exception as e:
            sys.stderr.write(f"[BUG] {self.path}: {e!r}\n")
            sys.stderr.flush()
            try:
                self._send(500, f"proxy error: {e}", "text/plain")
            except Exception:
                pass

    def do_HEAD(self):
        self._send(200, b"", "application/json")


def main():
    port = int(sys.argv[1]) if len(sys.argv) > 1 else LISTEN_PORT
    srv = ThreadingHTTPServer((LISTEN_HOST, port), Handler)
    srv.daemon_threads = True
    print(f"USTC proxy listening on http://{LISTEN_HOST}:{port}", file=sys.stderr)
    sys.stderr.flush()
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
