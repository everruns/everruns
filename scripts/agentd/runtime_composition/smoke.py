#!/usr/bin/env python3
"""Owned executable smoke matrix. Real binaries are required for real evidence."""
import argparse
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import threading
import time
import urllib.error
import urllib.request

MAX_CATALOG_BYTES = 8 * 1024 * 1024
TOKEN = 'owned-smoke-controller-token-0123456789'
API_KEY = 'owned-smoke-api-key-0123456789'
MODEL_KEY = 'owned-smoke-model-key'
CATALOG_PATH = '/v1/injected/runtime-catalog'


def digest(path):
    with open(path, 'rb') as handle:
        return hashlib.file_digest(handle, 'sha256').hexdigest()


def port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def request(base, method, path, body=None, token=None, timeout=3):
    headers = {'Content-Type': 'application/json'}
    if token is not None:
        headers['Authorization'] = 'Bearer ' + token
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(base + path, data=data, headers=headers, method=method)
    # Never use a caller's ambient proxy for local fixture traffic.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        response = opener.open(req, timeout=timeout)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        raw = response.read(2 * 1024 * 1024 + 1)
        if len(raw) > 2 * 1024 * 1024:
            raise AssertionError('smoke response exceeds harness bound')
        try:
            value = json.loads(raw)
        except (ValueError, UnicodeDecodeError):
            value = raw.decode(errors='replace')
        return response.status, value


def checked(base, method, path, body=None, token=None, expected=200, timeout=3):
    status, value = request(base, method, path, body, token, timeout)
    assert status == expected, (method, path, status, value)
    return value


class ProcIdentityUnavailable(RuntimeError):
    """An unreadable proc entry is not evidence that an owned process exited."""


def proc_identity(pid):
    try:
        text = Path(f'/proc/{pid}/stat').read_text()
        tail = text[text.rindex(')') + 2:].split()
        return {'start': int(tail[19]), 'pgid': int(tail[2]), 'sid': int(tail[3]),
                'state': tail[0]}
    except (FileNotFoundError, ProcessLookupError):
        return None
    except (OSError, IndexError, ValueError) as error:
        raise ProcIdentityUnavailable(f'cannot establish /proc identity for {pid}') from error


class OwnedChild:
    """Only signal our Popen child/session while its exact starttime still matches."""
    def __init__(self, argv, env, directory):
        self.directory = Path(directory)
        self.directory.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.log = self.directory / 'child.log'
        self.handle = self.log.open('wb')
        self.process = None
        self.identity = None
        self.signals = []
        self.forced = False
        self.primary_direct_fallback = False
        self.known_descendants = {}
        try:
            self.process = subprocess.Popen(argv, cwd=self.directory, env=env,
                                            stdout=self.handle, stderr=subprocess.STDOUT,
                                            start_new_session=True)
            self.pid = self.process.pid
            self.identity = proc_identity(self.pid)
            assert self.identity and self.identity['pgid'] == self.pid and self.identity['sid'] == self.pid
            (self.directory / 'child.json').write_text(json.dumps({
                'argv': argv, 'pid': self.pid, 'identity': self.identity,
                'environment_names': sorted(env),
                'environment_values_recorded': False}, indent=2) + '\n')
        except BaseException as error:
            # __exit__ cannot run when construction itself fails. With a proven
            # identity use normal group cleanup; otherwise terminate/reap only
            # this still-owned Popen child, never an unverified PID/group.
            try:
                if self.process is not None:
                    try:
                        proven = self.identity is not None and self.owned()
                    except ProcIdentityUnavailable:
                        proven = False
                    if proven:
                        self.cleanup()
                    else:
                        self._rollback_direct_child()
            except BaseException as cleanup_error:
                error.add_note('constructor cleanup error: ' + repr(cleanup_error))
            finally:
                self.handle.close()
            raise

    def _rollback_direct_child(self):
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                self.forced = True
                self.process.kill()
                self.process.wait(timeout=2)
        else:
            self.process.wait()

    def owned(self):
        current = proc_identity(self.pid)
        return current is not None and self.identity is not None and current['start'] == self.identity['start'] and current['pgid'] == self.pid and current['sid'] == self.pid

    def collect_descendants(self):
        try:
            if not self.owned():
                return
        except ProcIdentityUnavailable:
            return
        for path in Path('/proc').iterdir():
            if path.name.isdigit() and int(path.name) != self.pid:
                try:
                    value = proc_identity(int(path.name))
                    if value and value['sid'] == self.pid and value['start'] >= self.identity['start']:
                        self.known_descendants[int(path.name)] = value['start']
                except ProcIdentityUnavailable:
                    # Unrelated unreadable entries do not grant signal authority.
                    pass

    def signal(self, sig):
        assert self.process.poll() is None and self.owned(), 'refuse to signal a stale or foreign PID'
        self.collect_descendants()
        try:
            os.killpg(self.pid, sig)
        except ProcessLookupError:
            # The proven child can exit between the identity read and killpg.
            if self.process.poll() is None:
                raise
            return
        self.signals.append(signal.Signals(sig).name)

    def wait(self, seconds):
        end = time.monotonic() + seconds
        while self.process.poll() is None:
            self.collect_descendants()
            if time.monotonic() >= end:
                raise TimeoutError('owned child exceeded deadline')
            time.sleep(0.025)
        return self.process.returncode

    def _wait_recorded_exit(self, seconds):
        deadline = time.monotonic() + seconds
        while True:
            self.process.poll()  # Reap the primary child through Popen.
            alive, unobservable = [], []
            for pid, start in {self.pid: self.identity['start'], **self.known_descendants}.items():
                if pid == self.pid and self.process.returncode is not None:
                    continue  # Popen has already reaped this exact child.
                try:
                    current = proc_identity(pid)
                except ProcIdentityUnavailable:
                    unobservable.append(pid)
                    continue
                if current is None or current['start'] != start:
                    continue
                if pid != self.pid:
                    # Most grandchildren are not ours to reap. A direct/adopted
                    # child may be; WNOHANG never blocks on another descendant.
                    try:
                        os.waitpid(pid, os.WNOHANG)
                    except (ChildProcessError, ProcessLookupError):
                        pass
                if current['state'] != 'Z':
                    alive.append(pid)
            if (not alive and not unobservable) or time.monotonic() >= deadline:
                return alive, unobservable
            time.sleep(0.025)

    def cleanup(self):
        try:
            if self.process.poll() is None:
                try:
                    self.signal(signal.SIGTERM)
                    try:
                        self.wait(2)
                    except TimeoutError:
                        self.forced = True
                        self.signal(signal.SIGKILL)
                        try:
                            self.wait(2)
                        except TimeoutError:
                            pass  # Final bounded observation records survivors.
                except ProcIdentityUnavailable:
                    # Only this unreaped Popen child remains proven. Do not
                    # signal an unverified group when /proc is unreadable.
                    self.primary_direct_fallback = True
                    self._rollback_direct_child()
            # Signal only individually recorded descendants with exact starttime.
            for pid, start in self.known_descendants.items():
                try:
                    current = proc_identity(pid)
                except ProcIdentityUnavailable:
                    continue  # Cannot signal; final observation must fail closed.
                if current and current['start'] == start and current['state'] != 'Z':
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except ProcessLookupError:
                        continue
                    self.forced = True
            observed = time.monotonic()
            alive, unobservable = self._wait_recorded_exit(2)
            self.receipt = {'pid': self.pid, 'start': self.identity['start'],
                            'exit': self.process.returncode, 'signals': self.signals,
                            'forced_cleanup': self.forced, 'owned_alive': alive,
                            'primary_direct_fallback': self.primary_direct_fallback,
                            'owned_unobservable': unobservable,
                            'post_signal_wait_s': time.monotonic() - observed}
            (self.directory / 'cleanup.json').write_text(json.dumps(self.receipt, indent=2) + '\n')
            assert not alive and not unobservable, self.receipt
        finally:
            self.handle.close()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.cleanup()


MCP_PATH = '/owned-mcp'
CATALOG_MARKER = 'operator-owned-smoke-marker'
MCP_TOOL = 'catalog_probe'
EXPECTED_MODEL_TOOL = 'mcp_smoke_remote__catalog_probe'


def model_projection(body):
    messages = body.get('messages', []) if isinstance(body, dict) else []
    marker = any(isinstance(message, dict) and message.get('role') in ('system', 'developer')
                 and CATALOG_MARKER in json.dumps(message.get('content')) for message in messages)
    tools = body.get('tools', []) if isinstance(body, dict) else []
    names = [tool.get('function', {}).get('name') for tool in tools
             if isinstance(tool, dict) and isinstance(tool.get('function'), dict)]
    return {'catalog_system_marker': marker, 'catalog_exact_tool': EXPECTED_MODEL_TOOL in names}


def projection_evidence(provider_records, mcp_records):
    providers = [record for record in provider_records if record.get('path') == '/v1/chat/completions']
    assert any(record.get('catalog_system_marker') and record.get('catalog_exact_tool')
               for record in providers), 'operator catalog prompt/exact qualified tool missing from provider request'
    mcp = [record for record in mcp_records if record.get('path') == MCP_PATH]
    initialized = [record for record in mcp if record.get('mcp_initialize')]
    assert all(record.get('mcp_initialize_valid') for record in initialized), 'owned MCP initialize was malformed'
    assert any(record.get('mcp_tools_list') for record in mcp), 'owned MCP tools/list was not observed'
    return {'provider_system_marker': True, 'provider_exact_tool': True,
            'owned_mcp_initialize_observed': bool(initialized),
            'owned_mcp_initialize_valid_if_observed': True, 'owned_mcp_tools_list': True,
            'stored_declaration_retained': True}


class LocalFixture:
    """Owned CP/provider listener; never forwards requests or resolves remote URLs."""
    def __init__(self, mode='valid', delay=12):
        self.mode = mode
        self.delay = delay
        self.seen = []
        self.started = threading.Event()
        self.release = threading.Event()
        self.closed = threading.Event()
        self.hold_provider = False
        owner = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = 'HTTP/1.1'

            def log_message(self, *_):
                pass

            def reply(self, status, body, content_type='application/json', length=None):
                self.send_response(status)
                self.send_header('Content-Type', content_type)
                self.send_header('Content-Length', str(len(body) if length is None else length))
                self.send_header('Connection', 'close')
                self.end_headers()
                try:
                    self.wfile.write(body)
                except (BrokenPipeError, ConnectionResetError):
                    pass
                self.close_connection = True

            def do_GET(self):
                owner.seen.append({'method': 'GET', 'path': self.path,
                                   'token_matches': self.headers.get('Authorization') == 'Bearer ' + TOKEN})
                if self.path == MCP_PATH:
                    # Streamable HTTP may probe an optional server-to-client stream.
                    self.reply(405, b'{}'); return
                if self.path != CATALOG_PATH:
                    self.reply(404, b'{}'); return
                if self.headers.get('Authorization') != 'Bearer ' + TOKEN:
                    self.reply(401, b'{}'); return
                if owner.mode == 'timeout':
                    owner.closed.wait(owner.delay)
                    self.reply(200, b'{"version":1}'); return
                if owner.mode == 'unavailable':
                    self.reply(503, b'{}'); return
                if owner.mode == 'redirect':
                    self.send_response(302)
                    self.send_header('Location', owner.url + '/redirect-target')
                    self.send_header('Content-Length', '0')
                    self.end_headers(); return
                if owner.mode == 'oversize-declared':
                    self.reply(200, b'', length=MAX_CATALOG_BYTES + 1); return
                if owner.mode == 'oversize-stream':
                    self.send_response(200)
                    self.send_header('Content-Type', 'application/json')
                    self.send_header('Connection', 'close')
                    self.end_headers()
                    try:
                        for _ in range(129):
                            self.wfile.write(b' ' * 65536)
                    except (BrokenPipeError, ConnectionResetError):
                        pass
                    self.close_connection = True; return
                body = b'not-json' if owner.mode == 'malformed' else json.dumps(catalog(owner.url)).encode()
                self.reply(200, body)

            def do_POST(self):
                count = int(self.headers.get('Content-Length', '0'))
                assert count < 2 * 1024 * 1024
                raw = self.rfile.read(count)
                body = json.loads(raw)
                if self.path == MCP_PATH:
                    method = body.get('method')
                    params = body.get('params', {})
                    valid_initialize = (method == 'initialize' and isinstance(params, dict)
                                        and params.get('protocolVersion') in ('2025-03-26', '2025-06-18', '2025-11-25')
                                        and isinstance(params.get('capabilities'), dict)
                                        and isinstance(params.get('clientInfo'), dict)
                                        and bool(params['clientInfo'].get('name'))
                                        and bool(params['clientInfo'].get('version')))
                    owner.seen.append({'method': 'POST', 'path': self.path,
                                       'mcp_initialize': method == 'initialize',
                                       'mcp_initialize_valid': valid_initialize,
                                       'mcp_tools_list': method == 'tools/list',
                                       'mcp_notification': 'id' not in body})
                    if 'id' not in body:
                        self.reply(202, b''); return
                    if method == 'initialize':
                        if not valid_initialize:
                            self.reply(200, json.dumps({'jsonrpc': '2.0', 'id': body['id'],
                                       'error': {'code': -32602, 'message': 'invalid owned initialization'}}).encode()); return
                        result = {'protocolVersion': body.get('params', {}).get('protocolVersion', '2025-03-26'),
                                  'capabilities': {'tools': {}},
                                  'serverInfo': {'name': 'owned-smoke-mcp', 'version': '1'}}
                    elif method == 'tools/list':
                        result = {'tools': [{'name': MCP_TOOL,
                                             'description': 'Owned catalog tool witness',
                                             'inputSchema': {'type': 'object', 'properties': {},
                                                             'additionalProperties': False}}]}
                    else:
                        self.reply(200, json.dumps({'jsonrpc': '2.0', 'id': body['id'],
                                   'error': {'code': -32601, 'message': 'unsupported owned fixture method'}}).encode()); return
                    self.reply(200, json.dumps({'jsonrpc': '2.0', 'id': body['id'], 'result': result}).encode()); return
                owner.seen.append({'method': 'POST', 'path': self.path,
                                   'model_token_matches': self.headers.get('Authorization') == 'Bearer ' + MODEL_KEY,
                                   'json_body': bool(body), **model_projection(body)})
                if self.path != '/v1/chat/completions':
                    self.reply(404, b'{}'); return
                owner.started.set()
                if owner.hold_provider:
                    owner.release.wait(15)
                chunks = [
                    {'id': '1', 'object': 'chat.completion.chunk', 'choices': [{'index': 0, 'delta': {'content': 'pong-owned-smoke'}, 'finish_reason': None}]},
                    {'id': '1', 'object': 'chat.completion.chunk', 'choices': [{'index': 0, 'delta': {}, 'finish_reason': 'stop'}], 'usage': {'prompt_tokens': 3, 'completion_tokens': 1, 'total_tokens': 4}}]
                body = ''.join('data: ' + json.dumps(chunk) + '\n\n' for chunk in chunks) + 'data: [DONE]\n\n'
                self.reply(200, body.encode(), 'text/event-stream')

        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.server.daemon_threads = True
        self.url = 'http://127.0.0.1:' + str(self.server.server_address[1])
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.release.set(); self.closed.set()
        self.server.shutdown(); self.server.server_close(); self.thread.join(2)
        assert not self.thread.is_alive()


def catalog(root):
    return {'version': 1, 'mappings': [{'source': 'smoke_recipe', 'target': {
        'name': 'smoke_remote', 'description': 'Owned smoke catalog projection',
        'system_prompt': CATALOG_MARKER,
        'server': {'url': root + MCP_PATH}, 'tools': 'prefixed'}}]}


def child_env(home, additions=None):
    # Deliberately exclude every ambient AGENTD/provider/auth/proxy setting.
    env = {key: os.environ[key] for key in ['PATH', 'LD_LIBRARY_PATH', 'LANG', 'TMPDIR'] if key in os.environ}
    env.update(HOME=str(home), RUST_LOG='info,openraft=warn', RUST_BACKTRACE='1')
    env.update(additions or {})
    return env


def await_health(child, base, timeout=40):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        assert child.process.poll() is None, ('exited before health', child.log)
        try:
            if request(base, 'GET', '/health', timeout=0.25) == (200, 'ok'):
                return
        except (OSError, urllib.error.URLError, TimeoutError):
            pass
        time.sleep(0.05)
    raise TimeoutError('health deadline exceeded')


def committed_replies(messages):
    assert isinstance(messages, dict) and isinstance(messages.get('data'), list), messages
    replies = [message for message in messages['data']
               if isinstance(message, dict) and message.get('role') == 'agent'
               and 'pong-owned-smoke' in json.dumps(message.get('content'))]
    assert len(replies) == 2, ('need exactly two distinct committed replies', replies)
    ids = [message.get('id') for message in replies]
    sequences = [message.get('sequence') for message in replies]
    assert all(isinstance(value, str) and value for value in ids) and len(set(ids)) == 2, ids
    assert all(isinstance(value, int) and not isinstance(value, bool) and value > 0 for value in sequences) and len(set(sequences)) == 2, sequences
    return {'agent_message_ids': ids, 'committed_sequences': sequences}


def command(binary):
    """A runtime's argv prefix: a binary path, or a path and its subcommand
    (the hosted runtime is `everruns-server agentd`)."""
    return [str(part) for part in binary] if isinstance(binary, (list, tuple)) else [str(binary)]


def positive(binary, directory, identity='dev', catalog_source='none'):
    """Real LLM protocol with owned fake provider; active-turn drain + durable reopen."""
    directory = Path(directory); directory.mkdir(parents=True, mode=0o700)
    data = directory / 'data'; data.mkdir(mode=0o700)
    with LocalFixture() as fixture:
        address = '127.0.0.1:' + str(port()); base = 'http://' + address
        args = command(binary)
        env = child_env(directory)
        if identity != 'dev':
            env['AGENTD_API_KEYS'] = identity + ':' + API_KEY + ',other:owned-smoke-other-key-0123456789'
        token = None if identity == 'dev' else API_KEY
        if catalog_source == 'linked':
            env.update(AGENTD_CONTROL_PLANE=fixture.url, AGENTD_DP_TOKEN=TOKEN)
        elif catalog_source in ('file', 'env-file'):
            path = directory / 'catalog.json'; path.write_text(json.dumps(catalog(fixture.url)))
            if catalog_source == 'file':
                args.extend(['--capability-catalog', str(path)])
            else:
                env['AGENTD_CAPABILITY_CATALOG'] = str(path)
            # Hosted must bypass linked retrieval for either explicit override.
            env.update(AGENTD_CONTROL_PLANE=fixture.url, AGENTD_DP_TOKEN=TOKEN)
        args += ['serve', '--data', str(data), '--listen', address, '--env-secrets=false']
        if identity == 'dev': args.append('--dev')
        package = {'name': 'smoke', 'instructions': 'Answer briefly.', 'model': {'provider': 'Smoke', 'model': 'owned-smoke'}}
        result = {'identity': identity, 'catalog_source': catalog_source}
        session = None
        with OwnedChild(args, env, directory / 'first') as child:
            await_health(child, base)
            if token:
                checked(base, 'GET', '/v1/agents', expected=401)
                checked(base, 'GET', '/v1/agents', token='invalid-owned-key', expected=401)
            checked(base, 'PUT', '/v1/secrets/smoke-key', {'value': MODEL_KEY, 'bind': {'model': 'Smoke', 'provider_type': 'openai', 'base_url': fixture.url + '/v1', 'api': 'chat_completions'}}, token)
            checked(base, 'PUT', '/v1/agents/smoke', package, token)
            owner = checked(base, 'GET', '/v1/controller', token=token)
            assert owner['controller'] == identity, owner
            if token:
                checked(base, 'PUT', '/v1/agents/foreign', package, 'owned-smoke-other-key-0123456789', expected=403)
            made = checked(base, 'POST', '/v1/sessions', {'agent_id': 'smoke'}, token, expected=201)
            session = made['id']; assert isinstance(session, str)
            waited = checked(base, 'POST', f'/v1/sessions/{session}/messages?wait=true', {'text': 'ping'}, token, timeout=20)
            assert waited['status'] == 'completed' and 'pong-owned-smoke' in json.dumps(waited), waited
            if catalog_source != 'none':
                # MCP metadata may be fetched during create and cached at activation.
                mcp_observed = len(fixture.seen)
                mapped = dict(package, capabilities=['smoke_recipe'])
                checked(base, 'PUT', '/v1/agents/mapped', mapped, token)
                projected = checked(base, 'POST', '/v1/sessions', {'agent_id': 'mapped'}, token, expected=201)
                definition = checked(base, 'GET', f"/v1/sessions/{projected['id']}/agent", token=token)
                # The API returns canonical input; projection belongs to activation.
                assert definition['capabilities'] == ['smoke_recipe'] and definition['instructions'] == package['instructions'], definition
                observed = len(fixture.seen)
                mapped_turn = checked(base, 'POST', f"/v1/sessions/{projected['id']}/messages?wait=true", {'text': 'catalog probe'}, token, timeout=20)
                assert mapped_turn['status'] == 'completed' and 'pong-owned-smoke' in json.dumps(mapped_turn), mapped_turn
                result['catalog_projection'] = projection_evidence(fixture.seen[observed:], fixture.seen[mcp_observed:])
            # Gate a second model call so SIGTERM demonstrably meets active work.
            fixture.started.clear(); fixture.hold_provider = True
            outcome = {}
            def pending_request():
                try:
                    outcome['reply'] = request(base, 'POST', f'/v1/sessions/{session}/messages?wait=true', {'text': 'drain'}, token, timeout=40)
                except Exception as error:
                    outcome['transport_during_shutdown'] = type(error).__name__
            waiter = threading.Thread(target=pending_request, daemon=True); waiter.start()
            try:
                assert fixture.started.wait(15), 'active provider call never began'
                child.signal(signal.SIGTERM)
                time.sleep(0.2)
                assert child.process.poll() is None, 'exited while provider was deliberately held'
            finally:
                fixture.release.set()
            code = child.wait(40); waiter.join(3)
            assert code == 0 and not waiter.is_alive(), ('drain failed', code, outcome)
            result.update(active_turn_at_SIGTERM=True, exit=code, request_during_shutdown=outcome)
        assert not child.receipt['forced_cleanup'], child.receipt
        # Reopen only after old owner has fully exited; verify committed completion.
        with OwnedChild(args, env, directory / 'reopen') as reopened:
            await_health(reopened, base)
            messages = checked(base, 'GET', f'/v1/sessions/{session}/messages', token=token)
            result['durable_replies'] = committed_replies(messages)
            assert checked(base, 'GET', '/v1/controller', token=token)['controller'] == identity
            reopened.signal(signal.SIGTERM); assert reopened.wait(40) == 0
        assert not reopened.receipt['forced_cleanup'], reopened.receipt
        gets = [item for item in fixture.seen if item['method'] == 'GET' and item['path'] != MCP_PATH]
        assert all(item['model_token_matches'] for item in fixture.seen if item['path'] == '/v1/chat/completions')
        if catalog_source == 'linked':
            assert len(gets) == 2 and all(item['path'] == CATALOG_PATH and item['token_matches'] for item in gets), gets
        else:
            assert gets == [], gets
        result.update(reopened_completed_messages=True, fixture_requests=fixture.seen,
                      forced_cleanup=False, owned_alive=[])
    (directory / 'result.json').write_text(json.dumps(result, indent=2) + '\n')
    return result


def refusal(binary, directory, mode, linked=False, missing_token=False, timeout=15):
    directory = Path(directory); directory.mkdir(parents=True, mode=0o700)
    with LocalFixture(mode) as fixture:
        env = child_env(directory); args = command(binary)
        if linked:
            env['AGENTD_CONTROL_PLANE'] = fixture.url
            if not missing_token: env['AGENTD_DP_TOKEN'] = TOKEN
        else:
            path = directory / 'catalog.json'
            content = b'not-json' if mode == 'malformed' else b' ' * (MAX_CATALOG_BYTES + 1) if mode == 'oversize-declared' else b'{"version":2}'
            path.write_bytes(content); args += ['--capability-catalog', str(path)]
        # hosted config runs before clap, so --help must still refuse bad CP data.
        args += ['--help'] if linked else ['serve', '--dev', '--data', str(directory / 'data'), '--listen', '127.0.0.1:' + str(port()), '--env-secrets=false']
        start = time.monotonic()
        with OwnedChild(args, env, directory / 'child') as child:
            code = child.wait(timeout)
            assert code != 0, 'invalid catalog unexpectedly accepted'
        assert not child.receipt['forced_cleanup'], child.receipt
        text = child.log.read_text(errors='replace')
        expected = 'requires AGENTD_DP_TOKEN' if missing_token else {
            'malformed': 'invalid (controller runtime|capability) catalog',
            'oversize-declared': '(exceeds.*byte limit|exceeds its byte limit)',
            'oversize-stream': 'exceeds.*byte limit',
            'invalid-version': 'unsupported or oversized capability catalog',
            'unavailable': 'catalog unavailable.*503',
            'redirect': 'catalog unavailable.*302',
            'timeout': '(timed out|timeout|deadline has elapsed)',
        }[mode]
        assert re.search(expected, text, re.IGNORECASE | re.DOTALL), ('wrong refusal', mode, text)
        if missing_token:
            assert fixture.seen == [], 'missing token must fail before contacting CP'
        elif linked:
            assert len(fixture.seen) == 1 and fixture.seen[0]['path'] == CATALOG_PATH and fixture.seen[0]['token_matches'], fixture.seen
        result = {'mode': mode, 'linked': linked, 'missing_token': missing_token,
                  'exit': code, 'elapsed_s': time.monotonic() - start,
                  'deadline_s': timeout, 'refusal_matched': True,
                  'fixture_requests': fixture.seen, 'owned_alive': []}
    (directory / 'result.json').write_text(json.dumps(result, indent=2) + '\n')
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--generic-bin', required=True, type=Path)
    # The hosted runtime is the server binary's `agentd` subcommand.
    parser.add_argument('--server-bin', required=True, type=Path)
    parser.add_argument('--out', required=True, type=Path)
    args = parser.parse_args()
    args.out = args.out.resolve(); args.out.mkdir(mode=0o700, parents=True, exist_ok=False)
    binaries = {key: value.resolve(strict=True) for key, value in [('generic', args.generic_bin), ('hosted', args.server_bin)]}
    commands = {'generic': binaries['generic'], 'hosted': [binaries['hosted'], 'agentd']}
    for binary in binaries.values():
        with binary.open('rb') as handle:
            assert handle.read(4) == b'\x7fELF', 'real matrix requires staged native Linux binaries'
    def interrupted(signum, frame):
        raise KeyboardInterrupt('harness received ' + signal.Signals(signum).name)
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGALRM, lambda *_: (_ for _ in ()).throw(TimeoutError('whole matrix exceeded 900 seconds')))
    signal.alarm(900)
    report = {'status': 'running', 'mocked': False, 'binary_sha256': {key: digest(value) for key, value in binaries.items()}, 'cases': []}
    report_path = args.out / 'report.json'
    try:
        for name, binary in commands.items():
            for identity, source in [('dev', 'none'), ('smoke-operator', 'file')]:
                result = positive(binary, args.out / f'{name}-{identity}-{source}', identity, source)
                report['cases'].append({'name': f'{name}-{identity}-{source}', 'result': result})
            for mode in ['malformed', 'oversize-declared', 'invalid-version']:
                result = refusal(binary, args.out / f'{name}-local-{mode}', mode)
                report['cases'].append({'name': f'{name}-local-{mode}', 'result': result})
        for source in ['linked', 'env-file']:
            result = positive(commands['hosted'], args.out / ('hosted-' + source), 'dev', source)
            report['cases'].append({'name': 'hosted-' + source, 'result': result})
        for mode in ['malformed', 'oversize-declared', 'oversize-stream', 'unavailable', 'redirect', 'timeout']:
            result = refusal(commands['hosted'], args.out / ('hosted-cp-' + mode), mode, linked=True)
            report['cases'].append({'name': 'hosted-cp-' + mode, 'result': result})
        result = refusal(commands['hosted'], args.out / 'hosted-missing-token', 'valid', linked=True, missing_token=True)
        report['cases'].append({'name': 'hosted-missing-token', 'result': result})
        assert report['binary_sha256'] == {key: digest(value) for key, value in binaries.items()}, 'binary changed during matrix'
        report['status'] = 'passed'
    except BaseException as error:
        report.update(status='failed', error=type(error).__name__ + ': ' + str(error))
        raise
    finally:
        signal.alarm(0)
        report_path.write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps({'status': report['status'], 'cases': len(report['cases']), 'report': str(report_path)}))


if __name__ == '__main__':
    main()
