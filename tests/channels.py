#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate the two installed channels directly; no cloned registry or deployment."""
import argparse,hashlib,json,os,pathlib,subprocess,uuid
p=argparse.ArgumentParser();p.add_argument('--output',type=pathlib.Path,required=True);p.add_argument('--environment',default='alpine-native');a=p.parse_args();a.output.mkdir(parents=True,exist_ok=True)
local=pathlib.Path(os.environ['LOCALAPPDATA']);apps=local/'Programs/Trames';env=dict(os.environ);env.pop('TRAMES_HOME',None)
stable=apps/'stable/trames.exe';dev=apps/'dev/trames.exe'
def call(exe,*args,code=0,data=None,timeout=60):
 r=subprocess.run([str(exe),*args],env=env,input=data,capture_output=True,timeout=timeout)
 assert r.returncode==code,(args,r.returncode,r.stdout[-2000:],r.stderr[-2000:]);return r
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
def stable_fingerprint():
 files=[p for p in (apps/'stable').rglob('*') if p.is_file()]
 files += [p for p in (local/'Trames/environments').rglob('*.toml') if p.is_file()]
 return {str(p):sha(p) for p in files}
before=stable_fingerprint();passed=[]
s=json.loads(call(stable,'env','list').stdout);d=json.loads(call(dev,'env','list').stdout)
assert os.path.samefile(s['registry'],local/'Trames');assert os.path.samefile(d['registry'],local/'TramesDev')
assert d['channel']=='dev';assert '(dev)' in call(dev,'--version').stdout.decode();passed.append('default stable/dev data roots and dev version identity')
srow=next(x for x in s['environments'] if x['config']['environment']['name']==a.environment)
drow=next(x for x in d['environments'] if x['config']['environment']['name']==a.environment)
assert not os.path.samefile(srow['path'],drow['path']);assert srow['control']!=drow['control'];passed.append('separate stores and resident control endpoints')
marker='/tmp/trames-dev-channel-'+uuid.uuid4().hex
call(dev,'env','start',a.environment)
command='printf "dev-channel:中🚀\\n"; printf "dev-retained" > '+marker
assert call(dev,'env','exec',a.environment,'--no-pty','--','/bin/sh','-c',command).stdout=='dev-channel:中🚀\n'.encode()
call(dev,'env','stop',a.environment);call(dev,'env','start',a.environment)
assert call(dev,'env','exec',a.environment,'--no-pty','--','/bin/cat',marker).stdout==b'dev-retained'
call(dev,'env','exec',a.environment,'--no-pty','--','/bin/rm',marker);call(dev,'env','stop',a.environment)
passed.append('installed dev resident exec, Unicode and stop/restart persistence')
assert call(stable,'env','run',a.environment,'--no-pty','--','/bin/sh','-c','test ! -e '+marker+'; printf stable-channel').stdout==b'stable-channel'
assert stable_fingerprint()==before;passed.append('stable application and environment settings preserved during dev mutation')
records={'passed':passed,'stable_exe_sha256':sha(stable),'dev_exe_sha256':sha(dev),'stable_registry':s['registry'],'dev_registry':d['registry'],'stable_revision':srow['revision'],'dev_environments':[x['config']['environment']['name'] for x in d['environments']]}
(a.output/'results.json').write_text(json.dumps(records,ensure_ascii=False,indent=2)+'\n');print(json.dumps(records,ensure_ascii=False,indent=2))
