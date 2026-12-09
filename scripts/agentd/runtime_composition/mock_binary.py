#!/usr/bin/env python3
"""Test double only: exposes enough protocol to test the harness, never Rust."""
import argparse
import http.server
import json
import os
from pathlib import Path
import signal
import sys
import threading
import time
import urllib.error
import urllib.request

limit = 8 * 1024 * 1024
hosted = os.environ.get('SMOKE_MOCK_HOSTED') == '1'
loaded = None
args = sys.argv[1:]
file = os.environ.get('AGENTD_CAPABILITY_CATALOG')
if '--capability-catalog' in args:
    i = args.index('--capability-catalog'); file = args[i+1]; del args[i:i+2]
try:
    if hosted and os.environ.get('AGENTD_CONTROL_PLANE') and not file:
        token = os.environ.get('AGENTD_DP_TOKEN')
        if not token: raise ValueError('linked hosted runtime requires AGENTD_DP_TOKEN')
        class NoRedirect(urllib.request.HTTPRedirectHandler):
            def redirect_request(self, *_): return None
        request = urllib.request.Request(os.environ['AGENTD_CONTROL_PLANE']+'/v1/injected/runtime-catalog',headers={'Authorization':'Bearer '+token})
        try:
            with urllib.request.build_opener(urllib.request.ProxyHandler({}),NoRedirect()).open(request,timeout=0.12) as response:
                if int(response.headers.get('Content-Length','0')) > limit: raise ValueError('controller runtime catalog exceeds byte limit')
                raw=response.read(limit+1)
                if len(raw)>limit: raise ValueError('controller runtime catalog exceeds byte limit')
        except urllib.error.HTTPError as error: raise ValueError(f'controller runtime catalog unavailable ({error.code})')
        try: loaded=json.loads(raw)
        except ValueError: raise ValueError('invalid controller runtime catalog')
    if '--help' in args: print('MOCK help'); sys.exit(0)
    if file:
        raw=Path(file).read_bytes()
        if len(raw)>limit: raise ValueError('capability catalog exceeds its byte limit')
        try: loaded=json.loads(raw)
        except ValueError: raise ValueError('invalid capability catalog')
    if loaded is not None and loaded.get('version')!=1: raise ValueError('unsupported or oversized capability catalog')
except Exception as error:
    print(str(error),file=sys.stderr); sys.exit(2)
parser=argparse.ArgumentParser();parser.add_argument('mode');parser.add_argument('--data');parser.add_argument('--listen');parser.add_argument('--dev',action='store_true');parser.add_argument('--env-secrets')
a=parser.parse_args(args);root=Path(a.data);root.mkdir(exist_ok=True,parents=True);statefile=root/'mock-state.json';state=json.loads(statefile.read_text()) if statefile.exists() else {'agents':{},'sessions':{},'controller':None,'secret':None};lock=threading.Lock();active=threading.Event();stopping=threading.Event()
def save(): statefile.write_text(json.dumps(state))
keys=dict(item.split(':',1) for item in os.environ.get('AGENTD_API_KEYS','').split(',') if item)
def runtime_tools(agent):
    if agent.get('capabilities')!=['smoke_recipe'] or loaded is None or os.environ.get('SMOKE_MOCK_DROP_PROJECTION')=='1':return []
    target=next(item for item in loaded['mappings'] if item['source']=='smoke_recipe')['target']
    if os.environ.get('SMOKE_MOCK_SKIP_MCP_WITNESS')=='1':
        return [{'name':'catalog_probe','inputSchema':{'type':'object','properties':{}}}]
    def rpc(method,params=None,identifier=1):
        body={'jsonrpc':'2.0','method':method,'params':params or {}}
        if identifier is not None:body['id']=identifier
        call=urllib.request.Request(target['server']['url'],data=json.dumps(body).encode(),headers={'Content-Type':'application/json'},method='POST')
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(call,timeout=20) as response:
            raw=response.read();return json.loads(raw) if raw else None
    # Auto is stateless2026; a configured older client may initialize instead.
    if os.environ.get('SMOKE_MOCK_LEGACY_INIT')=='1' or os.environ.get('SMOKE_MOCK_INVALID_INIT')=='1':
        version='not-a-protocol' if os.environ.get('SMOKE_MOCK_INVALID_INIT')=='1' else '2025-03-26'
        rpc('initialize',{'protocolVersion':version,'capabilities':{},'clientInfo':{'name':'owned-mock','version':'1'}})
        rpc('notifications/initialized',identifier=None)
    return rpc('tools/list')['result']['tools']

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self,*_):pass
    def reply(self,status,value):
        raw=(value if isinstance(value,str) else json.dumps(value)).encode();self.send_response(status);self.send_header('Content-Length',str(len(raw)));self.end_headers()
        try:self.wfile.write(raw)
        except BrokenPipeError:pass
    def do_GET(self):self.handle_call('GET')
    def do_PUT(self):self.handle_call('PUT')
    def do_POST(self):self.handle_call('POST')
    def handle_call(self,method):
        if self.path=='/health':self.reply(200,'ok');return
        token=self.headers.get('Authorization','').removeprefix('Bearer ');identity='dev' if a.dev else next((k for k,v in keys.items() if v==token),None)
        if identity is None:self.reply(401,{});return
        body=json.loads(self.rfile.read(int(self.headers.get('Content-Length','0')))) if method!='GET' else None
        if method=='PUT' and state['controller'] not in [None,identity]:self.reply(403,{});return
        if method=='PUT':state['controller']=identity
        if self.path=='/v1/controller':self.reply(200,{'controller':state['controller']});return
        if self.path=='/v1/agents':self.reply(200,{'data':list(state['agents'])});return
        if self.path.startswith('/v1/agents/'):
            name=self.path.rsplit('/',1)[1]
            if method=='PUT':state['agents'][name]=body;save();self.reply(200,{'id':name,'revision':1});return
        if self.path=='/v1/secrets/smoke-key':state['secret']=body;save();self.reply(200,True);return
        if self.path=='/v1/sessions':
            sid='session-'+str(len(state['sessions']));agent=state['agents'][body['agent_id']].copy()
            state['sessions'][sid]={'agent':agent,'messages':[],'runtime_tools':runtime_tools(agent)};save();self.reply(int(os.environ.get('SMOKE_MOCK_SESSION_STATUS','201')),{'id':sid});return
        pieces=self.path.split('/');sid=pieces[3]
        if self.path.endswith('/agent'):self.reply(200,state['sessions'][sid]['agent']);return
        if method=='GET':self.reply(200,{'data':state['sessions'][sid]['messages']});return
        active.set()
        try:
            secret=state['secret'];agent=state['sessions'][sid]['agent']
            payload={'model':'owned','messages':[{'role':'system','content':agent.get('instructions','')}],'tools':[]}
            if agent.get('capabilities')==['smoke_recipe'] and loaded is not None and os.environ.get('SMOKE_MOCK_DROP_PROJECTION')!='1':
                mapping=next(item for item in loaded['mappings'] if item['source']=='smoke_recipe');target=mapping['target']
                tools=state['sessions'][sid].get('runtime_tools',[])
                payload['messages'][0]['content']+='\n'+target['system_prompt']
                for tool in tools:
                    name=tool['name'] if target.get('tools')=='native' else 'mcp_'+target['name']+'__'+tool['name']
                    if os.environ.get('SMOKE_MOCK_WRONG_TOOL')=='1':name+='_other'
                    if os.environ.get('SMOKE_MOCK_WRONG_SERVER')=='1':name='mcp_other__'+tool['name']
                    payload['tools'].append({'type':'function','function':{'name':name,'parameters':tool['inputSchema']}})
            req=urllib.request.Request(secret['bind']['base_url']+'/chat/completions',data=json.dumps(payload).encode(),headers={'Authorization':'Bearer '+secret['value']},method='POST')
            with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req,timeout=20) as response:response.read()
            sequence=len(state['sessions'][sid]['messages'])+1
            state['sessions'][sid]['messages'].append({'id':'msg-'+str(sequence),'sequence':sequence,'role':'agent','content':[{'type':'text','text':'pong-owned-smoke'}]});save();self.reply(200,{'status':'completed','text':'pong-owned-smoke'})
        finally:active.clear()
server=http.server.ThreadingHTTPServer(tuple([a.listen.split(':')[0],int(a.listen.split(':')[1])]),Handler);server.daemon_threads=True
thread=threading.Thread(target=server.serve_forever,daemon=True);thread.start()
def terminate(*_):
    if os.environ.get('SMOKE_MOCK_FAIL_DRAIN')=='1':os._exit(0)
    stopping.set()
signal.signal(signal.SIGTERM,terminate)
while not stopping.wait(0.01):pass
while active.is_set():time.sleep(0.01)
server.shutdown();server.server_close();thread.join();sys.exit(0)
