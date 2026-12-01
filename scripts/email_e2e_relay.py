"""Disposable Cloudflare transport for signed AgentMail qualification events.

Only the fixed local webhook route is reachable. No application/admin API is
exposed. Acknowledgement waits for the local handler; a disconnect returns 503.
Credentials stay in memory. This module is imported only by the opt-in live test.
Requires websockets>=15 and a Cloudflare account with Workers/Durable Objects.
"""

import base64
import hashlib
import json
import os
from pathlib import Path
import secrets
import threading
import urllib.error
import urllib.parse
import urllib.request
import uuid


class WebhookRelay:
    def __init__(self, base, inbox):
        parsed = urllib.parse.urlsplit(base)
        if (parsed.scheme != "http" or parsed.hostname not in ("127.0.0.1", "localhost")
                or parsed.username or parsed.password or parsed.query or parsed.fragment):
            raise ValueError("Webhook relay requires a disposable local stack")
        self.inbox = str(uuid.UUID(inbox))
        self.target = base.rstrip("/") + f"/v1/email/inboxes/{self.inbox}/webhook"
        self.account = os.environ["CLOUDFLARE_ACCOUNT_ID"]
        if len(self.account) != 32 or any(c not in "0123456789abcdef" for c in self.account):
            raise ValueError("Invalid Cloudflare account ID")
        self.api_token = os.environ["CLOUDFLARE_API_TOKEN"]
        self.token = secrets.token_urlsafe(32)
        self.name = "everruns-email-qual-" + secrets.token_hex(6)
        self.path = "/webhook/" + self.inbox
        self.created = False
        self.socket = None
        self.thread = None
        self.stop = threading.Event()
        self.ready = threading.Event()
        self.deliveries = {}

    def cloud(self, path, method="GET", value=None, multipart=False):
        headers = {"Authorization": "Bearer " + self.api_token}
        data = None
        if multipart:
            boundary = "email-qualification-" + secrets.token_hex(12)
            parts = []
            for name, content_type, body in value:
                parts.append((f"--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; "
                              f"filename=\"{name}\"\r\nContent-Type: {content_type}\r\n\r\n").encode()
                             + body + b"\r\n")
            data = b"".join(parts) + f"--{boundary}--\r\n".encode()
            headers["Content-Type"] = "multipart/form-data; boundary=" + boundary
        elif value is not None:
            data = json.dumps(value).encode()
            headers["Content-Type"] = "application/json"
        req = urllib.request.Request(
            f"https://api.cloudflare.com/client/v4/accounts/{self.account}/workers/" + path,
            data, headers, method=method)
        try:
            with urllib.request.urlopen(req, timeout=30) as response:
                result = json.load(response)
        except urllib.error.HTTPError as error:
            raise RuntimeError(f"Cloudflare {method}: HTTP {error.code}") from None
        if not result.get("success"):
            raise RuntimeError("Cloudflare operation refused")
        return result.get("result")

    def start(self):
        from websockets.sync.client import connect

        subdomain = self.cloud("subdomain")["subdomain"]
        metadata = {
            "main_module": "relay.mjs", "compatibility_date": "2026-11-01",
            "bindings": [
                {"type": "secret_text", "name": "RELAY_TOKEN", "text": self.token},
                {"type": "plain_text", "name": "WEBHOOK_PATH", "text": self.path},
                {"type": "durable_object_namespace", "name": "RELAY", "class_name": "Relay"},
            ],
            "migrations": {"tag": "v1", "new_sqlite_classes": ["Relay"]},
        }
        # Reserve cleanup ownership before upload: a response timeout can occur
        # after Cloudflare accepted this unique, newly generated script name.
        self.created = True
        self.cloud("scripts/" + self.name, "PUT", [
            ("metadata", "application/json", json.dumps(metadata).encode()),
            ("relay.mjs", "application/javascript+module",
             Path(__file__).with_name("email-e2e-relay.mjs").read_bytes()),
        ], multipart=True)
        self.cloud("scripts/" + self.name + "/subdomain", "POST", {"enabled": True})
        self.origin = f"https://{self.name}.{subdomain}.workers.dev"
        self.url = self.origin + self.path

        def serve():
            # New workers.dev names can take a moment to become reachable.
            for _ in range(15):
                if self.stop.is_set():
                    return
                try:
                    with connect(self.origin.replace("https:", "wss:") + "/connect",
                                 additional_headers={"Authorization": "Bearer " + self.token},
                                 max_size=2 * 1048576, open_timeout=10) as socket:
                        self.socket = socket
                        self.ready.set()
                        while not self.stop.is_set():
                            try:
                                raw = socket.recv(timeout=1)
                            except TimeoutError:
                                continue
                            envelope = json.loads(raw)
                            status = self.forward(envelope)
                            socket.send(json.dumps({"id": envelope["id"], "status": status}))
                        return
                except Exception:
                    self.socket = None
                    if self.ready.is_set():
                        return  # Never silently reconnect after losing an in-flight request.
                    self.stop.wait(2)

        self.thread = threading.Thread(target=serve, daemon=True)
        self.thread.start()
        if not self.ready.wait(60):
            raise RuntimeError("Temporary webhook relay could not connect")
        return self

    def forward(self, envelope):
        body = base64.b64decode(envelope["body"], validate=True)
        if len(body) > 1048576:
            return 413
        headers = {name: envelope["headers"][name]
                   for name in ("svix-id", "svix-timestamp", "svix-signature")}
        request = urllib.request.Request(self.target, body, headers, method="POST")
        try:
            with urllib.request.urlopen(request, timeout=10) as response:
                status = response.status
        except urllib.error.HTTPError as error:
            status = error.code
        except (urllib.error.URLError, TimeoutError):
            status = 503
        # Keep only bounded test evidence, never bodies, addresses or secrets.
        if status == 202:
            event = json.loads(body)
            message_id = event.get("message", {}).get("message_id")
            if message_id and len(self.deliveries) < 32:
                self.deliveries[message_id] = {
                    "event_id": event.get("event_id"), "status": status,
                    "sha256": hashlib.sha256(body).hexdigest(),
                }
        return status

    def close(self):
        self.stop.set()
        if self.socket:
            self.socket.close()
        if self.thread:
            self.thread.join(timeout=3)
        if self.created:
            self.cloud("scripts/" + self.name + "?force=true", "DELETE")
            self.created = False
