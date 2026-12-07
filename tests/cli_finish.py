#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise public Windows CLI against a fresh isolated registry and real WHPX."""
import argparse,hashlib,json,os,pathlib,subprocess,time,concurrent.futures,sys
p=argparse.ArgumentParser();p.add_argument('--exe',type=pathlib.Path,required=True);p.add_argument('--rootfs',type=pathlib.Path,required=True);p.add_argument('--output',type=pathlib.Path,required=True);a=p.parse_args();a.exe=a.exe.resolve();a.output=a.output.resolve();a.output.mkdir(exist_ok=False);registry=a.output/'registry';registry.mkdir();env=dict(os.environ,TRAMES_HOME=str(registry));name='cli-finish';results=[];complete=False
config='version=1\ndefault_environment="cli-finish"\n[defaults.resources]\ncpus=4\nmemory="1024MiB"\n[defaults.components]\nvulkan=false\n[defaults.display]\nwindows=false\n[defaults.network]\nmode="none"\n'
for c in ('clipboard','files','host_cli','host_exec','host_ui','mounts','ports'):config+='[defaults.interop.'+c+']\nenabled=false\n'
config+='[permission_defaults]\n'+''.join(c+'=false\n' for c in ('clipboard','files','host_cli','host_exec','host_ui','mounts','ports'))+'[permission_defaults.shares]\n';(registry/'config.toml').write_text(config)
def call(*args,data=b'',code=0,timeout=45):
 r=subprocess.run([str(a.exe),*args],input=data,capture_output=True,env=env,timeout=timeout);assert r.returncode==code,(args,r.returncode,r.stdout[-3000:],r.stderr[-3000:]);return r
def passed(name):results.append(name);print('PASS',name,flush=True)
def get():return json.loads(call('env','config','get',name).stdout)
def setting(key,value,*flags,code=0):return call('env','config','set',name,key,value,*flags,code=code)
try:
 call('env','create',name,'--rootfs',str(a.rootfs.resolve()),timeout=900);passed('create custom rootfs')
 original=get();revision=original['revision'];assert json.loads(call('env','config','get',name,'resources.cpus').stdout)==4
 preview=json.loads(setting('resources.cpus','2','--preview','--revision',revision).stdout);assert not preview['saved'] and get()==original
 updated=json.loads(setting('resources.cpus','2','--revision',revision).stdout);assert updated['saved'] and get()['config']['resources']['cpus']==2
 setting('resources.cpus','3','--revision',revision,code=1);assert get()['config']['resources']['cpus']==2
 for key,value in [('resources.cpus','0'),('display.windows','1'),('components.audio','true'),('environment.uuid','changed'),('resources.memory','bad')]:setting(key,value,code=1)
 setting('resources.cpus','4');passed('public config preview/save/types/immutable fields/stale revision')
 call('env','start',name);passed('resident start')
 cmd=['env','exec',name,'--no-pty','--','/bin/sh','-c']
 result=call(*cmd,'printf "output:中🚀\\n"; printf "separate-error\\n" >&2; exit 37',code=37);assert result.stdout=='output:中🚀\n'.encode() and result.stderr==b'separate-error\n';passed('separate Unicode stdout/stderr and exit status')
 data=bytes(range(256))*4096
 result=call('env','exec',name,'--no-pty','--','/bin/cat',data=data);assert result.stdout==data;passed('1 MiB binary stdin including NUL/Ctrl+C and EOF')
 result=call(*cmd,'printf "early-exit\\n"; exit',data=b'');assert result.stdout==b'early-exit\n'
 # A command must finish even while its original stdin pipe remains open and unread.
 proc=subprocess.Popen([str(a.exe),*cmd,'printf "stdin-open\\n"'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,env=env)
 try:
  assert proc.wait(timeout=15)==0;assert proc.stdout.read()==b'stdin-open\n'
 finally:
  proc.stdin.close()
  if proc.poll() is None:proc.kill();proc.wait()
 passed('exit cancels pending stdin read without pipe EOF')
 assert call(*cmd,'printf \"ignore-input\\n\"',data=data).stdout==b'ignore-input\n';passed('early exit preserves status with queued stdin')
 result=call('env','exec',name,'--cwd','/tmp','--env','EXACT=a b=$HOME;中🚀','--','/bin/sh','-c','printf "%s|%s" "$PWD" "$EXACT"');assert result.stdout=='/tmp|a b=$HOME;中🚀'.encode();passed('literal argv/environment and guest cwd')
 result=call('env','exec',name,'--','/does-not-exist',code=127);passed('ENOENT maps to shell status 127')
 result=call('env','exec',name,'--pty','--','/bin/sh','-c','test -t 0 && test -t 1 && test -t 2 && printf "guest-pty\\n"');assert b'guest-pty' in result.stdout;passed('explicit existing guest PTY')
 result=call('env','shell',name,'--no-pty',data=b'printf "shell-input\\n"\nexit 23\n',code=23);assert b'shell-input' in result.stdout;passed('shell stdin/EOF and exit 23')
 with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
  jobs=[pool.submit(call,*cmd,f'sleep 1; printf "parallel:{i}\\n"') for i in range(3)];assert [j.result().stdout for j in jobs]==[f'parallel:{i}\n'.encode() for i in range(3)]
 passed('three concurrent exec sessions')
 console=subprocess.run([sys.executable,str(pathlib.Path(__file__).with_name('cli_console.py')),'--exe',str(a.exe),'--registry',str(registry),'--environment',name,'--output',str(a.output/'native-console.json')],capture_output=True,env=env,timeout=120)
 (a.output/'native-console.stdout').write_bytes(console.stdout);(a.output/'native-console.stderr').write_bytes(console.stderr)
 assert console.returncode==0,(console.returncode,console.stdout,console.stderr)
 results.extend(json.loads((a.output/'native-console.json').read_text())['passed']);passed('owned Windows system console acceptance')
 before=get();updated=json.loads(setting('resources.cpus','2').stdout);assert updated['applies_on_restart'];setting('resources.cpus','4');passed('cold config save while resident runs')
 call(*cmd,'printf retained > /tmp/cli-finish-retained');call('env','stop',name);call('env','start',name);assert call('env','exec',name,'--','/bin/cat','/tmp/cli-finish-retained').stdout==b'retained';passed('stop/sync/restart persistence');complete=True
finally:
 try:call('env','stop',name)
 except Exception as error:print('cleanup',repr(error),flush=True)
 (a.output/'results.json').write_text(json.dumps({'runner_sha256':hashlib.sha256(a.exe.read_bytes()).hexdigest(),'rootfs_sha256':hashlib.sha256(a.rootfs.read_bytes()).hexdigest(),'passed':results,'complete':complete},ensure_ascii=False,indent=2)+'\n')
