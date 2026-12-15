#!/usr/bin/env python3
"""Roll a live three-node shard across explicit old/new protocol versions.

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


def live_leader():
    # A follower can briefly report a dead leader. Require the live member to
    # identify itself before attributing a compatibility proof to its binary.
    for node in (1, 2, 3):
        try:
            if fleet.stats(0, node).get("leader") == node:
                return node
        except (OSError, ValueError):
            pass
    return None


def request_old_election(old):
    # Both pinned prior binaries expose this real Raft election trigger. Its
    # successful response is empty, so it must not use the JSON-only call().
    request = urllib.request.Request(
        f"http://{fleet.addr(0, old)}/shard/pressure", method="POST",
    )
    with urllib.request.urlopen(request, timeout=10) as response:
        if response.status != 200:
            raise RuntimeError(f"old voter refused election: HTTP {response.status}")


def old_leads_again(old, current, new_binary):
    # OpenRaft 0.9 has no transfer-leader API. Keep the old binary as a voter
    # and force real elections by killing the current leader, then asking the
    # caught-up old voter to campaign through its existing take-over endpoint.
    # Random election timers can otherwise select the two current voters for
    # every attempt. A current win never counts; every killed member rejoins.
    attempts = []
    for _ in range(12):
        leader = until("live current leader", live_leader)
        if leader == old:
            return attempts
        assert leader in current
        caught_up(old, current)
        fleet.kill(0, leader, signal.SIGKILL)
        request_old_election(old)
        elected = until("leader after current binary death", live_leader)
        attempts.append({"killed_current": leader, "requested_old_election": old, "elected": elected})
        print(json.dumps({"reverse_election": attempts[-1]}), flush=True)
        os.environ["AGENTD_NODE_BIN"] = new_binary
        fleet.start(0, leader)
        caught_up(leader, [n for n in (1, 2, 3) if n != leader])
        if elected == old:
            until("old binary still leads after current rejoin", lambda: live_leader() == old)
            return attempts
    raise AssertionError("old binary never regained leadership in 12 real elections")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--old-bin", required=True)
    parser.add_argument("--new-bin", required=True)
    parser.add_argument("--drive-bin", required=True)
    parser.add_argument("--from-version", type=int, default=1)
    parser.add_argument("--to-version", type=int, default=2)
    parser.add_argument("--out", default=None)
    parser.add_argument("--base-port", type=int, default=17200)
    args = parser.parse_args()
    if not 1 <= args.from_version < args.to_version:
        parser.error("require 1 <= --from-version < --to-version")
    args.old_bin, args.new_bin, args.drive_bin = map(os.path.abspath,
        (args.old_bin, args.new_bin, args.drive_bin))
    for binary in (args.old_bin, args.new_bin, args.drive_bin):
        if not os.path.isfile(binary):
            parser.error(f"binary not found: {binary}")
    out = args.out or tempfile.mkdtemp(prefix="agentd-mixed-protocol-")
    os.makedirs(out, exist_ok=True)
    fleet.STATE = out
    fleet.TOPO = os.path.join(out, "topology.json")
    fleet.EXTRA = os.path.join(out, "extra.json")
    if args.to_version != args.from_version + 1:
        parser.error("the proof covers one consecutive write-format ratchet")
    os.environ["AGENTD_PROTOCOL_FINALIZE_AFTER"] = "off"
    os.environ["AGENTD_MODEL_DELAY_MS"] = "3000"
    os.environ["AGENTD_NODE_BIN"] = args.old_bin

    try:
        fleet.up(1, 3, args.base_port)
        old_leader = until("old leader", live_leader)
        for version in range(2, args.from_version + 1):
            call(old_leader, "POST", "/v1/shards/0/protocol/finalize", {"version": version})
        for node in (1, 2, 3):
            until("old baseline active version", lambda node=node:
                  call(node, "GET", "/shard/inspect")["active_protocol_version"] == args.from_version)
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
            lambda: leader if (leader := live_leader()) in followers else None,
        )
        wait_turn(new_leader, session, 3)

        os.environ["AGENTD_NODE_BIN"] = args.old_bin
        time.sleep(0.5)
        fleet.start(0, old_leader)
        caught_up(old_leader, followers)
        call(new_leader, "POST", f"/v1/sessions/{session}/messages", {"text": "old follower"})
        wait_turn(new_leader, session, 4)
        try:
            call(new_leader, "POST", "/v1/shards/0/protocol/finalize", {"version": args.to_version})
            raise AssertionError("ratchet succeeded with an old follower")
        except urllib.error.HTTPError as error:
            if error.code != 409:
                raise

        reasons_before = sum(e["type"] == "reason.started" for e in events(new_leader, session))
        call(new_leader, "POST", f"/v1/sessions/{session}/messages", {"text": "new to old leadership"})
        until("active call before new-to-old election", lambda:
              sum(e["type"] == "reason.started" for e in events(new_leader, session)) > reasons_before)
        assert live_leader() in followers, "the reverse transition must start at a current-binary leader"
        reverse_elections = old_leads_again(old_leader, followers, args.new_bin)
        assert live_leader() == old_leader
        wait_turn(old_leader, session, 5)
        # This sixth turn starts and completes with the old binary leading and
        # both current binaries voting; a follower-only compatibility run fails.
        call(old_leader, "POST", f"/v1/sessions/{session}/messages", {"text": "old leader with current voters"})
        wait_turn(old_leader, session, 6)
        assert live_leader() == old_leader

        for node in (1, 2, 3):
            assert call(node, "GET", "/shard/inspect")["active_protocol_version"] == args.from_version
        restart(old_leader, args.new_bin, followers)
        new_leader = until("all-current leader", live_leader)
        for version in range(args.from_version + 1, args.to_version + 1):
            call(new_leader, "POST", "/v1/shards/0/protocol/finalize", {"version": version})
        for node in (1, 2, 3):
            until(
                f"node {node} applied protocol {args.to_version}",
                lambda node=node: call(node, "GET", "/shard/inspect")["active_protocol_version"] == args.to_version,
            )
        call(new_leader, "POST", f"/v1/sessions/{session}/messages", {"text": "after ratchet"})
        wait_turn(new_leader, session, 7)
        steered_turns = None
        steering_generations = None
        if args.to_version >= 4:
            before_steering = events(new_leader, session)
            boundary = before_steering[-1]["sequence"]
            prior_reasons = sum(event["type"] == "reason.started" for event in before_steering)
            call(new_leader, "POST", f"/v1/sessions/{session}/messages", {"text": "steer while provider is running"})
            until("post-ratchet provider call is running", lambda: sum(event["type"] == "reason.started" for event in events(new_leader, session)) > prior_reasons)
            call(new_leader, "POST", f"/v1/sessions/{session}/messages", {"text": "new input admitted in the middle of the provider call"})

            def settled_steering():
                view = call(new_leader, "GET", f"/v1/sessions/{session}")
                return view if view["turns_completed"] >= 8 and not view.get("active") and view["inbox"] == 0 else None

            steered = until("steered input completes and releases the epoch", settled_steering, timeout=120)
            steered_turns = steered["turns_completed"]
            current = [event for event in events(new_leader, session) if event["sequence"] > boundary]
            started = [event for event in current if event["type"] == "reason.started"]
            completed = [event for event in current if event["type"] == "reason.completed" and event["data"]["success"]]
            generations = [event for event in current if event["type"] == "llm.generation"]
            assert started and len(started) == len(completed) == len(generations), current
            assert len({event["id"] for event in generations}) == len(generations), generations
            steering_generations = len(generations)
        recorded = events(new_leader, session)
        sequences = [event["sequence"] for event in recorded]
        assert sequences == list(range(1, len(recorded) + 1)), sequences
        assert len({event["id"] for event in recorded}) == len(recorded)
        if args.to_version >= 4:
            def converged_receipts():
                receipts = []
                for node in (1, 2, 3):
                    after = call(node, "POST", "/shard/exec/view", {
                        "session": session, "since": None, "min_index": 0,
                        "changed_after": 0, "wait_ms": 0,
                    })
                    if after["active_protocol"] != args.to_version:
                        return None
                    receipt = after["session"]["authority"].get("batch_reply")
                    if not receipt or not receipt["positions"]:
                        return None
                    receipts.append(receipt)
                return receipts if receipts[1:] == receipts[:-1] else None
            until("all upgraded replicas have the same committed batch receipt", converged_receipts)
        failed = [e for e in recorded if e["type"] in ("turn.failed", "turn.sealed")]
        assert not failed, failed
        result = {
            "old_leader": old_leader,
            "new_leader": new_leader,
            "session": session,
            "turns_completed": steered_turns or 7,
            "steering_generations": steering_generations,
            "from_version": args.from_version,
            "to_version": args.to_version,
            "reverse_elections": reverse_elections,
            "old_led_with_current_voters": True,
            "failed_turns": 0,
            "active_protocol_version": args.to_version,
            "logs": out,
        }
        with open(os.path.join(out, "report.json"), "w") as report:
            json.dump(result, report, indent=2)
        print(json.dumps(result, indent=2))
    finally:
        fleet.down()


if __name__ == "__main__":
    main()
