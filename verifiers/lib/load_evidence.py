"""The artifact contract shared by both SaaS dataplane-load importers."""

import json
import re
from collections import Counter
from pathlib import Path


def positive(n):
    return type(n) is int and n > 0


def driver_totals(path):
    """Read only the final JSON report, never the progress lines or error bodies."""
    logs = list(Path(path).glob("drive-*.log"))
    if not logs:
        return None
    reports = {}
    for log in logs:
        match = re.fullmatch(r"drive-(\d+)-.+[.]log", log.name)
        if not match:
            continue
        with log.open(errors="replace") as f:
            for line in f:
                if line.rstrip() == "{":
                    try:
                        report = json.loads(line + f.read())
                    except ValueError:
                        return {}
                    index = int(match[1])
                    if index in reports or not isinstance(report, dict):
                        return {}
                    reports[index] = report
                    break
    if not reports or sorted(reports) != list(range(len(reports))):
        return {}
    totals = Counter()
    kinds = Counter()
    for d in reports.values():
        if not positive(d.get("sessions")) or not positive(d.get("turns_per_session")):
            return {}
        for k in ("sessions", "turns_completed", "errors", "stream_errors", "streamed_events", "streaming_sessions"):
            if type(d.get(k)) is not int or d[k] < 0:
                return {}
            totals[k] += d[k]
        if d["turns_completed"] != d["sessions"] * d["turns_per_session"]:
            return {}
        by_kind = d.get("stream_error_kinds") or {}
        if not isinstance(by_kind, dict):
            return {}
        for k, v in by_kind.items():
            if type(v) is int and v > 0 and k in ("connect", "request", "timeout", "token"):
                kinds[k] += v
    return {"drivers": len(reports), **totals, "kinds": dict(kinds)}


def complete(run):
    s = run["summary"]
    if not all(positive(n) for n in (run.get("finished"), s.get("drivers"), s.get("reports"),
                                     s.get("sessions"), s.get("turns_completed"))):
        return False
    if s["drivers"] != s["reports"] or type(s.get("errors")) is not int or s["errors"] != 0:
        return False
    hist = s.get("turn")
    if not isinstance(hist, list) or len(hist) != s["drivers"] or not all(
            isinstance(h, dict) and positive(h.get("count")) for h in hist):
        return False
    if sum(h["count"] for h in hist) != s["turns_completed"]:
        return False
    totals = run.get("driver_totals")
    if totals is not None:
        return bool(totals) and all(type(s.get(k)) is int and v == s[k] for k, v in totals.items() if k != "kinds")
    # Compact summaries need an independent workload declaration.
    return positive(s.get("turns_per_session")) and s["sessions"] * s["turns_per_session"] == s["turns_completed"]


def fault_covered(run, rows):
    """Pod ordinals start at zero, node ids at one. Verify disappearance and catch-up."""
    groups = {n["id"].split("/")[0] for r in rows for n in r["nodes"]}
    covered = set()
    for line in run["chaos"].splitlines():
        m = re.fullmatch(r"t=(\d+): killing (?:cell|shard)(\d+)-(\d+) and a quarter of the executors", line.strip())
        if not m:
            continue
        t, group = int(m[1]), m[2]
        target = f"{group}/{int(m[3]) + 1}"
        before = gap = None
        for row in rows:
            nodes = {n["id"]: n for n in row["nodes"] if n["id"].startswith(group + "/")}
            leader = next((n.get("applied") for n in nodes.values() if n["leader"]), None)
            if not positive(leader):
                continue
            if row["t"] <= t and target in nodes:
                before = leader
            elif row["t"] > t and before and target not in nodes and leader > before:
                gap = leader
            elif gap and nodes.get(target, {}).get("applied", 0) >= gap:
                covered.add(group)
                break
    return bool(groups) and groups == covered


def streams_clean(s):
    return (positive(s.get("streaming_sessions")) and positive(s.get("streamed_events"))
            and type(s.get("stream_errors")) is int and s["stream_errors"] == 0)
