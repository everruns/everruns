#!/usr/bin/env python3
"""Nodes at 98% of their memory limit restart themselves, one replica at a
time, leadership moves, and no turn is lost (75k verifier point U13).

  prove_memory_restart.py [--sessions 1000] [--limit-mb 4096] [--seed-per-shard 0]

1. One shard (3 nodes, 2 executors), each node with `--limit-mb` as its
   memory limit, runs `--sessions` `worker` sessions through `--turns`
   turns, with the work tool's ledger.
2. Under that load the leader is driven to 98.3%; its driven follower keeps
   an RSS target of 90% during leadership handoff and catch-up. Only after the
   leader's actual controlled exit and the existing caught-up observation does
   the follower ramp to 98.3%. Both exits must log their actual reading at least
   98%. The test node's synthetic ballast (`AGENTD_BALLAST_DIR`, testnode.rs)
   changes a step at a time; production thresholds are unchanged.
3. A node that exits with 75 is started again from its disk, as
   Kubernetes does. A node whose resident set passes its limit is killed
   and counted, as the kernel would (`shard_soak.py` does the same).
The optional stall scenario exercises the separate existing 95% + 30-second
Emergency restart path for the lowest driven candidate. It ramps that candidate
alone to a real 95% product reading, then releases synthetic ballast toward 92.5%
while retaining the existing 92% hysteresis floor. The same process must actually
announce pending with both readings at most 93% before SIGSTOP.
Only then does the peer ramp to 98.3%, staying there for at least 65 seconds
before SIGCONT. Without --stall-s, both serial restarts use the direct 98% path.

4. When the load is done, `agentd-drive check` with the ledger: each
   message completed once, sequences dense.

Pass: both driven nodes restarted themselves, never two at once (the
restart is exclusive across replicas, codex review 2026-11-24); the leader
was one of them and another node led after it; no out-of-memory kill, no
crash, no load error, and the check holds. Writes .shard/memory_restart.json.

Linux only (the proof reads /proc). Build first:
  cargo build --release -p everruns-agentd-testkit --bins
"""
import argparse, json, math, os, shutil, signal, subprocess, sys, threading, time, urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import fleet  # noqa: E402
from memory_restart_stall import OwnedNodeProcesses, recover_before_new_exits, normal_ballast_threshold, restart_exit_permille, leader_handoff_witness

DRIVE = os.environ.get("AGENTD_DRIVE_BIN", os.path.join(
    ROOT, os.environ.get("AGENTD_BIN_DIR", os.path.join("target", "release")), "agentd-drive"))
RESTART_EXIT = 75  # memwatch::RESTART_EXIT
NODES = (1, 2, 3)

p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument("--sessions", type=int, default=1000)
p.add_argument("--protocol-version", type=int, help="proof protocol (default: common supported maximum); 1 is the legacy control")
p.add_argument("--turns", type=int, default=6)
p.add_argument("--think", type=float, default=5.0)
p.add_argument("--limit-mb", type=int, default=4096, help="each node's memory limit")
p.add_argument("--warm-s", type=int, default=20, help="load before the pressure starts")
# Decision: a quarter of a percent a step (half a second), up to 98.3%. At
# one percent a step the ballast outran the restart: a due restart waits
# its announcement (3 s, `pressure::ANNOUNCE`) and the node passed its
# limit first. Real growth near the limit is slower: from 95% a shard
# starts no turns.
p.add_argument("--step-share", type=float, default=0.0025, help="ballast added per step, share of the limit")
p.add_argument("--stall-s", type=int, default=0, help="SIGSTOP the lowest Emergency candidate; require another at 98.3%% for at least 65 seconds")
p.add_argument("--out", help="fresh private fleet directory (default: existing .shard behavior)")
p.add_argument("--base-port", type=int, default=7100)
p.add_argument("--max-s", type=int, default=900, help="give up waiting for both restarts after this")
p.add_argument("--seed-per-shard", type=int, default=0, help="sessions the shard holds before the fault (the verifier: goal density)")
a = p.parse_args()
if a.stall_s and a.stall_s < 65:
    p.error("--stall-s must be zero or at least 65")
if a.out:
    fleet.STATE = os.path.abspath(a.out)
    os.makedirs(fleet.STATE, mode=0o700, exist_ok=False)
    fleet.TOPO = os.path.join(fleet.STATE, "topology.json")
    fleet.EXTRA = os.path.join(fleet.STATE, "extra.json")
if a.stall_s:
    from memory_restart_stall import EmergencyReserve, StallGuard, announced_candidate, ballast_threshold, emergency_ballast_needed, emergency_exit_permille, identity, live_leader, recovery_headroom_ready


def interrupted(signum, _frame):
    raise SystemExit(f"memory restart proof interrupted by signal {signum}")


signal.signal(signal.SIGTERM, interrupted)
signal.signal(signal.SIGINT, interrupted)
if not os.path.exists("/proc/self/status"):
    sys.exit("needs Linux (/proc): run it in a container on other systems")


def rss_mb(pid):
    try:
        with open(f"/proc/{pid}/status") as f:
            for line in f:
                if line.startswith("VmRSS:"):
                    return int(line.split()[1]) / 1024
    except (FileNotFoundError, ProcessLookupError):
        pass
    return 0.0


def pid_of(n):
    try:
        with open(fleet.pidfile(0, n)) as f:
            return int(f.read())
    except (FileNotFoundError, ValueError):
        return None


def exited(pid):
    """Poll the retained owned child; never infer an exit code from its log."""
    return node_processes.exited(pid)


def stats(n):
    try:
        return fleet.stats(0, n, timeout=1.0)
    except Exception:
        return None


def pressure_reading(n):
    try:
        with urllib.request.urlopen(f"http://{fleet.addr(0, n)}/shard/pressure", timeout=0.5) as response:
            return json.load(response)
    except Exception:
        return None


if not a.out:
    subprocess.run([sys.executable, os.path.join(ROOT, "scripts/agentd/fleet.py"), "down"])
    time.sleep(0.5)
    shutil.rmtree(fleet.STATE, ignore_errors=True)
    os.makedirs(fleet.STATE)
ledger = os.path.join(fleet.STATE, "ledger.txt")
ballast_dir = os.path.join(fleet.STATE, "ballast")
os.makedirs(ballast_dir)
os.environ.update({
    "AGENTD_LEDGER": ledger, "AGENTD_WORK_MS": "50",
    "AGENTD_MEMORY_LIMIT_MB": str(a.limit_mb),
    "AGENTD_BALLAST_DIR": ballast_dir,
})
os.environ.setdefault("AGENTD_MEMORY_BUDGET_MB", str(a.limit_mb // 2))
def stop_process(process):
    if process is not None and process.poll() is None:
        process.kill()


def reap_process(process):
    if process is not None:
        process.wait(timeout=10)


def stop_owned_fleet():
    # Record identities BEFORE fleet.down removes its PID files. Finish its
    # graceful request with SIGKILL/reap for any owned process still present.
    from memory_restart_stall import identity
    owned = []
    pids = os.path.join(fleet.STATE, "pids")
    if os.path.isdir(pids):
        for name in os.listdir(pids):
            if not name.endswith(".pid"):
                continue
            try:
                with open(os.path.join(pids, name)) as source:
                    pid = int(source.read())
                token = identity(pid)
                if token is not None:
                    owned.append((pid, token))
            except (FileNotFoundError, ValueError):
                pass
    fleet.down()
    for pid, token in owned:
        if identity(pid) == token:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
    for pid, _token in owned:
        deadline = time.monotonic() + 5
        while True:
            try:
                done, _status = os.waitpid(pid, os.WNOHANG)
            except ChildProcessError:
                break
            if done:
                break
            if time.monotonic() >= deadline:
                raise RuntimeError("owned fleet process did not exit after SIGKILL")
            time.sleep(0.05)


def run():
    drive = reader = checker = stall = None
    try:
        fleet.up(1, len(NODES), a.base_port, 2)
        fleet.wait_ready()
        protocol = fleet.finalize_protocol(a.protocol_version)
        seeded = fleet.seed(a.seed_per_shard)
        gws = [f"http://{fleet.addr(0, n)}" for n in NODES]
        sf = os.path.join(fleet.STATE, "sessions.txt")

        drive = subprocess.Popen(
            [DRIVE, "load", "--gateways", ",".join(gws), "--agent", "worker",
             "--sessions", str(a.sessions), "--turns", str(a.turns), "--think", str(a.think),
             "--concurrency", str(a.sessions), "--sessions-file", sf, "--persistent"],
            stdout=subprocess.PIPE, stderr=open(os.path.join(fleet.STATE, "drive.log"), "w"), text=True)
        report, reader_errors = {}, []
        def read_report():
            try:
                report.update(json.loads(drive.stdout.read() or "{}"))
            except Exception as error:
                reader_errors.append(type(error).__name__)
        reader = threading.Thread(target=read_report, daemon=True)
        reader.start()
        t0 = time.time()
        time.sleep(a.warm_s)

        first_leader = fleet.leader(0)
        driven = [first_leader, next(n for n in NODES if n != first_leader)]
        print(json.dumps({"t": round(time.time() - t0), "leader": first_leader, "driving": driven}), flush=True)
        ballast = {n: 0 for n in driven}
        pressing = set(driven)
        restarts, crashes, ooms = [], [], []
        down = {}        # node -> t it went down; cleared once it answers and caught up
        intervals = []   # (node, down t, back t)
        recovered_once = set()
        overlap = 0
        leader = first_leader
        # When each node last led: a leader restarting for memory hands leadership
        # over first (#5668), so at its exit it no longer leads. It counts as the
        # leader if it led within LED_WITHIN_S of exiting. In the explicit stall case
        # the first leader may have handed over when SIGSTOP began >65s earlier;
        # keep that observed leader identity for its later controlled restart.
        LED_WITHIN_S = 15
        led_at = {first_leader: 0.0}
        peak_share = {n: 0.0 for n in NODES}
        timeline = []
        step = max(1, int(a.limit_mb * a.step_share))
        deadline = time.time() + a.max_s
        stall = None
        phase_started = time.monotonic()
        emergency_reserve = EmergencyReserve() if a.stall_s else None

        def prepare_recovery_headroom():
            # The required65 seconds at98.3% has completed, with every original
            # PID unchanged. Lower only the synthetic peer ballast to95% before
            # SIGCONT; the real expired Emergency timer remains due above92%.
            # Otherwise catch-up itself can push a static98.3% fixture over512MiB.
            evidence = []
            for node in driven:
                if node == stall.target:
                    continue
                pid = pid_of(node)
                token = identity(pid)
                if pid != stall.pids[node] or token is None:
                    raise RuntimeError("pressure peer changed before recovery headroom")
                before = rss_mb(pid)
                previous = ballast[node]
                release = max(0, math.ceil(before - a.limit_mb * 0.95))
                ballast[node] = max(0, previous - release)
                with open(os.path.join(ballast_dir, str(pid)), "w") as request:
                    request.write(str(ballast[node]))
                pressing.discard(node)  # Do not ramp it again during catch-up.
                deadline = time.monotonic() + 20
                while True:
                    if pid_of(node) != pid or identity(pid) != token:
                        raise RuntimeError("pressure peer identity changed during recovery headroom")
                    rss = rss_mb(pid)
                    try:
                        with urllib.request.urlopen(f"http://{fleet.addr(0, node)}/shard/pressure", timeout=0.5) as response:
                            reading = json.load(response)
                    except Exception:
                        reading = None
                    if recovery_headroom_ready(rss / a.limit_mb, reading):
                        break
                    if time.monotonic() >= deadline:
                        raise RuntimeError("pressure peer did not retain due Emergency restart with recovery headroom")
                    time.sleep(0.1)
                evidence.append({"node": node, "pid": pid, "process_identity": token,
                                 "ballast_before_mb": previous, "ballast_after_mb": ballast[node],
                                 "rss_before_mb": before, "rss_after_mb": rss, "reading": reading})
            return evidence

        try:
            while time.time() < deadline:
                t = round(time.time() - t0, 1)
                lead = (live_leader(NODES, stall.target, stats)
                        if stall and stall.active else fleet.leader(0))
                if lead is not None:
                    leader = lead
                    led_at[lead] = t
                row = {"t": t, "leader": lead, "nodes": {}}
                # A higher-id node can already be back when a lower-id node's
                # exit is sampled. Resolve all previous recoveries first, using
                # the unchanged leader/applied predicate, rather than counting
                # overlap against an id-order-dependent stale `down` entry.
                recovered = recover_before_new_exits(down, leader, stats, pressure_reading)
                row["recovery_readiness_before_new_exits"] = recovered
                for node, view in recovered.items():
                    intervals.append((node, view["down_since"], t))
                    if any(r["node"] == node for r in restarts):
                        recovered_once.add(node)
                    print(f"t={t}: node {node} back and caught up", flush=True)
                observations, shares = {}, {}
                for n in NODES:
                    if n in down:
                        observations[n] = (pid_of(n), None)
                        continue
                    pid = pid_of(n)
                    code = exited(pid) if pid else -1
                    observations[n] = (pid, code)
                    if code is not None:
                        controlled = code == RESTART_EXIT
                        with open(os.path.join(fleet.STATE, "logs", f"c0n{n}.log"), errors="replace") as log:
                            exit_permille = restart_exit_permille(log.read())
                        if any(m for m in down if m != n):
                            overlap += 1
                        (restarts if controlled else crashes).append(
                            {"t": t, "node": n, "was_leader": t - led_at.get(n, -1e9) <= LED_WITHIN_S or (bool(a.stall_s) and n == first_leader), "code": code,
                             "exit_observed_monotonic": time.monotonic(), "restart_permille": exit_permille})
                        print(f"t={t}: node {n} exited ({code}{', controlled' if controlled else ''}); starting it again", flush=True)
                        down[n] = t
                        pressing.discard(n)  # its new process holds no ballast
                        time.sleep(1)
                        fleet.start(0, n)
                        continue
                    rss = rss_mb(pid)
                    share = rss / a.limit_mb
                    shares[n] = share
                    peak_share[n] = max(peak_share[n], share)
                    row["nodes"][n] = {"rss_mb": round(rss), "rss_bytes": int(rss * (1 << 20)), "ballast_mb": ballast.get(n, 0) if n in pressing else 0}
                    if rss > a.limit_mb:
                        # What the kubelet does to a container past its limit.
                        fleet.kill(0, n)
                        ooms.append({"t": t, "node": n, "rss_mb": round(rss)})
                        print(f"t={t}: node {n} out of memory at {round(rss)} MB", flush=True)
                        down[n] = t
                        pressing.discard(n)
                        fleet.start(0, n)
                        continue
                    announcement = None
                    if a.stall_s and stall is None and n == min(driven) and (share >= 0.92 or emergency_reserve.initial is not None) and not down:
                        # Separate existing restart paths: normal runs still use 98%;
                        # the stall uses 95% plus the product's 30-second timer, leaving
                        # catch-up headroom after SIGCONT. Peers ramp only once paused.
                        try:
                            with urllib.request.urlopen(f"http://{fleet.addr(0, n)}/shard/pressure", timeout=0.5) as response:
                                announcement = json.load(response)
                        except Exception:
                            announcement = None
                        row["nodes"][n]["pressure"] = announcement
                        requested = emergency_reserve.observe(pid, identity(pid), share, announcement,
                                                              ballast[n], a.limit_mb, time.monotonic())
                        if requested is not None:
                            ballast[n] = requested
                            with open(os.path.join(ballast_dir, str(pid)), "w") as request:
                                request.write(str(requested))
                        row["nodes"][n]["candidate_reserve"] = emergency_reserve.report()
                        if (emergency_reserve.ready and peak_share[n] < 0.98
                                and announced_candidate(n, driven, share, 0.92, announcement, "emergency_30s")):
                            now = time.monotonic()
                            phase = {"phase_seconds": now - phase_started,
                                     "since_first_emergency_observation_seconds": now - emergency_reserve.initial["t_monotonic"],
                                     "timer_authority": "node pending below 98%", "target": min(driven),
                                     "ballast_target_share": 0.95, "emergency_hysteresis_clear_share": 0.92,
                                     "peak_observed_candidate_share": peak_share[n],
                                     "candidate_reserve": emergency_reserve.report()}
                            stall = StallGuard(a.stall_s, {node: pid_of(node) for node in NODES}, n, driven, 0.983, announcement, share,
                                               candidate_threshold=0.92, due_path="emergency_30s", phase=phase,
                                               before_resume=prepare_recovery_headroom)
                            stall.pause()
                            print(f"t={t}: SIGSTOP owned Emergency-timer candidate {stall.target} pid {stall.pids[stall.target]}", flush=True)
                    threshold = (ballast_threshold(n, driven, stall is not None) if a.stall_s
                                 else normal_ballast_threshold(n, driven, recovered_once))
                    ramp = share < threshold
                    if a.stall_s and stall is None and n == min(driven):
                        # VmRSS may round above95% while the product's whole-MiB
                        # sample is below950permille. Stop on actual feedback.
                        ramp = (emergency_reserve.initial is None
                                and emergency_ballast_needed(share, step / a.limit_mb, announcement))
                    if n in pressing and ramp and not (stall and stall.active and n == stall.target):
                        ballast[n] += step
                        with open(os.path.join(ballast_dir, str(pid)), "w") as f:
                            f.write(str(ballast[n]))
                if stall:
                    was_paused = stall.active
                    stall.poll(observations, shares)
                    row["stall"] = stall.report()
                    if was_paused and not stall.active:
                        print(f"t={t}: SIGCONT owned candidate {stall.target}; stall proof {row['stall']['ok']}", flush=True)
                timeline.append(row)
                if not pressing and not down and len(restarts) + len(crashes) + len(ooms) >= len(driven):
                    break
                time.sleep(0.5)
        finally:
            if stall:
                stall.resume()
                with open(os.path.join(fleet.STATE, "stall_guard.json"), "w") as evidence:
                    json.dump(stall.report(), evidence, indent=1)

        # The remaining qualification budget also bounds a driver that outlives the
        # pressure loop. Timeout raises into the same outer cleanup as SIGTERM.
        drive.wait(timeout=max(1, deadline - time.time()))
        reader.join(timeout=10)
        if reader.is_alive() or reader_errors:
            raise RuntimeError("memory restart load report did not finish cleanly")
        checker = subprocess.Popen([DRIVE, "check", "--gateways", ",".join(gws), "--sessions-file", sf,
                              "--turns", str(a.turns), "--ledger", ledger], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        check_stdout, check_stderr = checker.communicate(timeout=120)
        check = json.loads(check_stdout) if check_stdout.strip() else {"ok": False, "err": check_stderr[-2000:]}
        last_leader = fleet.leader(0)

        restarted = {r["node"] for r in restarts}
        leader_restarted = any(r["was_leader"] for r in restarts)
        # Any real controlled leader exit can witness the existential handoff
        # contract; require an alternate leader sampled strictly after that exit.
        handoff_witness = leader_handoff_witness(restarts, timeline)
        handed_over = handoff_witness is not None
        res = {
            "scenario": "emergency-stall" if a.stall_s else "threshold-98",
            "protocol_version": protocol["protocol_version"],
            "protocol_before_load": protocol["replicas"],
            "protocol_after_restarts": fleet.protocol_reports(protocol["protocol_version"]),
            "sessions_per_shard": seeded,
            "sessions": a.sessions, "limit_mb": a.limit_mb,
            "first_leader": first_leader, "last_leader": last_leader, "driven": driven,
            "restarts": restarts, "crashes": crashes, "oom_kills": ooms,
            "overlapping_restarts": overlap, "leader_handed_over": handed_over,
            "leader_handoff_witness": handoff_witness,
            "down_s": [{"node": n, "s": round(b - d, 1)} for n, d, b in intervals],
            "peak_share_of_limit": {n: round(v, 3) for n, v in peak_share.items()},
            "load": {k: report.get(k) for k in ("sessions", "turns_completed", "errors", "stalled")},
            "check": {k: check.get(k) for k in ("ok", "failed_sessions", "totals", "failures", "err")},
            "wall_s": round(time.time() - t0),
        }
        if a.stall_s:
            res["stall"] = stall.report() if stall else {"ok": False, "reason": "no pressure candidate was paused"}
            if stall:
                with open(os.path.join(fleet.STATE, "logs", f"c0n{stall.target}.log"), errors="replace") as log:
                    exit_permille = emergency_exit_permille(log.read())
                res["stall"]["emergency_exit_permille"] = exit_permille
                # The actual controlled restart's own reading rules out stale
                # pending from a direct98% crossing before SIGSTOP.
                res["stall"]["ok"] &= exit_permille is not None
        res["ok"] = (set(driven) <= restarted and overlap == 0 and leader_restarted and handed_over
                     and not crashes and not ooms and bool(check.get("ok"))
                     and (report.get("errors") or 0) == 0 and (not a.stall_s or res["stall"]["ok"])
                     and (bool(a.stall_s) or all(r["restart_permille"] is not None
                                               and r["restart_permille"] >= 980 for r in restarts)))
        res["errors"] = report.get("errors") or 0
        json.dump({**res, "timeline": timeline}, open(os.path.join(fleet.STATE, "memory_restart.json"), "w"), indent=1)
        print(json.dumps(res, indent=1))
        sys.exit(0 if res["ok"] else 1)
    finally:
        # Python joins non-daemon threads before atexit, so cleanup must run
        # during exception/SystemExit unwinding while we still own the reader.
        try:
            if stall:
                stall.resume()
        finally:
            # Signal every owned child before waiting for any one child/thread.
            try:
                stop_process(checker)
            finally:
                try:
                    stop_process(drive)
                finally:
                    try:
                        stop_owned_fleet()
                    finally:
                        try:
                            reap_process(checker)
                        finally:
                            try:
                                reap_process(drive)
                            finally:
                                if reader is not None:
                                    reader.join(timeout=10)
                                    if reader.is_alive():
                                        raise RuntimeError("owned load reader did not stop after its driver was killed")


with OwnedNodeProcesses() as node_processes:
    run()
