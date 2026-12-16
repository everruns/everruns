#!/usr/bin/env python3
# /// script
# dependencies = ["aiohttp>=3.8,<4"]
# ///
"""Local Linux probe. Build release testnode and drive first, then run with uv.

Hold one SSE connection per session through follower loss. Compare every
post-loss turn with durable history. This is a connection test, not a soak.
Uses loopback ports 7001-2, 7101-3 and 7151-3 in an idle test namespace.
"""
import argparse
import asyncio
import datetime
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import uuid

import aiohttp


async def frame(response):
    fields = {}
    data = []
    while True:
        raw = await response.content.readline()
        if not raw:
            raise ValueError("SSE closed before completion")
        line = raw.decode().rstrip("\r\n")
        if not line:
            if data:
                return fields.get("event"), fields.get("id"), json.loads("\n".join(data))
            fields.clear()
            continue
        name, _, value = line.partition(":")
        if name == "data":
            data.append(value.removeprefix(" "))
        elif name in ("id", "event"):
            fields[name] = value.strip()


async def probe(fleet, http, count):
    nodes = [1, 2, 3]
    leader = fleet.leader(0)
    victim = next(n for n in nodes if n != leader)
    survivors = [n for n in nodes if n != victim]
    urls = {n: f"http://{fleet.addr(0, n)}" for n in nodes}
    drive = os.environ.get("AGENTD_DRIVE_BIN", fleet.ROOT + "/target/release/agentd-drive")
    agent = json.loads(subprocess.check_output([drive, "agent", "sim"]))
    pool = asyncio.Semaphore(48)
    turns = asyncio.Semaphore(192)
    lag = []
    history_delays = []

    async def sample(members):
        result = {}
        for n in members:
            async with http.get(urls[n] + "/shard/inspect") as response:
                report = await response.json()
            pid = Path(fleet.pidfile(0, n)).read_text().strip()
            result[n] = {k: report[k] for k in ("active_streams", "stream_limit", "rss_mb")}
            result[n]["fds"] = len(os.listdir(f"/proc/{pid}/fd"))
            stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
            result[n]["cpu_s"] = round((int(stat[11]) + int(stat[12])) / os.sysconf("SC_CLK_TCK"), 2)
            if not 0 <= report["active_streams"] <= report["stream_limit"]:
                raise ValueError("invalid admission sample")
        return result

    async def stable(members, expected):
        start = time.monotonic()
        matches = 0
        while True:
            row = await sample(members)
            total = sum(s["active_streams"] for s in row.values())
            matches = matches + 1 if total == expected else 0
            if matches >= 2:
                print(json.dumps(row), file=sys.stderr, flush=True)
                return row
            if time.monotonic() - start > 40:
                raise ValueError(f"wanted {expected} live streams, observed {row}")
            await asyncio.sleep(0.5)

    async def create(i):
        # Both gateways stay up. The shard chooses the upstream owner.
        url = urls[survivors[i % 2]] + "/v1/sessions"
        async with pool, http.post(url, json={"agent": agent}) as response:
            return url + "/" + (await response.json())["id"]

    async def connect(url):
        async with pool:
            response = await http.get(url + "/sse?after_sequence=0")
            if (await frame(response))[0] != "connected":
                raise ValueError("missing SSE handshake")
            return response

    async def turn(i, url, response):
        payload = {"id": "message_" + uuid.uuid4().hex, "text": "[[llmsim:chat-short]] turn 1"}
        async with turns:
            async with http.post(url + "/messages", json=payload) as sent:
                await sent.read()
            # Delay selected readers, then verify resume from their penultimate event.
            if i % 100 == 0:
                await asyncio.sleep(0.5)
            seen = []
            while True:
                kind, event_id, event = await frame(response)
                if kind in ("turn.failed", "turn.cancelled", "disconnecting"):
                    raise ValueError(kind)
                if event.get("sequence") is None:
                    continue
                if not event_id or event_id != event["id"] or event["sequence"] != len(seen) + 1:
                    raise ValueError("bad SSE identity, gap or duplicate")
                seen.append(event_id)
                ts = datetime.datetime.fromisoformat(event["ts"].replace("Z", "+00:00"))
                lag.append((time.time() - ts.timestamp()) * 1000)
                if kind == "turn.completed":
                    break
            # The read can hit a different replica. Allow only a strict
            # prefix to catch up, never a different event at the same offset.
            read_at = time.monotonic()
            delayed = False
            while True:
                async with http.get(url + "/events") as history:
                    events = (await history.json())["data"]
                ids = [e["id"] for e in events[:len(seen)]]
                if ids != seen[:len(ids)]:
                    raise ValueError(f"history diverged for session {i} at sequence "
                                     f"{next(j+1 for j, v in enumerate(ids) if v != seen[j])}")
                elapsed_ms = (time.monotonic() - read_at) * 1000
                if len(ids) == len(seen):
                    if delayed:
                        history_delays.append(math.ceil(elapsed_ms))
                    break
                if elapsed_ms > 1000:
                    raise ValueError(f"history stalled for session {i} at {len(ids)}/{len(seen)}")
                delayed = True
                await asyncio.sleep(0.05)
            if i % 100 == 0:
                async with http.get(url + "/sse", params={"since_id": seen[-2]}) as replay:
                    if (await frame(replay))[0] != "connected":
                        raise ValueError("missing replay handshake")
                    kind, event_id, event = await frame(replay)
                    if kind != "turn.completed" or event_id != seen[-1] or event["id"] != event_id:
                        raise ValueError("resume skipped or repeated a durable event")

    sessions = await asyncio.gather(*(create(i) for i in range(count)))
    if len(set(sessions)) != count:
        raise ValueError("duplicate session")
    result = {"sessions": count, "baseline": await stable(nodes, 0)}
    streams = await asyncio.gather(*(connect(url) for url in sessions))
    result["before"] = await stable(nodes, count)
    if not result["before"][victim]["active_streams"]:
        raise ValueError("fault missed streams")
    start = time.monotonic()
    fleet.kill(0, victim)
    result["killed"] = victim
    result["after"] = await stable(survivors, count)
    result["recovery_s"] = round(time.monotonic() - start, 2)
    started = time.monotonic()
    await asyncio.gather(*(turn(i, url, streams[i]) for i, url in enumerate(sessions)))
    result["delivery_s"] = round(time.monotonic() - started, 2)
    result["resume_checks"] = len(range(0, count, 100))
    result["delivered"] = await stable(survivors, count)
    for stream in streams:
        stream.close()
    result["closed"] = await stable(survivors, 0)
    result["short_history_reads"] = len(history_delays)
    result["max_history_catchup_ms"] = max(history_delays, default=0)
    result["events"] = len(lag)
    result["p99_ms"] = math.ceil(sorted(lag)[math.ceil(len(lag) * 0.99) - 1])
    result["ok"] = min(lag) >= 0 and result["p99_ms"] <= 1000
    return result


async def run(fleet, count):
    async with aiohttp.ClientSession(
        connector=aiohttp.TCPConnector(limit=0),
        timeout=aiohttp.ClientTimeout(total=None, sock_connect=10),
        raise_for_status=True,
    ) as http:
        return await asyncio.wait_for(probe(fleet, http, count), timeout=600)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sessions", type=int, default=5000)
    parser.add_argument("--profile", choices=("standard", "dense"), default="dense")
    args = parser.parse_args()
    if not 1 <= args.sessions <= 8192:
        parser.error("sessions must be between 1 and the two-survivor maximum of 8192")
    with tempfile.TemporaryDirectory(prefix="agentd-stream-") as state:
        os.environ.update(AGENTD_STATE_DIR=state, AGENTD_STORE="file://" + state + "/store",
                          AGENTD_STREAM_PROFILE=args.profile)
        import fleet

        try:
            fleet.up(1, 3, 7100, 2)
            report = asyncio.run(run(fleet, args.sessions))
        finally:
            fleet.down()
        print(json.dumps(report))
        raise SystemExit(0 if report["ok"] else 1)
