"""Standalone install companion to the existing shared-store outage proof.

Uses the same SeaweedFS outage and already-built testnode. No second outage,
nightly job or Rust target. Its isolated prefix and data directory are synthetic.
"""
import atexit
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import threading
import time
import urllib.error
import urllib.request
import uuid


class StandaloneProbe:
    def __init__(self, root, binary, store, deadline):
        if not store.startswith("s3://"):
            raise RuntimeError("standalone companion requires the actual S3 outage lane")
        self.root = Path(root).resolve()
        self.root.mkdir(parents=True, exist_ok=False)
        self.root.chmod(0o700)
        self.data = self.root / "data"
        self.binary = str(Path(binary).resolve())
        self.store = store.rstrip("/") + "/standalone-install-" + uuid.uuid4().hex
        self.deadline = deadline
        self.process = None
        self.result = {}
        self.done = threading.Event()
        with socket.socket() as reserved:
            reserved.bind(("127.0.0.1", 0))
            self.address = f"127.0.0.1:{reserved.getsockname()[1]}"
        self.base = "http://" + self.address
        atexit.register(self.close)
        self.start("before-outage")
        for version in (2, 3, 4):
            self.request("POST", "/v1/shards/0/protocol/finalize", {"version": version})
        self.request("PUT", "/v1/agents/s3-install", {
            "name": "s3-install", "instructions": "Answer.", "model": {"provider": "llmsim", "model": "echo"}})
        self.session = self.request("POST", "/v1/sessions", {"agent_id": "s3-install"})["id"]
        completed = self.request("POST", f"/v1/sessions/{self.session}/messages?wait=true", {"text": "before-S3-outage"})
        if completed.get("status") != "completed":
            raise RuntimeError("standalone baseline turn did not complete")
        self.baseline_ids = {event["id"] for event in self.events()}
        self.controller = self.request("GET", "/v1/controller")
        if self.controller.get("controller") != "dev":
            raise RuntimeError("standalone baseline controller was not persisted")
        self.keys = [(self.data / name).read_bytes() for name in ("dp.key", "fleet.token")]
        self.message_id = "message_" + uuid.uuid4().hex

    def request(self, method, path, body=None, timeout=20, base=None, bearer=None):
        headers = {"content-type": "application/json"}
        if bearer:
            headers["authorization"] = "Bearer " + bearer
        request = urllib.request.Request((base or self.base) + path,
            data=None if body is None else json.dumps(body).encode(), method=method, headers=headers)
        with urllib.request.urlopen(request, timeout=timeout) as response:
            return {"healthy": response.status == 200} if path == "/health" else json.load(response)

    def until(self, label, predicate, seconds=120):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            try:
                value = predicate()
                if value:
                    return value
            except (OSError, ValueError, KeyError):
                pass
            time.sleep(0.1)
        raise RuntimeError("standalone companion timed out: " + label)

    def start(self, label):
        environment = {key: value for key, value in os.environ.items()
            if key in ("PATH", "LD_LIBRARY_PATH", "SSL_CERT_FILE", "SSL_CERT_DIR", "TMPDIR", "LANG")
            or key.startswith("AWS_")}
        with open(self.root / (label + ".log"), "ab") as log:
            self.process = subprocess.Popen([self.binary, "serve", "--dev", "--env-secrets=false",
                "--listen", self.address, "--data", str(self.data), "--install-store", self.store,
                "--slots", "2", "--memory-budget-mb", "256"], env=environment,
                stdout=log, stderr=log)
        def healthy():
            if self.process.poll() is not None:
                raise RuntimeError("standalone CLI exited; inspect private companion log")
            return self.request("GET", "/health", timeout=2) is not None
        self.until("CLI readiness", healthy, seconds=45)

    def events(self):
        return self.request("GET", f"/v1/sessions/{self.session}/events")["data"]

    def outage_started(self):
        def admitted():
            refused = 0
            try:
                while time.time() < self.deadline:
                    try:
                        response = self.request("POST", f"/v1/sessions/{self.session}/messages",
                            {"id": self.message_id, "text": "during-shared-S3-outage"}, timeout=15)
                        self.result.update(accepted=True, admission_id=response.get("id"), refused_retried=refused)
                        return
                    except urllib.error.HTTPError as error:
                        if error.code not in (429, 503):
                            raise
                        refused += 1
                    except (TimeoutError, OSError):
                        refused += 1
                    time.sleep(0.5)
                raise RuntimeError("standalone input was never acknowledged after the store recovered")
            except Exception as error:
                self.result.update(error=type(error).__name__, accepted=False)
            finally:
                self.done.set()
        threading.Thread(target=admitted, daemon=True).start()

    def close(self):
        if self.process is not None:
            if self.process.poll() is None:
                self.process.kill()
            self.process.wait(timeout=10)
            self.process = None

    def finish(self):
        if not self.done.wait(timeout=120) or not self.result.get("accepted"):
            raise RuntimeError("standalone S3 admission did not recover")
        self.until("second turn after S3 recovery", lambda:
            sum(event["type"] == "turn.completed" for event in self.events()) == 2)
        before = self.events()
        expected_ids = {event["id"] for event in before}
        internal = "http://" + (self.data / "internal.addr").read_text().strip()
        token = (self.data / "fleet.token").read_text().strip()
        checkpoint = self.request("GET", "/shard/inspect", base=internal, bearer=token)["applied"]
        self.until("standalone acknowledged prefix shipped", lambda:
            self.request("GET", "/shard/inspect", base=internal, bearer=token)["shipped"] >= checkpoint)
        self.close()  # SIGKILL: no graceful node or executor shutdown.
        lost = self.data / "node"
        lost.rename(self.data / "node.lost")
        restored = subprocess.run([self.binary, "restore", "--topology", str(self.data / "topology.json"),
            "--shard", "0", "--store", self.store, "--node=1=" + str(lost)],
            capture_output=True, timeout=120)
        (self.root / "restore.log").write_bytes(restored.stdout + restored.stderr)
        if restored.returncode:
            raise RuntimeError("standalone store-only restore failed; inspect private restore.log")
        self.start("after-store-only-restore")
        if [(self.data / name).read_bytes() for name in ("dp.key", "fleet.token")] != self.keys:
            raise RuntimeError("standalone persisted keys changed on reopen")
        if self.request("GET", "/v1/controller") != self.controller:
            raise RuntimeError("standalone controller was lost by store-only restore")
        # Replaying the admitted message must not add another input or turn.
        self.request("POST", f"/v1/sessions/{self.session}/messages",
            {"id": self.message_id, "text": "during-shared-S3-outage"})
        after = self.events()
        actual_ids = {event["id"] for event in after}
        if not expected_ids <= actual_ids or not self.baseline_ids <= actual_ids:
            raise RuntimeError("standalone restore lost acknowledged event IDs")
        inputs = [event for event in after if event["type"] == "input.message"
                  and event["data"]["message"]["id"] == self.message_id]
        if len(inputs) != 1 or sum(event["type"] == "turn.completed" for event in after) != 2:
            raise RuntimeError("standalone restore/retry duplicated an input or lost its completed turn")
        if any(event["type"] in ("turn.failed", "turn.sealed") for event in after):
            raise RuntimeError("standalone S3 recovery failed or sealed a turn")
        self.result.update(ok=True, store_scheme="s3", same_shared_outage=True, store_only_restore=True,
            original_event_ids_retained=len(expected_ids), completed_turns=2,
            controller_preserved=True, persisted_keys_preserved=True, shipped_checkpoint=checkpoint)
        (self.root / "report.json").write_text(json.dumps(self.result, indent=2))
        self.close()
        return self.result
