"""What this verifier adds to the generic engine (lib/engine/hooks.py):
agents, shards and pace as target names, the density and run-size rules,
proven agents, EKS run import and paid dispatch, and the report notes
about the model's inputs and the coding profile.

Kept per verifier on purpose (owner, 2026-11-24): agents-1m and agents-75k
verify different goals and may diverge, so each owns its copy.
"""

import datetime as dt
import json
import math
import os
import re
import sys

import checks as K
from engine import score as S
from engine.hooks import Hooks
from engine.report import fmt, latest_metric


def gate_streak(cfg, runs, current):
    """Count distinct, fully observed attempts in event order. A partial drive breaks the streak."""
    from checks.cloud import dispatch_inputs
    expected = dispatch_inputs(cfg, cfg.goal["agents"]["total"], "")
    seen = set()
    streak = 0
    for run in sorted([current, *reversed(runs)], key=lambda r: r["at"], reverse=True):
        if not run.get("imported") or not cfg.accepts(run.get("fingerprint")) or run["at"] > current["at"]:
            continue
        identity = str(run["imported"]).removeprefix("run-")
        if identity in seen:
            continue
        seen.add(identity)
        es = {e["point"]: e for e in run.get("entries", [])}
        if (run.get("invalid") or (run.get("agents") or 0) < cfg.hooks.full_size(cfg)
                or not {"A1", "A4", "B5", "E1"} <= es.keys()
                or es["B5"].get("concurrent") is not True or es["B5"].get("value") is not True
                or not es["A1"].get("reconciled") or not es["A1"].get("streams_clean")
                or not all(S.passes(cfg.point(pid), es[pid], cfg.target(cfg.point(pid))) for pid in ("A1", "A4", "E1"))):
            break
        # A clean subset cannot certify the full dispatch. Each driver
        # truncates its own requested streaming count to whole sessions.
        drivers = es["A1"].get("drivers") or 0
        streams = es["A1"].get("streaming_sessions") or 0
        # Even before accounting for the ramp, a shorter drive cannot
        # deliver the goal's hour of work. This is only a lower bound.
        pace = cfg.goal["pace"]
        minimum = math.ceil(run["agents"] * pace["steady_minutes"] * 60 / pace["turn_every_s"])
        lag = es["A1"].get("delivery_p99_ms")
        if (type(lag) is not int or not 0 <= lag <= cfg.goal["limits"]["stream_p99_ms"]
                or es["A1"].get("simultaneous") is not True
                or (es["A1"].get("completed_turns") or 0) < minimum
                or drivers < int(expected["drivers"]) or (es["E1"].get("groups") or 0) < int(expected["cells"])
                or not run["agents"] * float(expected["stream"]) - drivers < streams <= run["agents"]):
            break
        streak += 1
    return streak


def imported_ids(runs):
    """saas run ids already in the journal."""
    ids = set()
    for r in runs:
        rid = re.sub(r"\D", "", str(r.get("imported") or ""))
        if rid:
            ids.add(int(rid))
    return ids


def next_gate_run(cfg, env):
    """The oldest finished gate run newer than every imported one: R10
    counts passing runs in a row, so runs go into the journal in the order
    they happened. Smaller runs on the way are passed over."""
    from checks import cloud
    done = imported_ids(env["runs"])
    for rid in cloud.gate_runs(max(done, default=0)):
        path = cloud.fetch(rid, os.path.join(env["evidence"], f"artifact-{rid}"))
        data = cloud.read_run(path)
        if cloud.is_gate(data, cfg.goal["agents"]["total"]):
            return str(rid), path, data
        print(f"run {rid}: not at the gate's size, passed over")
    return None


class AgentsVerifier(Hooks):
    size_unit = "agents"
    dirty_paths = ("crates", "scripts", "verifiers")
    default_levels = ("L0", "L1")    # model + simulation: free and automatic

    # Goal and targets
    def default_size(self, cfg):
        return cfg.goal["agents"]["total"]

    def milestone_sizes(self, cfg):
        return cfg.goal.get("milestones", {}).get("agents", [])

    def full_size(self, cfg, agents=None):
        """Agents a run needs for shared points: the goal's (or milestone's)
        count times [agents] full_run_min_share (1.0 unless the goal says)."""
        n = agents or cfg.default_size()
        return n * cfg.goal["agents"].get("full_run_min_share", 1.0)

    def derived(self, cfg, n):
        g = cfg.goal
        pace = g["pace"]
        return {
            "agents": n,
            "coding_agents": n * g["agents"]["coding_share"],
            "turns_per_sec": n / pace["turn_every_s"],
            "peak_turns_per_sec": n / pace["turn_every_s"] * pace["peak_multiplier"],
            "ramp_per_sec": n / (pace["ramp_minutes"] * 60),
            "shards": math.ceil(n / g["density"]["sessions_per_shard"]),
        }

    # Checks
    def checks(self):
        return K.all_checks()

    def not_built(self):
        return K.NOT_BUILT

    def context(self, cfg, args):
        from checks import model
        return {"profile": model.load_profile(), "size": args.size}

    def add_args(self, ap):
        ap.add_argument("--size", type=float, default=1.0, help="local runs at this share of goal density")
        ap.add_argument("--spend", help="reason for a paid cloud run (needed by cloud-slice and full)")
        ap.add_argument("--image", help="agentd image by digest for a paid cloud run (ghcr.io/everruns/agentd@sha256:...)")
        ap.add_argument("--require-workload", metavar="JOB", help="fail an import that missed the rendered driver job")
        ap.add_argument("--fault-groups", type=int, default=0, help="shard groups whose loss and recovery the job requested")
        ap.add_argument("--fault-executors", type=int, default=0, help="number of executors killed in the same fault")
        ap.add_argument("--require-gate", action="store_true", help="fail if this import cannot extend R10")
        ap.add_argument("--preflight", action="store_true", help="check the full fleet plan offline and exit")
        ap.add_argument("--dry-run", action="store_true", help="print the paid dispatch, start nothing")
        ap.add_argument("--import-run", metavar="RUN", help="score a finished saas dataplane-load run (id or dir)")
        ap.add_argument("--commit", help="everruns commit an imported run's image was built from "
                        "(default: the revision label of the agentd image the run deployed)")
        ap.add_argument("--run-id", help="the saas run id of an --import-run directory (default: its digits)")
        ap.add_argument("--import-new", action="store_true",
                        help="import the oldest gate run not yet recorded (repeat until none is left)")

    # Runs and scoring
    def stamp(self, outputs, run):
        agents, coding = None, False
        for out in outputs:
            for e in out.entries:
                if getattr(out, "density", None) is not None:
                    e.setdefault("density", out.density)
                if getattr(out, "agents", None) is not None:
                    e.setdefault("agents", out.agents)
            agents = agents or getattr(out, "agents", None)
            coding = coding or getattr(out, "coding_load", False)
        run["agents"] = agents
        run["coding_load"] = coding

    # Scaled shard soaks (levels.toml [L2.scaled]): below goal density a soak
    # counts when its Raft log reached about the gate's share of the limit,
    # at a certainty scaled by how often a soak's out-of-memory verdict
    # matched the next imported gate run's.
    _gate_share = None
    _agreement = (0, 0)

    def _scaled(self, cfg):
        return cfg.levels.get("L2", {}).get("scaled")

    def _below_density(self, cfg, run, entry):
        density = entry.get("density", run.get("density"))
        return density is None or density < 0.95 * cfg.goal["density"]["sessions_per_shard"]

    def prepare(self, cfg, runs):
        sc = self._scaled(cfg)
        if not sc:
            return
        gates, soaks = [], []
        for run in sorted(runs, key=lambda r: r["at"]):
            if run.get("invalid") or not cfg.accepts(run.get("fingerprint")):
                continue
            for e in run.get("entries", []):
                share = e.get("resident_wal_share")
                if (e["point"] != "A4" or e.get("value") is None
                        or type(share) not in (float, int) or not 0 < share <= 1):
                    continue
                if (e["level"] == "L4" and e.get("calibration_ready") is True
                        and (run.get("agents") or 0) >= self.full_size(cfg)
                        and not self._below_density(cfg, run, e)):
                    gates.append((run["at"], e))
                elif e["level"] == "L2" and self._below_density(cfg, run, e):
                    soaks.append((run["at"], e))
        self._gate_share = gates[-1][1]["resident_wal_share"] if gates else None
        agree = n = 0
        for at, g in gates:
            ref = g["resident_wal_share"]
            before = [e for t, e in soaks if t < at
                      and abs(e["resident_wal_share"] - ref) <= sc["log_share_tolerance"] * ref]
            if before:
                n += 1
                agree += (before[-1]["value"] == 0) == (g["value"] == 0)
        self._agreement = (agree, n)

    def _calibrated(self, cfg, entry):
        sc = self._scaled(cfg)
        share, gate = entry.get("resident_wal_share"), self._gate_share
        if not sc or type(share) not in (int, float) or not 0 < share <= 1 or not gate or entry["level"] != "L2":
            return False
        return abs(share - gate) <= sc["log_share_tolerance"] * gate

    def certainty(self, cfg, run, point, entry):
        c = cfg.certainty(entry["level"])
        if point.scales == "per_shard" and entry["level"] == "L2" and self._below_density(cfg, run, entry):
            agree, n = self._agreement
            c = self._scaled(cfg)["certainty"] * (agree + 1) / (n + 1)
        return c

    def exclusion(self, cfg, run, point, entry, size):
        if (point.id == "B1" and entry["level"] == "L0" and entry.get("value") is not None
                and not (run.get("metrics") or {}).get("limiting_resource")):
            return "legacy CPU-only estimate, rerun the model"
        if point.id in ("B5", "E5") and entry["level"] == "L1" and entry.get("value") is True and not entry.get("timed"):
            return "functional test only, required timing unmeasured"
        if run.get("imported") and not any(e.get("reconciled") for e in run.get("entries", [])):
            return "legacy cloud import: re-import with driver reconciliation"
        if run.get("imported") and point.id in ("R10", "B5") and entry.get("value"):
            if not any(e["point"] == "B5" and e.get("concurrent") is True for e in run.get("entries", [])):
                return "legacy import missing concurrent stream samples"
        lvl = int(entry["level"][1:])
        density = entry.get("density", run.get("density"))
        want = cfg.goal["density"]["sessions_per_shard"]
        if point.scales == "per_shard" and lvl >= 2 and (density is None or density < 0.95 * want):
            if not self._calibrated(cfg, entry):
                share = entry.get("resident_wal_share")
                why = (f"; log at {share:.1%} of its limit, the gate's {self._gate_share:.1%}"
                       if type(share) in (float, int) and self._gate_share else "; no comparable resident WAL calibration")
                return f"below goal density ({density or 0:,.0f} < {want:,} sessions per shard){why}"
        n = entry.get("agents", run.get("agents")) or 0
        if point.id == "R10" and entry["value"] == 0:
            return None  # A partial attempt breaks a prior streak.
        if point.scales == "shared" and lvl >= 3 and n < self.full_size(cfg, size):
            return f"shared part from a run of {n:,} agents, below {size:,}"
        return None

    def skip_validity(self, cfg, run, point):
        # The coding realism check (G6) only judges runs that played the coding load.
        return point.id == "G6" and not run.get("coding_load", True)

    def command(self, cfg, a, env):
        from checks import cloud
        job = getattr(a, "require_workload", None)
        groups, executors = getattr(a, "fault_groups", 0), getattr(a, "fault_executors", 0)
        if (groups or executors) and (not job or min(groups, executors) < 1):
            raise SystemExit("fault checks need --require-workload and positive --fault-groups and --fault-executors")
        if job and not a.import_run:
            raise SystemExit("--require-workload needs --import-run")
        if getattr(a, "require_gate", False) and not a.import_run:
            raise SystemExit("--require-gate needs --import-run")
        if getattr(a, "preflight", False):
            plan = cloud.preflight(cfg)
            print(json.dumps(plan, indent=2))
            return int(not plan["ok"])
        level = env["level"]
        if level in ("L3", "L4"):
            cmd = cloud.dispatch(cfg, level, a.spend, a.image, dry_run=a.dry_run)
            print(("would run: " if a.dry_run else "started: ") + " ".join(cmd))
            if a.dry_run:
                size = None if level == "L4" else cfg.goal["density"]["sessions_per_shard"]
                for problem in cloud.preflight(cfg, size)["problems"]:
                    print(f"Dispatch blocked. {problem}")
            else:
                print("when it finishes: verify --import-run <run id> --record")
            return 0
        if a.import_new:
            found = next_gate_run(cfg, env)
            if found is None:
                print("no gate run left to import")
                return 0
            run_id, path, data = found
        elif a.import_run:
            path = a.import_run
            if not os.path.isdir(path):
                path = cloud.fetch(a.import_run, os.path.join(env["evidence"], "artifact"))
            run_id = a.run_id or re.sub(r"\D", "", os.path.basename(os.path.normpath(a.import_run))) or a.import_run
            data = cloud.read_run(path)
        else:
            return None
        commit = a.commit
        if commit is None:
            digest = cloud.run_image(path)
            commit = cloud.image_commit(digest) if digest else None
            if commit is None:
                print("warning: no agentd image commit found; freshness will treat this run as old code")
        agents = (data["summary"] or {}).get("sessions") or 0
        lvl = level or ("L4" if agents >= self.full_size(cfg) or "L3" not in cfg.levels else "L3")
        out = cloud.import_run(data, run_id, lvl, cfg.goal["agents"]["total"],
                               cfg.goal["limits"]["stream_p99_ms"], cfg.goal["agents"]["streaming_share"],
                               cfg.goal["limits"]["errors_share_max"])
        extra = {"imported": run_id}
        if data.get("finished"):  # the run's own time, so "newest result wins" holds
            extra["at"] = dt.datetime.fromtimestamp(data["finished"], dt.timezone.utc).isoformat().replace("+00:00", "Z")
        streak = 0
        if cfg.has("R10"):
            current = dict(extra, at=extra.get("at", "9999"), fingerprint=cfg.fingerprint,
                           agents=agents, entries=out.entries)
            streak = gate_streak(cfg, env["runs"], current)
            out.add("R10", lvl, streak, note=f"{streak} consecutive full, fault-covered runs with clean streams")
        run = env["make_run"](cfg, [out], [lvl], f"import: saas dataplane-load run {run_id}", env["started"],
                              commit=commit or "", extra=extra)
        if job:
            with open(job) as f:
                problems = cloud.workload_failures(data, json.load(f), groups, cfg.goal["limits"], executors)
            if problems:
                run["failed_requirement"] = True
                run["notes"].extend(problems)
                for problem in problems:
                    print(f"Workload failed. {problem}", file=sys.stderr)
        if getattr(a, "require_gate", False) and (streak < 1 or run.get("invalid") or not commit):
            run["failed_requirement"] = True
            run["notes"].append("This import lacks a qualifying full attempt or pinned image revision.")
        run["run"] = f"{run['at']}-{lvl}-saas-{run_id}"
        return run

    # Report
    def proven_agents(self, cfg, runs):
        """Largest L3/L4 run whose gate results all passed (and had at least one)."""
        best = 0
        gates = {p.id for p in cfg.points if p.gate}
        for run in runs:
            if not cfg.accepts(run.get("fingerprint")) or run.get("invalid"):
                continue
            es = [e for e in run.get("entries", []) if e["point"] in gates and e["level"] in ("L3", "L4")]
            if not any(e["point"] == "B5" and e.get("concurrent") is True and e.get("value") is True
                       for e in run.get("entries", [])):
                continue
            if not any(e["point"] == "A1" and e.get("reconciled") for e in es):
                continue
            if {"A1", "A4"} <= {e["point"] for e in es} and all(S.passes(cfg.point(e["point"]), e, cfg.target(cfg.point(e["point"]))) for e in es):
                best = max(best, run.get("agents") or 0)
        return best

    def summary(self, cfg, runs, fresh):
        return {
            "proven_agents": self.proven_agents(cfg, runs),
            "model_inputs": latest_metric(runs, "model_inputs")[0],
            "assumptions": latest_metric(runs, "model_assumptions")[0],
            "realism": latest_metric(runs, "realism")[0],
            "coding_profile": latest_metric(runs, "coding_profile")[0],
        }

    def record_fields(self):
        return ("proven_agents",)

    def history_columns(self):
        return [("Proven", "proven_agents")]

    def headline(self, cfg, rep):
        return f"Proven agents {fmt(rep['proven_agents'])} for completion and restart checks only."

    def notes(self, cfg, rep):
        from checks.cloud import preflight
        L = [f"- L4 blocked. {problem}" for problem in preflight(cfg)["problems"]]
        for k, v in (rep.get("model_inputs") or {}).items():
            L.append(f"- measured {k} = {fmt(v['value'])} ({v['level']}, {v['from']})")
        for k, v in (rep.get("assumptions") or {}).items():
            L.append(f"- assumed {k} = {fmt(v)} (until G1/G2 measure it)")
        cp = rep.get("coding_profile")
        if cp:
            L.append(f"- coding profile: {cp['sessions']} sessions, {cp['turns']} turns, captured {cp['captured']}"
                     + (" (few sessions: refresh with workload/capture.py on more transcripts)" if (cp["sessions"] or 0) < 20 else ""))
        return L


VERIFIER = AgentsVerifier()
