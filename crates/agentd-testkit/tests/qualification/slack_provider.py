#!/usr/bin/env python3
"""Owned fixture transport: CONNECT only slack.com:443, never contacts Slack.

TLS uses a fresh fixture CA trusted only by the owned CP child. The capture
stores JSON payloads (never Authorization/Proxy-Authorization). Threaded HTTP
workers are daemon threads; the Rust owner kills and reaps this process on drop.
"""
import argparse
import http.server
import json
import pathlib
import ssl
import subprocess
import threading
import urllib.parse

p = argparse.ArgumentParser()
p.add_argument("--directory", type=pathlib.Path, required=True)
a = p.parse_args()
lock = threading.Lock()
sequence = 0
# No shared trust-store mutation and no production certificate bypass.
def openssl(*args):
    subprocess.run(["openssl", *args], cwd=a.directory, check=True,
                   timeout=10, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
openssl("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
        "-nodes", "-subj", "/CN=Owned runtime fixture CA", "-days", "1",
        "-keyout", "ca.key", "-out", "ca.pem", "-addext", "basicConstraints=critical,CA:TRUE")
openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
        "-nodes", "-subj", "/CN=slack.com", "-keyout", "server.key", "-out", "server.csr")
(a.directory / "server.ext").write_text("subjectAltName=DNS:slack.com\nbasicConstraints=critical,CA:FALSE\nkeyUsage=digitalSignature\nextendedKeyUsage=serverAuth\n")
openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
        "-CAcreateserial", "-days", "1", "-extfile", "server.ext", "-out", "server.pem")

class Provider(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *_):
        pass
    def do_POST(self):
        global sequence
        length = int(self.headers.get("Content-Length", "0"))
        if not 0 <= length <= 1024 * 1024:
            self.send_error(413)
            return
        body = self.rfile.read(length)
        if "json" in self.headers.get("Content-Type", ""):
            payload = json.loads(body or b"{}")
        else:
            payload = {k: v[-1] for k, v in urllib.parse.parse_qs(body.decode()).items()}
        method = self.path.rsplit("/", 1)[-1]
        with lock:
            sequence += 1
            receipt = f"1900000000.{sequence:06}"
            with (a.directory / "capture.jsonl").open("a") as out:
                out.write(json.dumps({"method": method, "payload": payload, "receipt": receipt}) + "\n")
        replies = {
            "chat.postMessage": {"ok": True, "channel": payload.get("channel"), "ts": receipt},
            "auth.test": {"ok": True, "team_id": "T0RUNTIME", "user_id": "UBOT"},
            "users.info": {"ok": True, "user": {"id": "U0RUNTIME", "real_name": "Runtime sender", "profile": {"display_name": "Runtime sender"}}},
            "conversations.replies": {"ok": True, "messages": [], "has_more": False},
            "reactions.add": {"ok": True}, "reactions.remove": {"ok": True},
        }
        response = json.dumps(replies.get(method, {"ok": False, "error": "fixture_unsupported"})).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(response)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(response)
        self.close_connection = True
    do_GET = do_POST

class Proxy(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass
    def do_CONNECT(self):
        if self.path != "slack.com:443":
            self.send_error(403)
            return
        # Configure and use the context in one scope so the minimum is visible
        # to static analysis as well as enforced by the TLS implementation.
        context = ssl.create_default_context(ssl.Purpose.CLIENT_AUTH)
        context.minimum_version = ssl.TLSVersion.TLSv1_2
        context.load_cert_chain(a.directory / "server.pem", a.directory / "server.key")
        self.send_response(200, "Connection established")
        self.end_headers()
        self.wfile.flush()
        with context.wrap_socket(self.connection, server_side=True) as stream:
            Provider(stream, self.client_address, self.server)
        self.close_connection = True

class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True
    block_on_close = False

with Server(("127.0.0.1", 0), Proxy) as server:
    (a.directory / "ready.json").write_text(json.dumps({"url": f"http://127.0.0.1:{server.server_port}"}))
    server.serve_forever()
