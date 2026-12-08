from pathlib import Path
import os,subprocess,json,hashlib,time
base=Path(__file__).parent;repo=base.parent;out=base/'windows-firefox-followup-20261208';local=Path(os.environ['LOCALAPPDATA']);exe=local/'Programs/Trames/dev/trames.exe';env=os.environ.copy()
for k in ['TRAMES_HOME','TRAMES_TRACE','TRAMES_VULKAN_TRACE']:env.pop(k,None)
build=json.loads((exe.parent/'trames-build.json').read_text(encoding='utf-8-sig'))
assert build['product_revision']=='e6eb27d19b1b38dd1a8814a04e33f781612fb48c' and build['runtime_revision']=='599c5467ee46d5a96022a550d6ab06ea1706917c' and build['channel']=='dev' and not build['dirty'],build
for r in [repo,repo/'runtime']:assert not subprocess.check_output(['git','-C',str(r),'status','--porcelain'],text=True).strip()
mesa=exe.parent/'guest/amd64/musl';record=json.loads((mesa/'mesa-build.json').read_text())
for name,sha in record['files'].items():assert hashlib.sha256((mesa/name).read_bytes()).hexdigest()==sha
assert hashlib.sha256((mesa/'Notices/Mesa/build-guest-mesa.py').read_bytes()).hexdigest()==record['recipe_sha256']
accepted=json.loads((out/'accept.json').read_text())['candidate_source_sha256']
for n,sha in accepted.items():assert hashlib.sha256((repo/n).read_bytes().replace(b'\r\n',b'\n')).hexdigest()==sha,n
result={'build':build,'mesa_files':record['files'],'source_clean':True}
result['accepted_production_source_sha256']=accepted
def run(*args,timeout=125):
 t=time.monotonic();p=subprocess.run([str(exe),*args],env=env,capture_output=True,timeout=timeout)
 r={'args':args,'code':p.returncode,'seconds':round(time.monotonic()-t,3),'stdout':p.stdout.decode(errors='replace'),'stderr':p.stderr.decode(errors='replace')}
 assert p.returncode==0,r
 return r
visible=base/'windows-support-20261208/visible'
try:
 run('env','start','alpine-native')
 result['egl']=run('env','exec','alpine-native','--no-pty','--','/usr/lib/firefox/glxtest','--wayland',timeout=90)
 assert 'zink Vulkan' in result['egl']['stdout'] and 'RTX 4070 SUPER' in result['egl']['stdout'],result['egl']
 subprocess.run(['powershell','-NoProfile','-ExecutionPolicy','Bypass','-File',str(base/'windows-support-start-ui.ps1')],env=env,check=True)
 for _ in range(100):
  if (visible/'ready').exists():break
  time.sleep(.25)
 else:raise RuntimeError('presenter not ready')
 result['vkcube']=run('env','exec','alpine-native','--no-pty','--','vkcube','--wsi','wayland','--width','320','--height','240','--c','60',timeout=40)
 result['vkcube']['guest_frames_requested']=60
 print('Passed installed clean dev EGL/RTX and 60 Vulkan frames',flush=True)
finally:
 (visible/'stop').write_text('Installed dev verified')
 subprocess.run(['powershell','-NoProfile','-Command','Unregister-ScheduledTask -TaskName Trames-Support-20261208 -Confirm:$false -ErrorAction SilentlyContinue'],env=env,check=True)
 result['shutdown']=run('env','stop','alpine-native')
result['environments']=json.loads(run('env','list')['stdout'])
assert all(not e['running'] for e in result['environments']['environments'])
components={}
for label in ['stable','dev']:
 root=local/'Programs/Trames'/label;components[label]={}
 for name in ['trames.exe','Trames.WinUI.exe','Trames.WinUI.dll','trames_win_gpu.dll','trames-build.json','guest/amd64/musl/libEGL.so.1','guest/amd64/musl/libgallium-25.1.9.so','guest/amd64/musl/mesa-build.json']:
  p=root/name
  if p.exists():components[label][name]={'sha256':hashlib.sha256(p.read_bytes()).hexdigest(),'bytes':p.stat().st_size}
 components[label]['build']=json.loads((root/'trames-build.json').read_text(encoding='utf-8-sig'))
assert components['stable']==json.loads((base/'windows-firefox-gpu-20261208/components.json').read_text())['stable'],'Stable changed'
result['stable_unchanged']=True
(out/'installed-components.json').write_text(json.dumps(components,indent=2))
(out/'installed-smoke.json').write_text(json.dumps(result,indent=2))
print(json.dumps({'build':build,'egl':result['egl'],'vkcube':result['vkcube'],'stable_unchanged':True,'guests_stopped':True}),flush=True)
