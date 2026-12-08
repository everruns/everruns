#!/usr/bin/env python3
"""Bounded real two-shard move/spend proof under SIGKILL and Raft WAL errors.

Consumes existing agentd-testnode/agentd-drive binaries. A feature-gated marker
faults a selected replica's actual WAL append, not the driver's HTTP response.
The proof requires matching on-disk fired evidence and surviving quorum progress.
"""
import argparse
import errno
import json
import os
from pathlib import Path
import random
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import fleet

TENANT = "process-fault-org"
NODES = (1, 2, 3)


def call(shard, node, method, path, body=None):
    request = urllib.request.Request("http://" + fleet.addr(shard, node) + path,
        data=None if body is None else json.dumps(body).encode(), method=method,
        headers={"content-type": "application/json"})
    with urllib.request.urlopen(request, timeout=15) as response:
        return json.load(response)


def until(label, predicate, seconds=45):
    deadline, last = time.monotonic() + seconds, None
    while time.monotonic() < deadline:
        try:
            result = predicate()
            if result:
                return result
        except (OSError, ValueError, KeyError, AssertionError) as error:
            last = error
        time.sleep(0.1)
    raise AssertionError(f"timed out: {label}: {last}")


def leader(shard):
    def actual():
        for node in NODES:
            try:
                if fleet.stats(shard, node).get("leader") == node:
                    return node
            except (OSError, ValueError):
                pass
    return until(f"live leader for shard {shard}", actual)


def propose(shard, command):
    return until("committed " + command["op"], lambda:
        call(shard, leader(shard), "POST", "/shard/propose", command))["response"]


def ok(response):
    assert response["result"] in ("ok", "duplicate"), response


def value(response):
    assert response["result"] == "value", response
    return response["value"]


def image(shard, node, session):
    view = call(shard, node, "GET", f"/shard/sessions/{session}/image?stub=true")
    assert view["found"] == "here", view
    return view["value"]


def wal_dir(root, shard, node):
    return root / "data" / f"c{shard}n{node}" / "wal"


def claim(shard, session, holder, ttl=60000):
    command = {"op": "claim", "session": session, "holder": holder, "node": 1,
               "ttl_ms": ttl, "now_ms": int(time.time()*1000), "claim_id": "event_" + uuid.uuid4().hex}
    first = value(propose(shard, command))
    assert value(propose(shard, command))["fence"] == first["fence"], "lost claim reply minted another fence"
    return first["fence"]


def write(session, fence, key, payload):
    return {"op": "write", "session": session, "fence": fence, "now_ms": int(time.time()*1000),
            "change": {"write": "commit", "key": key, "value": payload, "absent": True}}


def fault(root, shard, node, number, command):
    directory = wal_dir(root, shard, node)
    fired = directory / "write-fault-fired.json"
    assert not fired.exists(), "the selected node already has an old receipt"
    with open(fleet.pidfile(shard, node)) as pidfile:
        pid = int(pidfile.read())
    tag = uuid.uuid4().hex
    marker = {"tag": tag, "remaining_records": 0, "prefix_bytes": 9, "errno": number}
    temporary = directory / "inject-write-fault.tmp"
    temporary.write_text(json.dumps(marker))
    temporary.replace(directory / "inject-write-fault.json")
    # The request really reaches Raft; a failed follower still leaves a quorum,
    # and a failed leader may return503. Neither outcome is substituted by a fake.
    try:
        call(shard, leader(shard), "POST", "/shard/propose", command)
    except (OSError, ValueError):
        pass
    receipt = until("actual WAL error receipt", lambda: json.loads(fired.read_text()) if fired.exists() else None)
    assert receipt["tag"] == tag and receipt["pid"] == pid, receipt
    assert receipt["errno"] == number and receipt["prefix_bytes"] == 9, receipt
    assert receipt["site"] == "Wal::write_entries", receipt
    # Kill the fenced replica without any graceful Raft or node shutdown and
    # reopen exactly its WAL. The surviving quorum must commit the same key.
    assert fleet.kill(shard, node, signal.SIGKILL) == pid
    try:
        os.waitpid(pid, 0)
    except ChildProcessError:
        pass
    value(propose(shard, command))
    fleet.start(shard, node)
    until("faulted replica rejoined", lambda: fleet.stats(shard, node)["applied"] >= fleet.stats(shard, leader(shard))["applied"])
    return receipt


def accounting(shard, node, session, used, reserved):
    allowance = call(shard, node, "GET", "/shard/allowances")["tenants"][TENANT]
    assert allowance["requests"] == 1, allowance
    assert len(allowance["grants"]) == 1, allowance
    grant = allowance["grants"][f"process-grant-{shard}"]
    assert grant["granted_micros"] == 1000 and grant["used_micros"] == used, allowance
    held = sum(item["micros"] for item in allowance["reserved"].values())
    assert held == reserved and used + held <= 1000, allowance
    assert (session in allowance["reserved"]) == (reserved != 0), allowance
    return True


def run(args):
    root = Path(args.out).resolve()
    root.mkdir(parents=True, exist_ok=False)
    root.chmod(0o700)
    fleet.STATE, fleet.TOPO, fleet.EXTRA = str(root), str(root / "topology.json"), str(root / "extra.json")
    os.environ.update(AGENTD_NODE_BIN=str(Path(args.node_bin).resolve()),
        AGENTD_EXECUTOR_CAP="1", AGENTD_WAL_FAULTS="1")
    os.environ.pop("AGENTD_STORE", None)
    rng = random.Random(args.seed)
    receipts = []
    try:
        fleet.up(2, 3, args.base_port)
        versions = [call(shard, node, "GET", "/shard/inspect")
                    for shard in (0, 1) for node in NODES]
        protocol = getattr(args, "protocol_version", None)
        if protocol is None:
            protocol = min(view["max_protocol_version"] for view in versions)
        assert all(view["min_protocol_version"] <= protocol <= view["max_protocol_version"]
                   and view["active_protocol_version"] <= protocol for view in versions), versions
        for shard in (0, 1):
            active = call(shard, leader(shard), "GET", "/shard/inspect")["active_protocol_version"]
            for version in range(active + 1, protocol + 1):
                call(shard, leader(shard), "POST", f"/v1/shards/{shard}/protocol/finalize",
                     {"version": version})
            until("all owned replicas finalized the proof protocol", lambda shard=shard:
                all(call(shard, node, "GET", "/shard/inspect")["active_protocol_version"] == protocol
                    for node in NODES))
        # A negative control starts with no armed/fired marker on any replica.
        assert not list(root.glob("data/*/wal/*fault*.json"))
        agent = json.loads(subprocess.check_output([str(Path(args.drive_bin).resolve()), "agent", "slow"]))
        session = call(0, leader(0), "POST", "/v1/sessions", {"agent": agent, "shard": 0, "tenant": TENANT})["id"]
        for shard in (0, 1):
            command = {"op": "allowance", "tenant": TENANT, "request": 0, "closed": [], "refused": None,
                "grant": [f"process-grant-{shard}", {"granted_micros": 1000, "per_call_micros": 100,
                    "spend_until_ms": int(time.time()*1000)+3600000, "used_micros": 0, "overrun_micros": 0}]}
            ok(propose(shard, command))
            ok(propose(shard, command))  # discard a committed reply, replay stable request0
        call(0, leader(0), "POST", f"/v1/sessions/{session}/messages", {"text": "fault custody", "id": "message_" + uuid.uuid4().hex})
        old_fence = claim(0, session, "source-process-holder")
        baseline = write(session, old_fence, "fault/baseline", args.seed)
        value(propose(0, baseline))
        assert not list(root.glob("data/*/wal/write-fault-fired.json")), "unarmed control injected a fault"
        follower = rng.choice([n for n in NODES if n != leader(0)])
        receipts.append(fault(root, 0, follower, errno.EIO, write(session, old_fence, "fault/eio", args.seed)))
        reserve = {"op": "reserve", "session": session, "now_ms": int(time.time()*1000)}
        assert value(propose(0, reserve))["status"] == "active"
        assert value(propose(0, reserve))["status"] == "active"
        dead_leader = leader(0)
        killed_pid = fleet.kill(0, dead_leader, signal.SIGKILL)
        assert killed_pid, "no process was killed"
        try:
            os.waitpid(killed_pid, 0)
        except ChildProcessError:
            pass
        assert value(propose(0, reserve))["status"] == "active"
        fleet.start(0, dead_leader)
        released = {"op": "release", "session": session, "holder": "source-process-holder",
                    "fence": old_fence, "consumed": 0, "hand_off": True, "receipts": [],
                    "now_ms": int(time.time()*1000), "release_id": "event_" + uuid.uuid4().hex}
        assert value(propose(0, released)) == value(propose(0, released)), "lost Release reply changed the outcome"
        moved = call(0, leader(0), "POST", f"/v1/sessions/{session}/move", {"shard": 1})
        assert moved["moved"] is True, moved
        new_fence = claim(1, session, "target-process-holder")
        assert new_fence > old_fence
        assert value(propose(1, reserve))["status"] == "active"
        assert value(propose(1, reserve))["status"] == "active"
        stale = propose(1, write(session, old_fence, "fault/stale", args.seed))
        assert stale["result"] == "fenced", stale
        receipts.append(fault(root, 1, leader(1), errno.ENOSPC, write(session, new_fence, "fault/enospc", args.seed)))
        for shard in (0, 1):
            for node in NODES:
                until("exact grant accounting on every replica", lambda shard=shard, node=node:
                    accounting(shard, node, session, 100 if shard == 0 else 0, 0 if shard == 0 else 100))
        for node in NODES:
            def retained(node=node):
                state = image(1, node, session)
                records = state["authority"]["records"]
                return all(records.get("fault/"+key) == args.seed for key in ("baseline", "eio", "enospc")) and "fault/stale" not in records
            until("all acknowledged keys retained after SIGKILL and disk failures", retained)
        result = {"ok": True, "seed": args.seed, "session": session, "executed_cases": 1,
            "protocol_version": protocol,
            "wal_receipts": receipts, "source_sigkill_pid": killed_pid, "old_fence": old_fence,
            "new_fence": new_fence, "used_micros": 100, "reserved_micros": 100,
            "unarmed_control": True, "replicas_checked": 6}
        (root / "report.json").write_text(json.dumps(result, indent=2))
        print(json.dumps(result, indent=2))
    finally:
        # This fixture owns only freshly spawned nodes in its unique directory.
        # Always reap them, including interruption during a failed assertion.
        for shard in (0, 1):
            for node in NODES:
                pid = fleet.kill(shard, node, signal.SIGKILL)
                if pid:
                    try:
                        os.waitpid(pid, 0)
                    except ChildProcessError:
                        pass


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--node-bin", required=True)
    parser.add_argument("--drive-bin", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--base-port", type=int, default=18300)
    parser.add_argument("--seed", type=int, default=104729)
    parser.add_argument("--protocol-version", type=int,
        help="finalize this protocol before faults (default: common supported maximum); 1 runs the legacy control")
    def interrupted(signum, _frame):
        raise RuntimeError(f"process proof interrupted by signal {signum}")
    for signum in (signal.SIGTERM, signal.SIGINT):
        signal.signal(signum, interrupted)
    run(parser.parse_args())
