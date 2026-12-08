"""Owned-PID pause/resume evidence for the optional memory restart proof."""
import atexit
import os
from pathlib import Path
import signal
import time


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


class StallGuard:
    def __init__(self, seconds, pids, target, driven, pressure_threshold):
        if seconds < 65 or target != min(driven) or any(not pid for pid in pids.values()):
            raise ValueError("stall requires >=65 seconds and the lowest owned pressure candidate")
        self.seconds, self.pids, self.target = seconds, dict(pids), target
        self.driven, self.threshold = set(driven), pressure_threshold
        self.target_identity = identity(self.pids[target])
        if self.target_identity is None:
            raise RuntimeError("stall target has no live owned process identity")
        self.active = False
        self.started = self.finished = self.pressured = None
        self.pressure_seconds = 0.0
        self.violations = []
        atexit.register(self.resume)

    def pause(self):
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
        if self.violations or self.pressure_seconds >= self.seconds:
            self.resume()

    def resume(self):
        if not self.active:
            return
        pid = self.pids[self.target]
        if identity(pid) == self.target_identity:
            try:
                os.kill(pid, signal.SIGCONT)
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
            "violations": self.violations}
