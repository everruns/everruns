#!/usr/bin/env python3
"""Qualify protocol5 with real old4/new5 executors and live leader changes.

The ordinary mixed-version proof separately runs both voter directions. This
proof checks capability receipts, actual legacy/new turns, raw old Claim fences,
busy capacity, leader-term freshness and expiry against the real binaries.
"""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

import fleet
from prove_mixed_protocol import call, caught_up, events, live_leader, until, wait_turn


def ready():
    node = until("live leader", live_leader)
    return call(node, "GET", "/shard/runtime-capabilities")["injected_runtime"]


def executor_signal(number, sig):
    with open(fleet.executor_pidfile(number)) as source:
        os.kill(int(source.read()), sig)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--old-bin", required=True)
    parser.add_argument("--new-bin", required=True)
    parser.add_argument("--drive-bin", required=True)
    parser.add_argument("--base-port", type=int, default=18200)
    parser.add_argument("--out", default=None)
    args = parser.parse_args()
    out = Path(args.out or tempfile.mkdtemp(prefix="agentd-runtime5-"))
    out.mkdir(parents=True, exist_ok=True)
    for name in ("old_bin", "new_bin", "drive_bin"):
        value = str(Path(getattr(args, name)).resolve())
        if not Path(value).is_file():
            parser.error(f"binary does not exist: {value}")
        setattr(args, name, value)
    # Configure the helper before the first fleet state/topology access.
    fleet.STATE = str(out)
    fleet.TOPO = str(out / "topology.json")
    fleet.EXTRA = str(out / "extra.json")
    os.environ["AGENTD_NODE_BIN"] = args.new_bin
    os.environ["AGENTD_EXECUTOR_CAP"] = "64"
    os.environ["AGENTD_EXECUTOR_ARGS"] = "--slots 1"
    os.environ["AGENTD_MODEL_DELAY_MS"] = "6000"
    try:
        fleet.up(1, 3, args.base_port)
        leader = until("leader", live_leader)
        for version in range(2, 5):
            call(leader, "POST", "/v1/shards/0/protocol/finalize", {"version": version})
        os.environ["AGENTD_NODE_BIN"] = args.old_bin
        fleet.start_executor(1)
        agent = json.loads(subprocess.check_output([args.drive_bin, "agent", "slow"]))
        legacy = call(leader, "POST", "/v1/sessions", {"agent": agent})["id"]
        call(leader, "POST", f"/v1/sessions/{legacy}/messages", {"text": "old executor remains usable before ratchet"})
        wait_turn(leader, legacy, 1)
        assert ready() is False, "old-only pool must not publish runtime5"
        os.environ["AGENTD_NODE_BIN"] = args.new_bin
        fleet.start_executor(2)
        assert ready() is False, "active4 is insufficient even with a new executor"
        call(leader, "POST", "/v1/shards/0/protocol/finalize", {"version": 5})
        until("fresh supporting executor capacity", ready)
        # Conservative schema fencing also covers unrecognized/malformed runtime
        # declarations. This inert native capability keeps the turn independent
        # of an external MCP service while exercising the actual dispatch/Claim
        # boundary. Signed service behavior has its own client/router suites.
        agent["capabilities"] = [{"ref": "current_time", "config": {
            "runtime_services": {"session_spend": True}}}]
        session = call(leader, "POST", "/v1/sessions", {"agent": agent})["id"]
        command = {"op": "claim", "session": session, "holder": "old-direct", "node": 4294967297,
                   "ttl_ms": 10000, "now_ms": int(time.time()*1000)}
        refused = call(leader, "POST", "/shard/exec/propose", {"session": session, "since": None, "command": command})
        assert refused["response"].get("result") == "rejected", refused
        call(leader, "POST", f"/v1/sessions/{session}/messages", {"text": "requires a new executor"})
        wait_turn(leader, session, 1)
        boundary = sum(event["type"] == "reason.started" for event in events(leader, session))
        call(leader, "POST", f"/v1/sessions/{session}/messages", {"text": "keep new executor busy through election"})
        until("new executor busy", lambda: sum(event["type"] == "reason.started" for event in events(leader, session)) > boundary)
        assert ready() is True, "busy supported capacity must remain usable"
        executor_signal(2, signal.SIGSTOP)
        fleet.kill(0, leader, signal.SIGKILL)
        replacement = until("replacement leader", lambda: value if (value := live_leader()) not in (None, leader) else None)
        assert ready() is False, "a new leader cannot reuse another term's receipt"
        os.environ["AGENTD_NODE_BIN"] = args.new_bin
        fleet.start(0, leader)
        caught_up(leader, [replacement])
        executor_signal(2, signal.SIGCONT)
        until("new executor re-announces to replacement leader", ready)
        wait_turn(replacement, session, 2)
        fleet.kill_executor(2)
        # Real elapsed monotonic expiry; no virtual clock or new-binary flag
        # stands in for the old executor or a dead supporting process.
        until("dead supporting executor receipt expires", lambda: not ready(), timeout=75)
        failure = [event for event in events(replacement, session) if event["type"] == "turn.failed"]
        assert not failure, failure
        result = {"from_version": 4, "to_version": 5, "old_legacy_turns": 1,
                  "required_new_turns": 2, "old_direct_claim_refused": True,
                  "busy_capacity_ready": True, "new_leader_requires_new_receipt": True,
                  "dead_capacity_expires": True, "failed_turns": 0}
        (out / "runtime-report.json").write_text(json.dumps(result, indent=2))
        print(json.dumps(result, indent=2))
    finally:
        # Ensure a stopped child can process shutdown signals after an assertion.
        try:
            executor_signal(2, signal.SIGCONT)
        except (OSError, ValueError):
            pass
        fleet.down()


if __name__ == "__main__":
    main()
