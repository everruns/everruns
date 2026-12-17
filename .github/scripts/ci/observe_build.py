#!/usr/bin/env python3
"""Observe a Linux build without changing its arguments, output, or exit status.

Only descendant process names and validated crate labels are logged, never full
arguments or environment. RSS is a process sum; sampled CPU is a lower bound,
not an exact per-crate accounting or evidence of a particular LTO pass.
TEMP-MEASURE
"""
import argparse
import ctypes
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import time


def emit(value):
    print('build-observer ' + json.dumps(value, sort_keys=True), flush=True)


class Progress:
    def __init__(self, interval):
        self.interval = interval
        self.started = time.monotonic()
        self.previous = None
        self.next_sample = self.started
        self.cpu = {}
        self.ticks = os.sysconf('SC_CLK_TCK')
        self.pages = os.sysconf('SC_PAGE_SIZE')

    def __call__(self, force=False):
        now = time.monotonic()
        if not force and now < self.next_sample:
            return
        table = {}
        for directory in Path('/proc').iterdir():
            if not directory.name.isdigit():
                continue
            try:
                stat = (directory / 'stat').read_text()
                fields = stat.rsplit(')', 1)[1].split()
                table[int(directory.name)] = (directory, stat[stat.index('(') + 1:stat.rindex(')')], fields)
            except (OSError, ValueError, IndexError):
                continue
        owned = {os.getpid()}
        while True:
            found = {pid for pid, (_, _, fields) in table.items() if int(fields[1]) in owned}
            if found <= owned:
                break
            owned |= found
        rows = []
        for pid in sorted(owned - {os.getpid()}):
            if pid not in table:
                continue
            directory, name, fields = table[pid]
            seconds = (int(fields[11]) + int(fields[12])) / self.ticks
            key = (pid, fields[19])
            self.cpu[key] = max(seconds, self.cpu.get(key, 0))
            row = {'pid': pid, 'name': name[:80], 'state': fields[0],
                   'cpu_seconds': round(seconds, 2),
                   'rss_bytes': max(0, int(fields[21])) * self.pages,
                   'phase': 'compiler' if name == 'rustc' else
                            'linker' if name in ('ld', 'ld.lld', 'rust-lld', 'lld') else
                            'build-driver' if name == 'cargo' else 'child'}
            if name == 'rustc':
                try:
                    arguments = (directory / 'cmdline').read_bytes().decode(errors='replace').split('\0')
                    for flag, label in [('--crate-name', 'crate'), ('--crate-type', 'crate_type')]:
                        for index, argument in enumerate(arguments[:-1]):
                            if argument == flag and re.fullmatch(r'[A-Za-z0-9_,\-]{1,80}', arguments[index + 1]):
                                row[label] = arguments[index + 1]
                except OSError:
                    pass
            rows.append(row)
        total = sum(self.cpu.values())
        value = {'phase': 'progress', 'elapsed_seconds': round(now - self.started, 2),
                 'sampled_cpu_seconds': round(total, 2), 'rss_bytes': sum(row['rss_bytes'] for row in rows),
                 'process_count': len(rows),
                 'processes': sorted(rows, key=lambda row: row['rss_bytes'], reverse=True)[:8]}
        if self.previous is not None:
            value['sampled_cpu_delta_seconds'] = round(total - self.previous, 2)
        emit(value)
        self.previous = total
        self.next_sample = now + self.interval


def run_owned_cargo(command, *, cwd, env, stdout, stderr, receipt=None,
                    term_timeout=20, kill_timeout=10, poll_interval=0.05, observer=None):
    """Own an isolated child tree, including orphaned or detached grandchildren."""
    signals = (signal.SIGINT, signal.SIGTERM)
    own = os.getpid()
    children_path = Path(f'/proc/{own}/task/{own}/children')

    def children():
        try:
            return [int(value) for value in children_path.read_text().split()]
        except FileNotFoundError:
            # Some managed /proc mounts omit task/*/children. Membership is
            # still checked by waitid(P_PIDFD) before any signal is sent.
            found = []
            for folder in Path('/proc').iterdir():
                if not folder.name.isdigit():
                    continue
                try:
                    fields = (folder / 'stat').read_text().rsplit(')', 1)[1].split()
                    if int(fields[1]) == own:
                        found.append(int(folder.name))
                except (OSError, ValueError, IndexError):
                    pass
            return found

    def has_children():
        # The kernel, not a possibly restricted /proc view, proves quiescence.
        try:
            os.waitid(os.P_ALL, 0, os.WEXITED | os.WNOHANG | os.WNOWAIT)
        except ChildProcessError:
            return False
        return True

    if has_children():
        raise RuntimeError('isolated build observer already has children; preserve them')
    if not all(hasattr(os, name) for name in ('pidfd_open', 'P_PIDFD')):
        raise RuntimeError('Linux pidfd child ownership is required')
    probe = os.pidfd_open(own)
    try:
        signal.pidfd_send_signal(probe, 0)
    finally:
        os.close(probe)
    if ctypes.CDLL(None, use_errno=True).prctl(36, 1, 0, 0, 0) != 0:
        raise OSError(ctypes.get_errno(), 'cannot enable child subreaper')

    cancelled = []
    observed = []
    sent = []
    members = {}
    receipt_errors = []
    process = None
    completed_code = None
    cleanup = None

    def cancel(number, _frame):
        # Recording instead of raising also protects the start of finally.
        if not cancelled:
            cancelled.append(number)

    def emit(value):
        if receipt is not None:
            try:
                receipt(value)
            except Exception as error:
                # A full evidence filesystem must not prevent owned cleanup.
                receipt_errors.append(type(error).__name__)

    def discover():
        for pid in children():
            if pid in members:
                continue
            try:
                fd = os.pidfd_open(pid)
            except ProcessLookupError:
                continue
            try:
                # A pidfd alone could name a reused PID. ECHILD rejects every
                # nonchild, and pidfd signalling never targets a reused PID.
                os.waitid(os.P_PIDFD, fd, os.WEXITED | os.WNOHANG | os.WNOWAIT)
            except (ChildProcessError, ProcessLookupError):
                os.close(fd)
                continue
            try:
                fields = (Path('/proc') / str(pid) / 'stat').read_text().rsplit(')', 1)[1].split()
                identity = {'pid': pid, 'start': fields[19], 'pgid': int(fields[2])}
            except (OSError, IndexError, ValueError):
                identity = {'pid': pid, 'start': None, 'pgid': None}
            members[pid] = dict(identity, fd=fd, phases=set(),
                                leader=process is not None and pid == process.pid and process.returncode is None)
            observed.append(identity)

    def reap():
        if process is not None:
            process.poll()  # Let Popen retain its own leader's return code.
        for pid, member in list(members.items()):
            try:
                if member['leader']:
                    gone = process.returncode is not None
                else:
                    gone = os.waitid(os.P_PIDFD, member['fd'], os.WEXITED | os.WNOHANG) is not None
            except ChildProcessError:
                gone = True
            if gone:
                os.close(member['fd'])
                del members[pid]

    def stop_children():
        for number, seconds in ((signal.SIGTERM, term_timeout), (signal.SIGKILL, kill_timeout)):
            deadline = time.monotonic() + seconds
            while True:
                reap()
                discover()
                for member in members.values():
                    if number not in member['phases']:
                        try:
                            signal.pidfd_send_signal(member['fd'], number)
                        except ProcessLookupError:
                            pass
                        member['phases'].add(number)
                        sent.append({'pid': member['pid'], 'start': member['start'], 'signal': number.name})
                reap()
                if not has_children() and not members:
                    return {'complete': True, 'survivors': []}
                if time.monotonic() >= deadline:
                    break
                time.sleep(min(poll_interval, max(0, deadline - time.monotonic())))
        reap()
        discover()
        return {'complete': not has_children() and not members,
                'survivors': [{k: m[k] for k in ('pid', 'start', 'pgid')} for m in members.values()],
                'unregistered_direct_children': [pid for pid in children() if pid not in members]}

    previous_handlers = {number: signal.getsignal(number) for number in signals}
    for number in signals:
        signal.signal(number, cancel)
    previous_mask = signal.pthread_sigmask(signal.SIG_BLOCK, signals)
    try:
        emit({'phase': 'spawn-protected', 'cleanup_complete': False, 'observed': []})
        if receipt_errors:
            raise RuntimeError('cannot persist pre-spawn build ownership marker')
        def child_signals():
            for number in signals:
                signal.signal(number, signal.SIG_DFL)
            signal.pthread_sigmask(signal.SIG_SETMASK, previous_mask)

        # Both spawn and assignment are inside finally protection while pending
        # cancellation is masked. The child does not inherit that temporary mask.
        process = subprocess.Popen(command, cwd=cwd, env=env, stdout=stdout, stderr=stderr,
                                   start_new_session=True, preexec_fn=child_signals)
        discover()
        emit({'phase': 'running', 'cleanup_complete': False,
              'leader_pid': process.pid, 'observed': observed})
        signal.pthread_sigmask(signal.SIG_SETMASK, previous_mask)
        while process.poll() is None and not cancelled:
            if observer is not None:
                observer()
            try:
                process.wait(timeout=poll_interval)
            except subprocess.TimeoutExpired:
                pass
        if observer is not None:
            observer(force=True)
        completed_code = process.returncode
    finally:
        for number in signals:
            signal.signal(number, signal.SIG_IGN)
        signal.pthread_sigmask(signal.SIG_SETMASK, previous_mask)
        try:
            cleanup = stop_children()
            if process is not None:
                completed_code = process.poll()
            cleanup.update(phase='complete' if cleanup['complete'] else 'blocked-owned-children',
                           cleanup_complete=cleanup['complete'],
                           leader_pid=process.pid if process is not None else None,
                           leader_returncode=completed_code, cancelled_signal=cancelled[0] if cancelled else None,
                           observed=observed, signals=sent, receipt_errors=receipt_errors,
                           term_timeout=term_timeout, kill_timeout=kill_timeout)
            emit(cleanup)
        finally:
            for member in members.values():
                os.close(member['fd'])
            for number, handler in previous_handlers.items():
                signal.signal(number, handler)
    if not cleanup['complete']:
        raise RuntimeError('owned build descendants survived bounded cleanup')
    if receipt_errors:
        raise RuntimeError('build process provenance could not be saved')
    if cancelled:
        raise SystemExit(128 + cancelled[0])
    return subprocess.CompletedProcess(command, completed_code)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--interval', type=float, default=60,
                        help='progress interval in seconds (default: 60)')
    parser.add_argument('command', nargs=argparse.REMAINDER)
    options = parser.parse_args()
    if not 0.01 <= options.interval <= 3600:
        parser.error('interval must be between 0.01 and 3600 seconds')
    command = options.command
    if command[:1] == ['--']:
        command = command[1:]
    if not command:
        parser.error('a build command is required')
    result = run_owned_cargo(command, cwd=None, env=None, stdout=None, stderr=None,
                             receipt=emit, observer=Progress(options.interval),
                             term_timeout=3, kill_timeout=2)
    # A signal-killed build remains a failed build, without signalling our parent.
    return result.returncode if result.returncode >= 0 else 128 - result.returncode


if __name__ == '__main__':
    raise SystemExit(main())
