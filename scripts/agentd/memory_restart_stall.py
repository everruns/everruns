"""Owned-PID pause/resume evidence for the optional memory restart proof."""
import atexit
import os
from pathlib import Path
import re
import signal
import subprocess
import time


class OwnedNodeProcesses:
    """Keep node Popen handles within this proof, including their actual status."""
    def __init__(self):
        self.children = {}

    def __enter__(self):
        self.original = subprocess.Popen
        def spawn(args, *positional, **options):
            process = self.original(args, *positional, **options)
            if isinstance(args, (list, tuple)) and len(args) > 1 and args[1] == "node":
                self.children[process.pid] = process
            return process
        subprocess.Popen = spawn
        return self

    def __exit__(self, *_error):
        subprocess.Popen = self.original

    def exited(self, pid):
        process = self.children.get(pid)
        if process is None:
            raise RuntimeError("missing owned node process handle")
        return process.poll()


class EmergencyReserve:
    """Observe real 95% first, then retain the product's hot timer above 92%."""
    def __init__(self):
        self.initial = None
        self.request = None
        self.samples = []
        self.ready = False

    def observe(self, pid, token, share, reading, ballast_mb, limit_mb, now):
        valid = (isinstance(reading, dict)
                 and type(reading.get("rss")) is int and reading["rss"] > 0
                 and type(reading.get("limit")) is int and reading["limit"] > 0
                 and reading.get("behind") is False
                 and reading.get("restarting") is False
                 and type(reading.get("pending")) is bool)
        if not valid:
            if self.initial is not None:
                raise RuntimeError("candidate reserve lost actual pressure feedback")
            return None
        actual = reading["rss"] / reading["limit"]
        if self.initial is None:
            if reading["pending"]:
                raise RuntimeError("candidate reserve needs real 95% before pending below 98%")
            if actual < 0.95:
                return None
            if not token or max(share, actual) >= 0.98:
                raise RuntimeError("candidate reserve needs real 95% before pending below 98%")
            self.initial = {"pid": pid, "process_identity": token, "t_monotonic": now,
                            "rss_share": share, "reading": dict(reading)}
            # Release once, using the smaller actual reading and whole MiB.
            # Repeating the release against an unapplied request could overshoot
            # the 92% floor and reset the product's timer.
            release = int(max(0, (min(share, actual) - 0.925) * limit_mb))
            target = ballast_mb - release
            if release <= 0 or target < 0:
                raise RuntimeError("candidate reserve cannot release synthetic ballast")
            self.request = {"ballast_before_mb": ballast_mb, "ballast_after_mb": target,
                            "target_share": 0.925, "hysteresis_floor": 0.92}
            return target
        if pid != self.initial["pid"] or token != self.initial["process_identity"]:
            raise RuntimeError("candidate reserve process identity changed")
        if min(share, actual) < 0.92 or max(share, actual) >= 0.98:
            raise RuntimeError("candidate reserve left Emergency hysteresis bounds")
        self.samples.append({"t_monotonic": now, "rss_share": share, "reading": dict(reading)})
        if reading["pending"]:
            if max(share, actual) > 0.93:
                raise RuntimeError("candidate pending before actual reserve headroom")
            self.ready = True
        return None

    def report(self):
        return {"initial_emergency": self.initial, "request": self.request,
                "samples": list(self.samples), "actual_pending_with_headroom": self.ready}


def leader_handoff_witness(restarts, timeline):
    """A real controlled leader exit followed by an observed alternate leader."""
    for restart in restarts:
        if restart.get("code") != 75 or restart.get("was_leader") is not True:
            continue
        for row in timeline:
            if (row["t"] > restart["t"]
                    and row["leader"] not in (None, restart["node"])):
                return {"node": restart["node"], "exit_t": restart["t"],
                        "alternate_leader": row["leader"], "observed_t": row["t"]}
    return None


def identity(pid):
    try:
        # /proc stat field22; split after comm because its name may contain spaces.
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
    except (FileNotFoundError, ProcessLookupError, IndexError):
        return None


def stopped(pid):
    try:
        return any(line.startswith("State:") and line.split()[1] in ("T", "t")
                   for line in Path(f"/proc/{pid}/status").read_text().splitlines())
    except (FileNotFoundError, ProcessLookupError):
        return False


def announced_candidate(node, driven, share, threshold, reading, due_path="threshold_98"):
    """The sampled owned node itself crossed pressure and announced a restart."""
    if node not in driven or share < threshold or not isinstance(reading, dict):
        return False
    rss, limit = reading.get("rss"), reading.get("limit")
    if type(rss) is not int or type(limit) is not int or limit <= 0:
        return False
    if due_path == "emergency_30s":
        # Below direct 98%, pending can only be the product's actual 30-second
        # Emergency timer. Its hot_since survives readings down to the existing
        # 92% hysteresis floor, so a 949-permille reading is still a real due
        # candidate. The proof never fabricates that elapsed time.
        due = 920 * limit <= rss * 1000 < 980 * limit and node == min(driven)
    else:
        due = due_path == "threshold_98" and rss * 1000 >= limit * 980
    return (reading.get("pending") is True
            and reading.get("restarting") is False
            and reading.get("behind") is False
            and due)


def ballast_threshold(node, driven, paused):
    """Ramp the lowest candidate alone to Emergency; peers only after SIGSTOP."""
    if node == min(driven):
        return 0.0 if paused else 0.95
    return 0.983 if paused else 0.0


def emergency_ballast_needed(share, step_share, reading):
    """Target the product's 95% reading, reserving the strict below-98% bound."""
    if share + step_share >= 0.98:
        return False
    if not isinstance(reading, dict):
        return share < 0.95
    rss, limit = reading.get("rss"), reading.get("limit")
    if type(rss) is not int or type(limit) is not int or limit <= 0:
        return share < 0.95
    return (rss > 0 and reading.get("pending") is False
            and reading.get("behind") is False
            and reading.get("restarting") is False
            and rss * 1000 < 950 * limit)


def live_leader(nodes, paused_target, read_stats):
    """Never spend a timeout probing the PID this proof intentionally stopped."""
    for node in nodes:
        if node == paused_target:
            continue
        reading = read_stats(node)
        if reading and reading.get("leader") is not None:
            return reading["leader"]
    return None


def restart_exit_permille(log):
    """Read the actual product restart's own memory reading."""
    for line in reversed(log.splitlines()):
        # Tracing styles field names, separators and values independently in CI.
        line = re.sub(r"\x1b\[[0-9;]*m", "", line)
        if "out of memory: restarting before the kernel kills this node" not in line:
            continue
        match = re.search(r"\bpermille=(\d+)\b", line)
        if match:
            value = int(match[1])
            return value
    return None


def emergency_exit_permille(log):
    value = restart_exit_permille(log)
    return value if value is not None and 920 <= value < 980 else None


def normal_ballast_threshold(node, driven, recovered):
    """Reserve handoff headroom until the first actual restart has caught up."""
    return 0.983 if node == driven[0] or driven[0] in recovered else 0.90


def recovery_headroom_ready(share, reading):
    if not isinstance(reading, dict) or not 0.92 <= share <= 0.96:
        return False
    rss, limit = reading.get("rss"), reading.get("limit")
    return (type(rss) is int and type(limit) is int and limit > 0
            and 920 * limit <= rss * 1000 <= 960 * limit
            and reading.get("pending") is True
            and reading.get("restarting") is False
            and reading.get("behind") is False)


def recover_before_new_exits(down, leader, read_stats, read_pressure):
    """Settle every previous restart before classifying this sample's exits."""
    recovered = {}
    for node in tuple(down):
        state = read_stats(node)
        leader_state = read_stats(leader) if leader and leader != node else None
        if state and state.get("leader") is not None and (
                state.get("leader") == node
                or (leader_state and state.get("applied", 0) + 100 >= leader_state.get("applied", 0))):
            pressure = read_pressure(node)
            if (not isinstance(pressure, dict) or type(pressure.get("rss")) is not int
                    or pressure["rss"] <= 0 or pressure.get("behind") is not False
                    or pressure.get("restarting") is not False):
                continue
            recovered[node] = {"down_since": down.pop(node),
                               "leader": state["leader"], "applied": state.get("applied", 0),
                               "observed_leader_applied": leader_state.get("applied", 0) if leader_state else None,
                               "pressure": {key: pressure.get(key) for key in (
                                   "rss", "limit", "pending", "restarting", "behind")},
                               "observed_monotonic": time.monotonic()}
    return recovered


def resident_bytes(pid):
    try:
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith("VmRSS:"):
                return int(line.split()[1]) * 1024
    except (FileNotFoundError, ProcessLookupError):
        pass
    return None


class StallGuard:
    def __init__(self, seconds, pids, target, driven, pressure_threshold, announcement, candidate_share,
                 candidate_threshold=None, due_path="threshold_98", phase=None, before_resume=None):
        candidate_threshold = pressure_threshold if candidate_threshold is None else candidate_threshold
        if (seconds < 65 or any(not pid for pid in pids.values())
                or not announced_candidate(target, driven, candidate_share, candidate_threshold, announcement, due_path)):
            raise ValueError("stall requires >=65 seconds and this owned node's announced pressure restart")
        self.seconds, self.pids, self.target = seconds, dict(pids), target
        self.driven, self.threshold = set(driven), pressure_threshold
        self.announcement = dict(announcement)
        self.candidate_share = candidate_share
        self.due_path, self.phase = due_path, dict(phase or {})
        self.before_resume, self.recovery_headroom = before_resume, None
        self.resume_observation = None
        self.target_identity = identity(self.pids[target])
        if self.target_identity is None:
            raise RuntimeError("stall target has no live owned process identity")
        self.active = False
        self.started = self.finished = self.pressured = None
        self.pressure_seconds = 0.0
        self.violations = []
        atexit.register(self.resume)

    def pause(self):
        if identity(self.pids[self.target]) != self.target_identity:
            raise RuntimeError("owned candidate identity changed before SIGSTOP")
        os.kill(self.pids[self.target], signal.SIGSTOP)
        self.active = True
        self.started = time.monotonic()
        deadline = self.started + 2
        while not stopped(self.pids[self.target]):
            if time.monotonic() >= deadline:
                raise RuntimeError("owned candidate did not enter SIGSTOP")
            time.sleep(0.02)

    def poll(self, observations, shares):
        if not self.active:
            return
        for node, original in self.pids.items():
            pid, code = observations.get(node, (None, None))
            if pid != original or code is not None:
                self.violations.append({"node": node, "pid_changed": pid != original, "exit": code})
        if not stopped(self.pids[self.target]):
            self.violations.append({"node": self.target, "reason": "stopped process resumed or vanished early"})
        now = time.monotonic()
        # Hold for the requested interval with another actual restart candidate
        # at the script's existing98.3% pressure point, not just an idle pause.
        pressured = any(shares.get(node, 0) >= self.threshold for node in self.driven if node != self.target)
        if pressured:
            if self.pressured is None:
                self.pressured = now
            self.pressure_seconds = now - self.pressured
        else:
            self.pressured = None
            self.pressure_seconds = 0.0
        if self.violations:
            self.resume()
        elif self.pressure_seconds >= self.seconds:
            # End the full pressure interval before removing synthetic ballast.
            # Real catch-up allocations must not collide with a fixture that
            # artificially pins its peer at98.3% after the asserted fault ends.
            if self.before_resume is not None:
                try:
                    self.recovery_headroom = self.before_resume()
                except BaseException:
                    self.violations.append({"reason": "recovery headroom preparation failed"})
                    raise
            self.resume()

    def resume(self):
        if not self.active:
            return
        pid = self.pids[self.target]
        if identity(pid) == self.target_identity:
            try:
                os.kill(pid, signal.SIGCONT)
                self.resume_observation = {"pid": pid, "process_identity": identity(pid),
                                           "rss_bytes": resident_bytes(pid)}
            except ProcessLookupError:
                self.violations.append({"node": self.target, "reason": "owned process exited before resume"})
        else:
            self.violations.append({"node": self.target, "reason": "owned process identity changed"})
        self.finished = time.monotonic()
        self.active = False

    def report(self):
        paused = (self.finished or time.monotonic()) - self.started if self.started is not None else 0
        return {"ok": self.finished is not None and not self.violations and self.pressure_seconds >= self.seconds,
            "requested_seconds": self.seconds, "paused_seconds": round(paused, 3),
            "other_candidate_pressured_seconds": round(self.pressure_seconds, 3),
            "node": self.target, "pid": self.pids[self.target], "owned_pids": self.pids,
            "announced_reading": self.announcement, "candidate_share_before_pause": self.candidate_share,
            "process_identity": self.target_identity, "due_path": self.due_path,
            "emergency_phase": self.phase, "resume_observation": self.resume_observation,
            "recovery_headroom": self.recovery_headroom,
            "violations": self.violations}
