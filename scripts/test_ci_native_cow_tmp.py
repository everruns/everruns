#!/usr/bin/env python3
"""Control-path tests with fake Linux tools; positive XFS proof belongs to CI."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().with_name("ci-native-cow-tmp.sh")
UUID = "11111111-2222-4333-8444-555555555555"
FAKE = r'''#!/usr/bin/env python3
import json,os,sys
from pathlib import Path
name=Path(sys.argv[0]).name
state=Path(os.environ['FAKE_STATE'])
log=Path(os.environ['FAKE_LOG'])
args=sys.argv[1:]
with log.open('a') as f:f.write(name+' '+(' '.join(args))+'\n')
if name=='uname':print('Linux')
elif name=='mkfs.xfs':pass
elif name=='findmnt':
 if not state.exists():raise SystemExit(1)
 data=json.loads(state.read_text());uuid=data['uuid']
 if os.environ.get('FAKE_WRONG_UUID'):uuid='aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee'
 print('xfs '+uuid+(' /dev/loop97' if 'FSTYPE,UUID,SOURCE' in args else ''))
elif name=='sudo':
 cmd,*args=args
 if cmd=='mount':state.write_text(json.dumps({'mount':args[-1],'uuid':'11111111-2222-4333-8444-555555555555'}))
 elif cmd=='umount':
  data=json.loads(state.read_text());path=Path(data['mount'])
  assert path.is_relative_to(Path(os.environ['FAKE_SCOPE'])) and str(path)==args[-1]
  (path/'tmp').rmdir();state.unlink()
 elif cmd=='losetup':print('/dev/loop97')
 elif cmd in ('chown','apt-get'):pass
 else:raise SystemExit('unexpected fake command')
else:raise SystemExit('unexpected fake tool')
'''

class FixtureTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory(prefix="native fixture ")
        self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name)
        tools=self.root/'bin';tools.mkdir()
        for name in ['uname','sudo','findmnt','mkfs.xfs']:
            path=tools/name;path.write_text(FAKE);path.chmod(0o700)
        runner=self.root/'runner';runner.mkdir()
        output=self.root/'environment';output.touch()
        self.env={**os.environ,'PATH':str(tools)+os.pathsep+os.environ['PATH'],
                  'RUNNER_TEMP':str(runner),'GITHUB_ENV':str(output),
                  'FAKE_SCOPE':str(self.root),'FAKE_STATE':str(self.root/'state'),
                  'FAKE_LOG':str(self.root/'calls')}
    def run_script(self,mode,ok=True):
        result=subprocess.run(['bash',str(SCRIPT),mode],env=self.env,capture_output=True,text=True,timeout=10)
        self.assertEqual(result.returncode==0,ok,result.stderr)
        return result
    def setup_fixture(self):
        self.run_script('setup')
        values=dict(line.split('=',1) for line in Path(self.env['GITHUB_ENV']).read_text().splitlines())
        self.env.update(values)
        return Path(values['NATIVE_TEST_ROOT'])
    def test_setup_and_exact_cleanup_reset_tmp_for_later_actions(self):
        root=self.setup_fixture()
        self.assertEqual((root/'fs.img').stat().st_size,8<<30)
        self.assertEqual(self.env['NATIVE_TEST_UUID'],UUID)
        self.assertTrue(Path(self.env['TMPDIR']).is_dir())
        self.run_script('cleanup')
        self.assertFalse(root.exists())
        self.assertTrue(Path(self.env['GITHUB_ENV']).read_text().endswith('TMPDIR='+self.env['RUNNER_TEMP']+'\n'))
    def test_changed_mount_identity_never_unmounts_or_removes_the_image(self):
        root=self.setup_fixture()
        before=Path(self.env['FAKE_LOG']).read_text()
        self.env['FAKE_WRONG_UUID']='1'
        self.run_script('cleanup',False)
        added=Path(self.env['FAKE_LOG']).read_text()[len(before):]
        self.assertNotIn('sudo umount',added)
        self.assertTrue((root/'fs.img').exists())
        del self.env['FAKE_WRONG_UUID']
        self.run_script('cleanup')
    def test_foreign_root_is_refused_before_any_privileged_command(self):
        root=self.setup_fixture()
        self.env['NATIVE_TEST_ROOT']=str(self.root)
        before=Path(self.env['FAKE_LOG']).read_text()
        self.run_script('cleanup',False)
        added=Path(self.env['FAKE_LOG']).read_text()[len(before):]
        self.assertNotIn('sudo ',added)
        self.assertNotIn('findmnt ',added)
        self.env['NATIVE_TEST_ROOT']=str(root)
        self.run_script('cleanup')

if __name__=='__main__':unittest.main()
