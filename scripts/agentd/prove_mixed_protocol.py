#!/usr/bin/env python3
"""Roll a live three-node shard from protocol 1 to 2 across binary versions.

The old binary must be a real pre-ratchet agentd-testnode build, not a
feature flag in the new binary. The proof leaves its logs in --out.
"""

import argparse
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import fleet  # noqa: E402


def call(node, method, path, body=None, timeout=10):
    data = json.dumps(body).encode() if body is not None else None
    request = urllib.request.Request(
        f"http://{fleet.addr(0, node)}{path}",
        data=data,
        method=method,
        headers={"content-type": "application/json"},
    )
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return json.load(response)


def until(label, predicate, timeout=45):
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        try:
            value = predicate()
            if value:
                return value
        except (OSError, ValueError, KeyError) as error:
            last = error
        time.sleep(0.2)
    raise RuntimeError(f"timed out waiting for {label}: {last}")


def applied(node):
    return fleet.stats(0, node)["applied"]


def caught_up(node, others):
    return until(
        f"node {node} catch-up",
        lambda: applied(node) >= max(applied(n) for n in others),
        timeout=60,
    )


def restart(node, binary, others):
    fleet.kill(0, node, signal.SIGKILL)
    os.environ["AGENTD_NODE_BIN"] = binary
    time.sleep(0.5)
    fleet.start(0, node)
    caught_up(node, others)


def wait_turn(node, session, count):
    def completed():
        view = call(node, "GET", f"/v1/sessions/{session}")
        return view if view["turns_completed"] >= count else None

    return until(
        f"session {session} turn {count}",
        completed,
        timeout=90,
    )


def events(node, session):
    return call(node, "GET", f"/v1/sessions/{session}/events")["data"]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--old-bin", required=True)
    parser.add_argument("--new-bin", required=True)
    parser.add_argument("--drive-bin", required=True)
    parser.add_argument("--out", default=None)
    parser.add_argument("--base-port", type=int, default=17200)
    args = parser.parse_args()
    for binary in (args.old_bin, args.new_bin, args.drive_bin):
        if not os.path.isfile(binary):
            parser.error(f"binary not found: {binary}")
    out = args.out or tempfile.mkdtemp(prefix="agentd-mixed-protocol-")
    os.makedirs(out, exist_ok=True)
    fleet.STATE = out
    fleet.TOPO = os.path.join(out, "topology.json")
    fleet.EXTRA = os.path.join(out, "extra.json")
    os.environ["AGENTD_MODEL_DELAY_MS"] = "3000"
    os.environ["AGENTD_NODE_BIN"] = args.old_bin

    try:
        fleet.up(1, 3, args.base_port)
        old_leader = until("old leader", lambda: fleet.leader(0))
        followers = [node for node in (1, 2, 3) if node != old_leader]
        agent = json.loads(subprocess.check_output([args.drive_bin, "agent", "slow"]))
        session = call(old_leader, "POST", "/v1/sessions", {"agent": agent})["id"]
        call(old_leader, "POST", f"/v1/sessions/{session}/messages", {"text": "before upgrade"})
        wait_turn(old_leader, session, 1)

        restart(followers[0], args.new_bin, [old_leader, followers[1]])
        call(old_leader, "POST", f"/v1/sessions/{session}/messages", {"text": "mixed follower"})
        wait_turn(old_leader, session, 2)
        restart(followers[1], args.new_bin, [old_leader, followers[0]])

        reasons_before = sum(e["type"] == "reason.started" for e in events(old_leader, session))
        call(old_leader, "POST", f"/v1/sessions/{session}/messages", {"text": "leader failover"})
        until(
            "active model call",
            lambda: sum(e["type"] == "reason.started" for e in events(old_leader, session)) > reasons_before,
        )
        fleet.kill(0, old_leader, signal.SIGKILL)
        new_leader = until(
            "new binary leader",
            lambda: leader if (leader := fleet.leader(0)) in followers else None,
        )
        wait_turn(new_leader, session, 3)

        os.environ["AGENTD_NODE_BIN"] = args.old_bin
        time.sleep(0.5)
        fleet.start(0, old_leader)
        caught_up(old_leader, followers)
        call(new_leader, "POST", f"/v1/sessions/{session}/messages", {"text": "old follower"})
        wait_turn(new_leader, session, 4)
        try:
            call(new_leader, "POST", "/v1/shards/0/protocol/finalize", {"version": 2})
            raise AssertionError("ratchet succeeded with an old follower")
        except urllib.error.HTTPError as error:
            if error.code != 409:
                raise

        restart(old_leader, args.new_bin, followers)
        call(new_leader, "POST", "/v1/shards/0/protocol/finalize", {"version": 2})
        for node in (1, 2, 3):
            until(
                f"node {node} applied protocol 2",
                lambda node=node: call(node, "GET", "/shard/inspect")["active_protocol_version"] == 2,
            )
        call(new_leader, "POST", f"/v1/sessions/{session}/messages", {"text": "after ratchet"})
        wait_turn(new_leader, session, 5)
        recorded = events(new_leader, session)
        failed = [e for e in recorded if e["type"] in ("turn.failed", "turn.sealed")]
        assert not failed, failed
        result = {
            "old_leader": old_leader,
            "new_leader": new_leader,
            "session": session,
            "turns_completed": 5,
            "failed_turns": 0,
            "active_protocol_version": 2,
            "logs": out,
        }
        print(json.dumps(result, indent=2))
    finally:
        fleet.down()


if __name__ == "__main__":
    main()
