"""L3/L4 cloud: the SaaS data plane load workflow (everruns/saas
.github/workflows/dataplane-load.yml) on EKS.

Two halves:
- import: read a finished run's artifact (summary.json, samples.jsonl,
  usage.jsonl, chaos.log) into evidence. A run at the goal's density per
  shard counts for the per-shard points; shared points count only from a run
  of the goal's full size (or a milestone's).
- dispatch: start a run with the goal's numbers. Paid, so it refuses
  without --spend and a reason; the full run also needs the owner's
  approval recorded in goal.toml [approval]. Dispatching only starts the
  run; `verify --import-run <run id>` records it when it finishes.

Decisions:
- The 75k gate's runs are this verifier's full-level evidence: a run holding
  at least 95% of the goal's sessions counts as full, so both per-shard and
  shared points count from it.
- Exactly-once (A1) from a cloud run is "0 errors and every turn
  completed"; the run has no tool ledger, so A2 and A3 come from L1/L2.
- D7 needs the driver pods' CPU limit; the workflow runs them without one,
  so D7 is not measured from these runs (noted, not guessed).
"""

import json
import math
import os
import re
import statistics
import subprocess

import load_evidence as evidence
from . import Check, Output

PUT_USD = 0.005 / 1000


def read_run(path):
    def load(name, jsonl=False):
        f = os.path.join(path, name)
        if not os.path.exists(f):
            return [] if jsonl else None
        with open(f) as fh:
            return [json.loads(l) for l in fh if l.strip()] if jsonl else (
                json.load(fh) if name.endswith(".json") else fh.read())
    fin = (load("finished") or "").strip()
    start = (load("started") or "").strip()
    return {"started": int(start) if start.isdigit() else None, "pods": load("pods.json"),
            "driver_totals": evidence.driver_totals(path), "victims": load("victims.tsv") or "",
            "summary": load("summary.json"), "samples": load("samples.jsonl", True),
            "usage": load("usage.jsonl", True), "chaos": load("chaos.log") or "",
            "finished": int(fin) if fin.isdigit() else None}


def condense(samples):
    """Per-sample fleet figures: what the adapters need, a few KB per run."""
    rows = []
    for r in samples:
        nodes = []
        for sh, ns in (r.get("shards") or r.get("cells") or {}).items():  # "cells" before 2026-11-22
            for n, s in ns:
                if isinstance(s, dict):
                    nodes.append({"id": f"{sh}/{n}", "rss": s.get("rss_mb") or 0, "res": s.get("resident_mb") or 0,
                                  "log": s.get("log_mb") or 0, "sessions": s.get("sessions") or 0,
                                  "wal": s.get("wal_resident_bytes"), "limit": s.get("memory_limit_bytes"),
                                  "active_streams": s.get("active_streams"), "stream_limit": s.get("stream_limit"),
                                  "leader": s.get("leader") == n, "applied": s.get("applied") or 0, "unshipped_ms": s.get("unshipped_ms")})
        rows.append({"t": r["t"], "nodes": nodes})
    return rows


def unshipped_p99_s(rows):
    vals = sorted(n["unshipped_ms"] for r in rows for n in r["nodes"] if n["leader"] and n["unshipped_ms"] is not None)
    if not vals:
        return None
    return vals[min(len(vals) - 1, int(0.99 * len(vals)))] / 1000


def restart_kinds(restarts):
    """Container restarts by cause, from the workflow's "N (reason)" strings.

    Decision: an out-of-memory kill and a crash with a known exit code fail the
    gate; exit 75 is agentd restarting itself before its limit
    (`memwatch::RESTART_EXIT`) and is counted apart. A restart whose reason is
    a bare "Error" cannot establish a clean run:
    the workflow records "exit N" only when the reason is missing.
    """
    kinds = {"oom": 0, "controlled": 0, "crash": 0, "unknown": 0}
    for v in restarts.values():
        m = re.fullmatch(r"([1-9]\d*) \((.*)\)", str(v))
        if not m:
            kinds["unknown"] += 1
            continue
        n, why = int(m.group(1)), m.group(2)
        code = re.search(r"exit (\d+)", why)
        if "OOMKilled" in why:
            kinds["oom"] += n
        elif code and code.group(1) == "75":
            kinds["controlled"] += n
        elif code:
            kinds["crash"] += n
        else:
            kinds["unknown"] += n
    return kinds


def workload_failures(run, job, fault_groups, limits, fault_executors=0):
    """Check the requested workload, independently of eligibility for fleet credit."""
    spec = job["spec"]
    args = spec["template"]["spec"]["containers"][0]["args"]

    def arg(name, default=None):
        return args[args.index(name) + 1] if name in args else default

    failures = []
    summary = run["summary"]
    totals = run.get("driver_totals") or {}
    reports = totals.get("workloads", [])
    if (not evidence.complete(run, limits["errors_share_max"])
            or not evidence.positive(spec["completions"]) or len(reports) != spec["completions"]):
        failures.append("Missing drivers, failed outcomes, excessive shedding or unreconciled counts.")
    if summary.get("restarts") != {}:
        failures.append("Missing restart evidence or unexpected container restarts.")
    interval = int(arg("--steady-interval", 0))
    turns, sessions = int(arg("--turns")), int(arg("--sessions"))
    share = float(arg("--stream"))
    for d in reports:
        if (d["agent"] != arg("--agent") or d["turns_per_session"] != turns
                or ("--rate" not in args and d["sessions"] != sessions)):
            failures.append("Driver ran a different agent, population or turn count.")
        # Untimed Poisson arrivals have a ceiling. A timed ramp owes every session.
        if interval:
            ramp = float(arg("--duration"))
            wall = d["wall_secs"]
            last_due = ramp + interval * (10 + (5 - 0.5 / sessions) / 3)
            if (d["steady_interval"] != interval or d["ramp_secs"] != ramp or d["sessions"] != sessions
                    or turns != 16 or d["steady_offered"] != 10 * sessions or d["peak_offered"] != 5 * sessions
                    or type(wall) not in (float, int) or not last_due - 1 <= wall <= WORKFLOW_STOP_S):
                failures.append("Driver missed the requested ramp, steady or peak workload.")
        # Poisson arrivals can stop partway through the shuffled list.
        # Only a complete list owes the exact quota. Check every live stream.
        quota = math.floor(share * d["sessions"])
        streams = d["streaming_sessions"]
        exact = interval or "--rate" not in args or d["sessions"] == sessions
        lag = evidence.delivery_lag(d)
        if interval and streams >= 1000 and not d["sampled_mix"]:
            failures.append("The timed stream sample does not cover every completed scenario.")
        if ((exact and streams != quota) or (quota and not streams) or streams > d["sessions"]
                or (streams and (lag is None or lag > limits["stream_p99_ms"]))):
            failures.append("Incomplete streams, gaps, duplicates or excessive delivery latency.")
    if not evidence.zero(summary.get("stream_errors")):
        failures.append("Stream requests failed.")
    if fault_groups:
        rows = condense(run["samples"])
        groups = {n["id"].split("/")[0] for row in rows for n in row["nodes"]}
        expected = math.floor(share * sessions) * spec["completions"] if interval else 0
        if (groups != {str(i) for i in range(fault_groups)}
                or evidence.drivers_at_fault(run) != spec["completions"]
                or not evidence.fault_covered(run, rows, streams=expected or None, pilot=True)):
            failures.append("Missing concurrent driver, loss or catch-up evidence.")
        if not evidence.executors_replaced(run, fault_executors):
            failures.append("Missing executor loss or readiness evidence.")
    return list(dict.fromkeys(failures))


def import_run(run, run_id, level, goal_agents, stream_p99_ms=1000, streaming_share=0.2, max_shed=0.001):
    s = run["summary"]
    rows = condense(run["samples"])
    shards = len({n["id"].split("/")[0] for r in rows for n in r["nodes"]}) or 3
    peak_sessions = s.get("peak_sessions") or s.get("sessions")
    out = Output(agents=s.get("sessions"), density=peak_sessions / shards)
    ev = f"saas dataplane-load run {run_id}"
    complete = evidence.complete(run, max_shed)
    active = evidence.drivers_at_fault(run)
    simultaneous = active is not None and active == s.get("drivers")
    out.notes.append(f"Drivers active through faults {active if active is not None else 'unknown'}/{s.get('drivers')}")
    restarts = s.get("restarts")
    kinds = restart_kinds(restarts) if isinstance(restarts, dict) else None
    ooms = None if not kinds or kinds["unknown"] else kinds["oom"] + kinds["crash"]
    note = f"{s.get('errors')} errors and {s.get('shed')} retries over {s.get('turns_completed')} turns, {s.get('reports')}/{s.get('drivers')} drivers"
    if (run.get("driver_totals") or {}).get("verified_outcomes") is not True:
        note += ". Missing per-driver successful outcome evidence"
    out.add("A1", level, complete, note=note if complete else f"incomplete or failed: {note}", evidence=ev,
            reconciled=True, simultaneous=simultaneous, completed_turns=s.get("turns_completed"),
            delivery_p99_ms=(run.get("driver_totals") or {}).get("p99_ms"),
            streams_clean=evidence.streams_clean(s), drivers=s.get("drivers"),
            streaming_sessions=s.get("streaming_sessions"))
    lag = (run.get("driver_totals") or {}).get("p99_ms")
    streams = s.get("streaming_sessions")
    concurrent = (complete and simultaneous and evidence.positive(streams)
                  and evidence.fault_covered(run, rows, streams=streams))
    delivered = (concurrent and evidence.streams_clean(s) and type(lag) is int and 0 <= lag <= stream_p99_ms
                 and evidence.positive(streams) and s["sessions"] * streaming_share - s["drivers"] < streams <= s["sessions"])
    out.add("B5", level, delivered, timed=True, concurrent=concurrent, evidence=ev,
            note=f"Worst driver delivery p99 {lag} ms. Target {stream_p99_ms} ms. "
                 f"Concurrent streams observed before, during and after loss in each group: {concurrent}.")
    stream_kinds = (run.get("driver_totals") or {}).get("kinds", {})
    out.notes.append(f"Stream request errors: {s.get('stream_errors')} ({stream_kinds}). Counts alone do not prove delivery.")
    peak_log = max((n["log"] for r in rows for n in r["nodes"]), default=None)
    nodes = [n for r in rows for n in r["nodes"]]
    measured = nodes and all(evidence.positive(n["wal"]) and evidence.positive(n["limit"]) for n in nodes)
    share = max(n["wal"] / n["limit"] for n in nodes) if measured else None
    out.add("A4", level, ooms, peak_log_mb=peak_log, resident_wal_share=share,
            calibration_ready=delivered and ooms is not None, note=("unknown restart evidence" if ooms is None else
            ", ".join(f"{k} {v}" for k, v in restarts.items()) or "no restarts"), evidence=ev)
    recovered = complete and simultaneous and evidence.fault_covered(run, rows)
    out.add("E1", level, recovered, groups=shards if recovered else 0, note="all groups covered" if recovered else
            "missing concurrent drivers, completed work or observed loss and catch-up in every group", evidence=ev)
    per_shard = peak_sessions / shards
    c1 = s["peak_node_rss_mb"] / per_shard * 1000
    out.add("C1", level, round(c1, 1), note=f"peak node {s['peak_node_rss_mb']:,} MB at {per_shard:,.0f} sessions per shard", evidence=ev)
    turns = s.get("turns_completed") or 0
    puts = sum((s.get("store_puts") or {}).values())
    if puts and turns:
        out.add("C5", level, round(puts / turns, 3), evidence=ev)
        out.metrics["store_puts_per_turn"] = round(puts / turns, 3)
    out.metrics["node_mb_per_1k_sessions"] = round(c1, 1)
    if rows:
        out.metrics["node_base_mb"] = round(statistics.fmean(n["rss"] for n in rows[0]["nodes"]) or 60)
        # C3: what the node does not account for, at each node's peak.
        worst = 0.0
        for nid in {n["id"] for r in rows for n in r["nodes"]}:
            pk = max((n for r in rows for n in r["nodes"] if n["id"] == nid), key=lambda n: n["rss"])
            if pk["rss"] > 1000:
                worst = max(worst, (pk["rss"] - pk["res"] - pk["log"]) / pk["rss"])
        out.add("C3", level, round(worst, 3), note="peak node: resident set less resident events and Raft log", evidence=ev)
        p99 = unshipped_p99_s(rows)
        if p99 is not None:
            out.add("F3", level, round(p99, 2), note="leaders' oldest unshipped entry, p99 over the run", evidence=ev)
    usage = (s.get("usage") or {}).get("components") or {}
    tps = s.get("turns_per_sec") or 0
    if usage and tps:
        cell, exe = usage.get("cell", {}), usage.get("executor", {})
        shard_ms = cell["cpu_cores_avg"] * 1000 / tps
        out.add("C4", level, round(shard_ms, 1), note=f"{cell['cpu_cores_avg']} cell cores at {tps} turns/s", evidence=ev)
        out.metrics["shard_core_ms_per_turn"] = round(shard_ms, 1)
        out.metrics["executor_core_ms_per_turn"] = round(exe["cpu_cores_avg"] * 1000 / tps, 1)
        if s.get("peak_running_turns"):
            c2 = exe["memory_mb_peak"] / s["peak_running_turns"]
            out.add("C2", level, round(c2, 3), note=f"{exe['memory_mb_peak']:,} MB at {s['peak_running_turns']:,} running turns", evidence=ev)
            out.metrics["executor_mb_per_running_turn"] = round(c2, 3)
        backlog = [b["running"] for b in s.get("backlog", []) if b["running"]]
        if backlog:
            out.metrics["turn_seconds_in_flight"] = round(statistics.fmean(backlog) / tps, 1)
        if s.get("compute_usd_estimate") is not None and rows:
            hours = rows[-1]["t"] / 3600
            agent_hours = s["sessions"] * hours
            usd = (s["compute_usd_estimate"] + puts * PUT_USD) / agent_hours
            out.add("C6", level, round(usd, 7), note=f"${s['compute_usd_estimate']} compute + ${puts * PUT_USD:.2f} store writes over {agent_hours:,.0f} agent-hours", evidence=ev)
            out.metrics["usd_per_agent_hour"] = round(usd, 7)
    out.notes.append("D7 not measured: the workflow runs drivers without a CPU limit")
    out.notes.append("F1 is measured only by the local steady-window soak.")
    out.metrics["run_summary"] = {k: s.get(k) for k in ("sessions", "turns_completed", "errors", "shed", "turns_per_sec",
                                                         "peak_sessions", "peak_running_turns", "peak_node_rss_mb")}
    return out


def fetch(run_id, dest):
    """Download a saas workflow run's artifact into dest (needs gh)."""
    os.makedirs(dest, exist_ok=True)
    r = subprocess.run(["gh", "api", f"repos/everruns/saas/actions/runs/{run_id}/artifacts"],
                       capture_output=True, text=True, check=True)
    arts = json.loads(r.stdout)["artifacts"]
    if not arts:
        raise SystemExit(f"run {run_id} has no artifact")
    zpath = os.path.join(dest, "artifact.zip")
    with open(zpath, "wb") as f:
        subprocess.run(["gh", "api", arts[0]["archive_download_url"]], stdout=f, check=True)
    subprocess.run(["unzip", "-o", "-q", zpath, "-d", dest], check=True)
    return dest


AGENTD_IMAGE = re.compile(r"ghcr\.io/everruns/agentd@(sha256:[0-9a-f]{64})")
MANIFEST_TYPES = ", ".join([
    "application/vnd.oci.image.index.v1+json", "application/vnd.oci.image.manifest.v1+json",
    "application/vnd.docker.distribution.manifest.list.v2+json",
    "application/vnd.docker.distribution.manifest.v2+json"])


def run_image(path):
    """The agentd image digest a run deployed, from its pods.json."""
    f = os.path.join(path, "pods.json")
    if not os.path.exists(f):
        return None
    with open(f) as fh:
        found = AGENTD_IMAGE.findall(fh.read())
    return found[0] if found else None


def image_commit(digest, get=None):
    """The everruns commit an agentd image was built from: its
    org.opencontainers.image.revision label (agentd-image.yml sets it).

    Decision: read anonymously from ghcr.io, where the agentd images are
    public, so an import needs no registry credentials and the commit comes
    from the image itself rather than from whoever imports the run.
    """
    import urllib.request

    def fetch(url, token=None, accept=None):
        req = urllib.request.Request(url)
        if token:
            req.add_header("Authorization", f"Bearer {token}")
        if accept:
            req.add_header("Accept", accept)
        with urllib.request.urlopen(req, timeout=30) as r:
            return json.load(r)

    get = get or fetch
    base = "https://ghcr.io/v2/everruns/agentd"
    token = get("https://ghcr.io/token?scope=repository:everruns/agentd:pull")["token"]
    m = get(f"{base}/manifests/{digest}", token, MANIFEST_TYPES)
    if m.get("manifests"):  # an index: the linux/amd64 image, else the first
        pick = next((x for x in m["manifests"] if (x.get("platform") or {}).get("architecture") == "amd64"),
                    m["manifests"][0])
        m = get(f"{base}/manifests/{pick['digest']}", token, MANIFEST_TYPES)
    config = get(f"{base}/blobs/{m['config']['digest']}", token)
    return ((config.get("config") or {}).get("Labels") or {}).get("org.opencontainers.image.revision")


def gate_runs(after=0):
    """Finished saas dataplane-load runs newer than run id `after`, oldest
    first. Cancelled runs are not gate attempts and are left out."""
    r = subprocess.run(["gh", "api", "repos/everruns/saas/actions/workflows/dataplane-load.yml/runs?status=completed&per_page=50"],
                       capture_output=True, text=True, check=True)
    runs = json.loads(r.stdout)["workflow_runs"]
    keep = [x["id"] for x in runs if x["id"] > after and x.get("conclusion") in ("success", "failure")]
    return sorted(keep)


def is_gate(run, goal_agents):
    """A run at the gate's size: its sessions peaked at 90% of the goal or
    more. A smaller run (a probe, a slice) is not a gate attempt, so it
    neither extends nor breaks the streak."""
    s = run.get("summary") or {}
    return (s.get("peak_sessions") or s.get("sessions") or 0) >= 0.9 * goal_agents


# The workflow aborts unscheduled drivers after five minutes. Reserve a
# separate drain window for finishing turns and collecting final reports.
WORKFLOW_STOP_S = 9000
DRIVER_START_S = 300
MARGIN_S = 600


def dispatch_inputs(cfg, agents, image):
    lay, g = cfg.layout, cfg.goal
    shards = math.ceil(agents / g["density"]["sessions_per_shard"])
    ramp = g["pace"]["ramp_minutes"] * 60
    turns = 16  # one arrival, ten steady, five at triple rate
    return {
        "image": image,
        "sessions": str(agents),
        "ramp": str(ramp),
        "turns": str(turns),
        "think": "0",
        "steady_interval": str(g["pace"]["turn_every_s"]),
        "stream": str(g["agents"]["streaming_share"]),
        "stream_profile": lay["load_workflow"]["stream_profile"],
        "cells": str(shards),
        "executors": str(max(8, math.ceil(8 * agents / 75_000))),
        "drivers": str(2 if agents == 25_000 else max(3, math.ceil(3 * agents / 75_000))),
        "cell_memory": f"{lay['node_memory_limit_mb'] // 1024}Gi",
        "executor_memory": f"{lay['executor_memory_limit_mb'] // 1024}Gi",
        "agent": "mix",
        "chaos": "true",
    }


def preflight(cfg, agents=None):
    """Necessary conditions for the one-node SaaS workflow. Never contacts the cluster."""
    layout = cfg.layout
    plan = layout["load_workflow"]
    inputs = dispatch_inputs(cfg, agents or cfg.goal["agents"]["total"], "")
    groups, executors, drivers = (int(inputs[k]) for k in ("cells", "executors", "drivers"))
    nodes = groups * layout["nodes_per_shard"]
    # A killed pod must be able to come back with *all* drivers still running.
    memory = (nodes * layout["node_memory_limit_mb"] + executors * layout["executor_memory_limit_mb"]
              + drivers * plan["driver_mib"] + plan["vector_mib"])
    cpu = (1000 * (nodes * layout["node_cpu_cores"] + executors * layout["executor_cpu_cores"])
           + drivers * plan["driver_millicpu"] + plan["vector_millicpu"])
    missing = sorted(set(range(groups)) - set(plan["fault_groups"]))
    remaining = WORKFLOW_STOP_S - DRIVER_START_S - int(inputs["ramp"]) - int(inputs["steady_interval"]) * (10 + 5 / 3)
    pace = cfg.goal["pace"]
    steady_turns = math.ceil(int(inputs["sessions"]) * pace["steady_minutes"] * 60 / pace["turn_every_s"])
    planned_turns = int(inputs["sessions"]) * int(inputs["turns"])
    problems = []
    required = math.ceil(int(inputs["sessions"]) * float(inputs["stream"]))
    survivors = nodes - (groups if cfg.goal["failures"]["node_per_shard_group"] else 0)
    profile = inputs["stream_profile"]
    limits = {"standard": plan["streams_per_node"], "dense": plan["dense_streams_per_node"]}
    if profile not in limits:
        problems.append(f"unknown stream profile {profile!r}")
    slots = survivors * limits.get(profile, 0)
    if slots < required:
        problems.append(f"{required} streams exceed {slots} slots on surviving replicas")
    if (pace["steady_minutes"], pace["peak_minutes"], pace["peak_multiplier"], pace["turn_every_s"]) != (60, 10, 3, 360):
        problems.append("timed driver profile does not match goal pace")
    if planned_turns < steady_turns:
        problems.append("the entire drive offers fewer turns than the steady window alone requires")
    if memory + 2048 > plan["allocatable_mib"]:
        problems.append("insufficient memory including system reserve")
    if cpu + 1000 > plan["allocatable_millicpu"]:
        problems.append("insufficient CPU including system reserve")
    if missing and cfg.goal["failures"]["node_per_shard_group"]:
        problems.append("the workflow cannot demonstrate E1 in every shard group")
    if remaining < MARGIN_S:
        problems.append("last driver may not finish before the workflow deadline")
    return {"ok": not problems, "problems": problems, "machine": layout["machine"],
            "required_streams": required, "surviving_stream_slots": slots,
            "stream_profile": profile,
            "requested_mib": memory, "allocatable_mib": plan["allocatable_mib"],
            "requested_millicpu": cpu, "allocatable_millicpu": plan["allocatable_millicpu"],
            "planned_turns": planned_turns, "minimum_steady_turns": steady_turns,
            "missing_fault_groups": missing, "estimated_margin_s": remaining,
            "drivers": drivers, "sessions": int(inputs["sessions"]), "turns": int(inputs["turns"]),
            "steady_target_tps": cfg.derived()["turns_per_sec"], "peak_target_tps": cfg.derived()["peak_turns_per_sec"]}


def dispatch(cfg, level, spend, image, dry_run=False):
    if not spend or not spend.strip():
        raise SystemExit(f"{level} costs money: pass --spend \"why this run, now\"")
    # The workflow refuses anything but an agentd image pinned by digest.
    if not image or not re.fullmatch(r"ghcr\.io/everruns/agentd@sha256:[0-9a-f]{64}", image):
        raise SystemExit("pass --image ghcr.io/everruns/agentd@sha256:<digest> (from everruns agentd-image.yml)")
    if level == "L4" and not cfg.goal.get("approval", {}).get("full_run"):
        raise SystemExit("the full run needs the owner's approval recorded in goal.toml [approval] full_run")
    # A slice is one cell at goal density: the per-shard costs at a third of the price.
    agents = cfg.goal["agents"]["total"] if level == "L4" else cfg.goal["density"]["sessions_per_shard"]
    inputs = dispatch_inputs(cfg, agents, image)
    cmd = ["gh", "api", "-X", "POST", "repos/everruns/saas/actions/workflows/dataplane-load.yml/dispatches",
           "-f", "ref=main"] + [x for k, v in inputs.items() for x in ("-f", f"inputs[{k}]={v}")]
    if dry_run:
        return cmd
    plan = preflight(cfg, agents)
    if not plan["ok"]:
        raise SystemExit("preflight blocked dispatch: " + "; ".join(plan["problems"]))
    subprocess.run(cmd, check=True)
    return cmd


CHECKS = [
    Check("cloud-slice", "L3", ["A1", "A4", "B5", "C1", "C2", "C3", "C4", "C5", "C6", "E1", "F3"],
          minutes=150, cost_usd=3, needs=("gh",),
          command='verify --level cloud-slice --spend "<reason>" --image <digest>, then verify --import-run <run id>'),
    Check("full", "L4", ["A1", "A4", "B5", "C1", "C2", "C3", "C4", "C5", "C6", "E1", "F3", "R10"],
          # Run 46756930668: $6.02 compute (one 48-vCPU node) and $0.79 store writes.
          minutes=150, cost_usd=8, needs=("gh",),
          command='verify --level full --spend "<reason>" --image <digest> (owner approval in goal.toml)'),
]
