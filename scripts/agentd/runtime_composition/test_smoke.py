import contextlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
import smoke

ROOT=Path(__file__).resolve().parent

class HarnessControls(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory(prefix='agentd5-smoke-control-');self.root=Path(self.tmp.name)
    def tearDown(self):self.tmp.cleanup()
    def test_dev_success_active_turn_drain_and_durable_reopen(self):
        result=smoke.positive(ROOT/'mock_binary.py',self.root/'positive')
        self.assertTrue(result['active_turn_at_SIGTERM']);self.assertTrue(result['reopened_completed_messages'])
        receipts=list((self.root/'positive').glob('*/cleanup.json'));self.assertEqual(len(receipts),2)
        self.assertTrue(all(json.loads(p.read_text())['owned_alive']==[] for p in receipts))
        original=smoke.child_env
        def wrong_status(home,additions=None):return {**original(home,additions),'SMOKE_MOCK_SESSION_STATUS':'200'}
        with patch.object(smoke,'child_env',wrong_status):
            with self.assertRaises(AssertionError):
                smoke.positive(ROOT/'mock_binary.py',self.root/'incorrect-session-status')
    def test_explicit_api_identity_and_file_override(self):
        result=smoke.positive(ROOT/'mock_binary.py',self.root/'positive','smoke-operator','file')
        self.assertEqual(result['identity'],'smoke-operator')
        required=['provider_system_marker','provider_exact_tool','owned_mcp_tools_list','stored_declaration_retained','owned_mcp_initialize_valid_if_observed']
        self.assertTrue(all(result['catalog_projection'][field] for field in required))
        self.assertFalse(result['catalog_projection']['owned_mcp_initialize_observed'])
        original=smoke.child_env
        for flag,pattern in [('SMOKE_MOCK_DROP_PROJECTION','operator catalog'),
                             ('SMOKE_MOCK_WRONG_TOOL','operator catalog'),
                             ('SMOKE_MOCK_WRONG_SERVER','operator catalog'),
                             ('SMOKE_MOCK_SKIP_MCP_WITNESS','owned MCP tools/list'),
                             ('SMOKE_MOCK_INVALID_INIT','owned MCP initialize')]:
            with self.subTest(flag=flag):
                def broken_projection(home,additions=None):return {**original(home,additions),flag:'1'}
                with patch.object(smoke,'child_env',broken_projection):
                    with self.assertRaisesRegex(AssertionError,pattern):
                        smoke.positive(ROOT/'mock_binary.py',self.root/flag,'smoke-operator','file')
                receipts=list((self.root/flag).glob('*/cleanup.json'))
                self.assertTrue(receipts)
                self.assertTrue(all(json.loads(path.read_text())['owned_alive']==[] for path in receipts))
        def legacy(home,additions=None):return {**original(home,additions),'SMOKE_MOCK_LEGACY_INIT':'1'}
        with patch.object(smoke,'child_env',legacy):
            negotiated=smoke.positive(ROOT/'mock_binary.py',self.root/'legacy-init','smoke-operator','file')
        self.assertTrue(negotiated['catalog_projection']['owned_mcp_initialize_observed'])
        self.assertTrue(negotiated['catalog_projection']['owned_mcp_initialize_valid_if_observed'])
    def hosted_env(self,home,additions=None):
        return {**self.original_env(home,additions),'SMOKE_MOCK_HOSTED':'1'}
    def test_hosted_linked_fetch_and_two_authenticated_catalog_requests(self):
        self.original_env=smoke.child_env
        with patch.object(smoke,'child_env',self.hosted_env):
            result=smoke.positive(ROOT/'mock_binary.py',self.root/'positive','dev','linked')
        self.assertEqual(len([r for r in result['fixture_requests'] if r['method']=='GET' and r['path']==smoke.CATALOG_PATH]),2)
    def test_hosted_environment_file_bypasses_cp_fetch(self):
        self.original_env=smoke.child_env
        with patch.object(smoke,'child_env',self.hosted_env):
            result=smoke.positive(ROOT/'mock_binary.py',self.root/'positive','dev','env-file')
        self.assertFalse(any(r['method']=='GET' and r['path']==smoke.CATALOG_PATH for r in result['fixture_requests']))
    def test_premature_exit_during_held_turn_is_not_successful_drain(self):
        original=smoke.child_env
        def bad_env(home,additions=None):return {**original(home,additions),'SMOKE_MOCK_FAIL_DRAIN':'1'}
        with patch.object(smoke,'child_env',bad_env):
            with self.assertRaisesRegex(AssertionError,'exited while provider'):
                smoke.positive(ROOT/'mock_binary.py',self.root/'positive')
        receipts=list((self.root/'positive').glob('*/cleanup.json'))
        self.assertTrue(receipts)
        self.assertTrue(all(json.loads(p.read_text())['owned_alive']==[] for p in receipts))
    def test_local_refusals_match_specific_failure(self):
        for mode in ['malformed','oversize-declared','invalid-version']:
            with self.subTest(mode=mode):
                self.assertTrue(smoke.refusal(ROOT/'mock_binary.py',self.root/mode,mode)['refusal_matched'])
    def test_hosted_bounded_refusal_matrix_no_redirect_or_missing_token_request(self):
        self.original_env=smoke.child_env
        with patch.object(smoke,'child_env',self.hosted_env):
            for mode in ['malformed','oversize-declared','oversize-stream','unavailable','redirect','timeout']:
                with self.subTest(mode=mode):
                    result=smoke.refusal(ROOT/'mock_binary.py',self.root/mode,mode,linked=True,timeout=2)
                    self.assertLess(result['elapsed_s'],2)
            result=smoke.refusal(ROOT/'mock_binary.py',self.root/'missing','valid',linked=True,missing_token=True)
            self.assertEqual(result['fixture_requests'],[])
    def test_positive_exit_is_not_a_refusal(self):
        binary=self.root/'accept';binary.write_text('#!/bin/sh\nexit 0\n');binary.chmod(0o700)
        with self.assertRaisesRegex(AssertionError,'unexpectedly accepted'):
            smoke.refusal(binary,self.root/'case','malformed')
    def test_unrelated_error_is_not_catalog_refusal(self):
        binary=self.root/'wrong';binary.write_text('#!/bin/sh\necho unrelated-linker-failure >&2\nexit 9\n');binary.chmod(0o700)
        with self.assertRaisesRegex(AssertionError,'wrong refusal'):
            smoke.refusal(binary,self.root/'case','malformed')
    def test_readiness_timeout_cleans_only_owned_child(self):
        env=smoke.child_env(self.root)
        child=smoke.OwnedChild([sys.executable,'-c','import time;time.sleep(20)'],env,self.root/'child')
        with self.assertRaises(TimeoutError):
            with child:smoke.await_health(child,'http://127.0.0.1:'+str(smoke.port()),timeout=0.12)
        self.assertEqual(child.receipt['owned_alive'],[])
    def test_sigkill_escalation_and_descendant_ownership(self):
        child=smoke.OwnedChild([sys.executable,'-c','import signal,subprocess,time;signal.signal(signal.SIGTERM,signal.SIG_IGN);subprocess.Popen(["sleep","30"]);print("ready",flush=True);time.sleep(30)'],smoke.child_env(self.root),self.root/'child')
        try:
            end=time.monotonic()+2
            while 'ready' not in child.log.read_text() and time.monotonic()<end:time.sleep(0.01)
            child.collect_descendants();self.assertTrue(child.known_descendants)
        finally:child.cleanup()
        self.assertTrue(child.receipt['forced_cleanup']);self.assertEqual(child.receipt['owned_alive'],[])
    def test_stale_identity_refuses_to_signal(self):
        child=smoke.OwnedChild([sys.executable,'-c','import time;time.sleep(20)'],smoke.child_env(self.root),self.root/'child')
        original=child.identity['start']
        try:
            child.identity['start']=-1
            with self.assertRaisesRegex(AssertionError,'stale or foreign'):child.signal(signal.SIGTERM)
        finally:child.identity['start']=original;child.cleanup()
    def test_delayed_descendant_death_is_awaited_before_cleanup_success(self):
        child=smoke.OwnedChild([sys.executable,'-c','import subprocess,time;subprocess.Popen(["sleep","30"]);print("ready",flush=True);time.sleep(30)'],smoke.child_env(self.root),self.root/'child')
        original_kill=os.kill;timer=None;descendant=None
        try:
            end=time.monotonic()+2
            while not child.known_descendants and time.monotonic()<end:
                child.collect_descendants();time.sleep(0.01)
            self.assertTrue(child.known_descendants)
            descendant=next(iter(child.known_descendants))
            original_kill(child.pid,signal.SIGKILL);child.wait(2)
            def delayed_kill(pid,sig):
                nonlocal timer
                if pid==descendant and sig==signal.SIGKILL:
                    timer=threading.Timer(0.15,original_kill,args=(pid,sig));timer.start()
                else:original_kill(pid,sig)
            with patch.object(smoke.os,'kill',delayed_kill):child.cleanup()
            self.assertGreaterEqual(child.receipt['post_signal_wait_s'],0.10)
            self.assertEqual(child.receipt['owned_alive'],[])
            self.assertEqual(child.receipt['owned_unobservable'],[])
        finally:
            if timer:timer.join(2)
            for pid,start in child.known_descendants.items():
                identity=smoke.proc_identity(pid)
                if identity and identity['start']==start and identity['state']!='Z':original_kill(pid,signal.SIGKILL)
            if child.process.poll() is None:original_kill(child.pid,signal.SIGKILL);child.process.wait(2)
            child.handle.close()
    def captured_popen(self,records):
        original=subprocess.Popen
        def launch(*args,**kwargs):
            child=original(*args,**kwargs);records.append((child,kwargs['stdout']));return child
        return launch
    def test_constructor_failed_identity_probe_closes_and_reaps_child(self):
        records=[]
        with patch.object(smoke.subprocess,'Popen',self.captured_popen(records)):
            with patch.object(smoke,'proc_identity',side_effect=smoke.ProcIdentityUnavailable('transient denial')):
                with self.assertRaises(smoke.ProcIdentityUnavailable):
                    smoke.OwnedChild([sys.executable,'-c','import time;time.sleep(30)'],smoke.child_env(self.root),self.root/'child')
        self.assertEqual(len(records),1)
        process,handle=records[0];self.assertIsNotNone(process.returncode);self.assertTrue(handle.closed)
    def test_constructor_identity_assertion_closes_and_reaps_child(self):
        records=[]
        with patch.object(smoke.subprocess,'Popen',self.captured_popen(records)):
            with patch.object(smoke,'proc_identity',return_value={'start':1,'pgid':-1,'sid':-1,'state':'S'}):
                with self.assertRaises(AssertionError):
                    smoke.OwnedChild([sys.executable,'-c','import time;time.sleep(30)'],smoke.child_env(self.root),self.root/'child')
        process,handle=records[0];self.assertIsNotNone(process.returncode);self.assertTrue(handle.closed)
    def test_constructor_popen_failure_closes_log(self):
        handles=[]
        def fail(*args,**kwargs):
            handles.append(kwargs['stdout']);raise OSError('injected spawn failure')
        with patch.object(smoke.subprocess,'Popen',fail):
            with self.assertRaisesRegex(OSError,'spawn failure'):
                smoke.OwnedChild(['not-launched'],smoke.child_env(self.root),self.root/'child')
        self.assertTrue(handles[0].closed)
    def test_constructor_failed_receipt_closes_and_reaps_child(self):
        records=[];original_write=Path.write_text
        def failing_write(path,*args,**kwargs):
            if path.name=='child.json':raise OSError('injected metadata failure')
            return original_write(path,*args,**kwargs)
        with patch.object(smoke.subprocess,'Popen',self.captured_popen(records)):
            with patch.object(Path,'write_text',failing_write):
                with self.assertRaisesRegex(OSError,'metadata failure'):
                    smoke.OwnedChild([sys.executable,'-c','import time;time.sleep(30)'],smoke.child_env(self.root),self.root/'child')
        process,handle=records[0];self.assertIsNotNone(process.returncode);self.assertTrue(handle.closed)
        self.assertEqual(json.loads((self.root/'child/cleanup.json').read_text())['owned_alive'],[])
    def test_proc_disappearance_and_unreadable_or_truncated_identity(self):
        with patch.object(Path,'read_text',side_effect=FileNotFoundError):
            self.assertIsNone(smoke.proc_identity(123))
        for value in [PermissionError('injected denial'),'123 (gone) R']:
            with self.subTest(value=repr(value)):
                kwargs={'side_effect':value} if isinstance(value,Exception) else {'return_value':value}
                with patch.object(Path,'read_text',**kwargs):
                    with self.assertRaises(smoke.ProcIdentityUnavailable):smoke.proc_identity(123)
    def test_unreadable_primary_cleanup_uses_owned_popen_not_unverified_group(self):
        child=smoke.OwnedChild([sys.executable,'-c','import time;time.sleep(30)'],smoke.child_env(self.root),self.root/'child')
        with patch.object(smoke,'proc_identity',side_effect=smoke.ProcIdentityUnavailable('transient denial')):
            with patch.object(smoke.os,'killpg',side_effect=AssertionError('must not signal unverified group')):
                child.cleanup()
        self.assertIsNotNone(child.process.returncode)
        self.assertTrue(child.receipt['primary_direct_fallback'])
        self.assertEqual(child.receipt['owned_alive'],[])
        self.assertEqual(child.receipt['owned_unobservable'],[])
    def test_unreadable_recorded_descendant_is_not_reported_dead(self):
        child=smoke.OwnedChild([sys.executable,'-c','import time;time.sleep(30)'],smoke.child_env(self.root),self.root/'child')
        original_probe=smoke.proc_identity
        # Unknown-entry test data: the probe raises before any signal can be
        # authorized for this synthetic recorded PID.
        recorded=987654321;child.known_descendants[recorded]=123
        def denied(pid):
            if pid==recorded:raise smoke.ProcIdentityUnavailable('injected denial')
            return original_probe(pid)
        with patch.object(smoke,'proc_identity',denied):
            with self.assertRaises(AssertionError):child.cleanup()
        self.assertEqual(child.receipt['owned_unobservable'],[recorded])
        self.assertIsNotNone(child.process.returncode)
    def test_exit_between_identity_and_group_signal_is_benign(self):
        child=smoke.OwnedChild([sys.executable,'-c','import time;time.sleep(30)'],smoke.child_env(self.root),self.root/'child')
        original_kill=os.kill
        def vanished(pid,sig):
            original_kill(pid,signal.SIGKILL);child.process.wait(2);raise ProcessLookupError
        try:
            with patch.object(smoke.os,'killpg',vanished):child.signal(signal.SIGTERM)
        finally:child.cleanup()
        self.assertEqual(child.receipt['owned_alive'],[])
    def test_one_reply_with_repeated_marker_cannot_prove_two_turns(self):
        response={'data':[{'id':'m1','role':'agent','sequence':1,'content':[{'type':'text','text':'pong-owned-smoke pong-owned-smoke'}]}]}
        self.assertGreaterEqual(json.dumps(response).count('pong-owned-smoke'),2)
        with self.assertRaisesRegex(AssertionError,'exactly two'):smoke.committed_replies(response)
    def test_replies_require_distinct_ids_and_committed_sequences(self):
        good=[{'id':'m1','role':'agent','sequence':1,'content':[{'type':'text','text':'pong-owned-smoke'}]},
              {'id':'m2','role':'agent','sequence':4,'content':[{'type':'text','text':'pong-owned-smoke'}]}]
        self.assertEqual(smoke.committed_replies({'data':good})['committed_sequences'],[1,4])
        for field,value in [('id','m1'),('sequence',1),('sequence',0),('sequence',True)]:
            bad=json.loads(json.dumps(good));bad[1][field]=value
            with self.subTest(field=field,value=value):
                with self.assertRaises(AssertionError):smoke.committed_replies({'data':bad})
    def test_ambient_credentials_and_proxy_are_excluded(self):
        with patch.dict(os.environ,{'AGENTD_DP_TOKEN':'foreign','OPENAI_API_KEY':'foreign','HTTPS_PROXY':'http://foreign','AGENTD_CAPABILITY_CATALOG':'foreign'}):
            env=smoke.child_env(self.root)
        self.assertFalse(set(['AGENTD_DP_TOKEN','OPENAI_API_KEY','HTTPS_PROXY','AGENTD_CAPABILITY_CATALOG'])&set(env))

def qualified_result(result):
    return result.wasSuccessful() and result.testsRun == 24 and not result.skipped


def run_controls():
    result = unittest.main(verbosity=2, exit=False).result
    if not qualified_result(result):
        raise SystemExit('runtime composition controls require exactly24 successful tests and no skips')


if __name__=='__main__':run_controls()
