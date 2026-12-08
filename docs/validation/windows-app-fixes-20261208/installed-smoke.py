import pathlib,os,subprocess,json,hashlib,time,re
base=pathlib.Path(__file__).parent
repo=base.parent
out=base/'windows-fixes-20261208'
local=pathlib.Path(os.environ['LOCALAPPDATA'])
exe=local/'Programs/Trames/dev/trames.exe'
env=os.environ.copy()
for name in ['TRAMES_HOME','TRAMES_TRACE']:env.pop(name,None)
build=json.loads((exe.parent/'trames-build.json').read_text(encoding='utf-8-sig'))
assert build['channel']=='dev' and not build['dirty'],build
assert build['product_revision']=='67486d5b95e95de93bbaa327008ceaecb37cc074',build
assert build['runtime_revision']=='505bb385ce0d2bdd61b3251922dc3c00b34a1380',build
assert not subprocess.check_output(['git','-C',str(repo),'status','--porcelain'],text=True).strip()
def run(*args,timeout=125):
 p=subprocess.run([str(exe),*args],env=env,capture_output=True,timeout=timeout)
 result={'args':args,'code':p.returncode,'stdout':p.stdout.decode(errors='replace'),'stderr':p.stderr.decode(errors='replace')}
 print(json.dumps(result),flush=True)
 assert p.returncode==0,result
 return result
visible=base/'windows-support-20261208/visible'
result={'build':build}
try:
 run('env','stop','alpine-native')
 run('env','put','alpine-native',str(base/'windows-frame-clock-final'),'/tmp/trames-frame-clock-final','--executable')
 run('env','start','alpine-native')
 subprocess.run(['powershell','-NoProfile','-ExecutionPolicy','Bypass','-File',str(base/'windows-support-start-ui.ps1')],check=True,env=env)
 for _ in range(80):
  if (visible/'ready').exists():break
  if (visible/'error').exists():raise RuntimeError((visible/'error').read_text())
  time.sleep(.25)
 else:raise RuntimeError('Desktop presenter not ready')
 t=time.monotonic()
 frame=run('env','exec','alpine-native','--no-pty','--','/tmp/trames-frame-clock-final',timeout=40)
 frame['seconds']=round(time.monotonic()-t,3)
 frame['timestamps']=[int(x) for x in re.findall(r'milliseconds=(\d+)',frame['stdout'])]
 stamps=frame['timestamps']
 assert len(stamps)==8 and all(0<((b-a)&0xffffffff)<0x80000000 for a,b in zip(stamps,stamps[1:])),frame
 result['frame_clock']=frame
finally:
 (visible/'stop').write_text('Final installed dev smoke complete')
 time.sleep(1)
 subprocess.run(['powershell','-NoProfile','-Command',"Unregister-ScheduledTask -TaskName Trames-Support-20261208 -Confirm:$false -ErrorAction SilentlyContinue"],check=True,env=env)
 run('env','stop','alpine-native')
 run('env','stop','cts')
result['environments']=json.loads(run('env','list')['stdout'])
components={}
for label in ['stable','dev']:
 root=local/'Programs/Trames'/label
 components[label]={}
 for name in ['trames.exe','Trames.WinUI.exe','Trames.WinUI.dll','trames_win_gpu.dll','trames-build.json']:
  p=root/name
  components[label][name]={'sha256':hashlib.sha256(p.read_bytes()).hexdigest(),'bytes':p.stat().st_size}
 components[label]['build']=json.loads((root/'trames-build.json').read_text(encoding='utf-8-sig'))
previous=json.loads((out/'component-hashes.json').read_text())
assert components['stable']==previous['stable'],'Stable files changed'
result['stable_unchanged']=True
result['source_clean']=not subprocess.check_output(['git','-C',str(repo),'status','--porcelain'],text=True).strip()
assert result['source_clean']
(out/'installed-components.json').write_text(json.dumps(components,indent=2))
(out/'installed-smoke.json').write_text(json.dumps(result,indent=2))
print('PASS clean published dev, advancing native Wayland frames, stable unchanged, test guests stopped',flush=True)
