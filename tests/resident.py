# SPDX-License-Identifier: GPL-3.0-or-later
import concurrent.futures,json,pathlib,subprocess,sys,uuid
sys.stdout.reconfigure(encoding='utf-8')
import argparse
parser=argparse.ArgumentParser();parser.add_argument('--exe',type=pathlib.Path,required=True);parser.add_argument('--environment',required=True);options=parser.parse_args()
exe=options.exe
name=options.environment
def run(*args,code=0,timeout=45):
    p=subprocess.run([str(exe),*args],stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=timeout)
    assert p.returncode==code,(args,p.returncode,p.stdout.decode('utf-8','replace'),p.stderr.decode('utf-8','replace'))
    return p.stdout
run('env','stop',name)
print(run('env','start',name).decode(),flush=True)
snapshot=json.loads(run('_manager','snapshot'));row=next(r for r in snapshot['environments'] if r['config']['environment']['name']==name)
assert row['running'];owner=json.loads((pathlib.Path(row['path'])/'owner.json').read_text());assert owner['version']==1
out=run('env','exec',name,'--','/bin/sh','-c',"printf 'resident:中🚀\\n'; printf 'stderr-ok\\n' >&2; exit 37",code=37)
assert out=='resident:中🚀\n'.encode(),out
print('PASS original HostSpawn stdout/stderr and exit 37',flush=True)
with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
    jobs=[pool.submit(run,'env','exec',name,'--','/bin/sh','-c',f"sleep 1; printf 'parallel:{i}\\n'") for i in range(3)]
    assert [job.result() for job in jobs]==[f'parallel:{i}\n'.encode() for i in range(3)]
print('PASS three simultaneous original guest process requests',flush=True)
path='/root/trames-resident-'+uuid.uuid4().hex
run('env','exec',name,'--','/bin/sh','-c',f"printf 'retained-store\\n' > {path}")
run('env','stop',name)
assert not json.loads(run('_manager','snapshot'))['environments'][0]['running']
run('env','start',name)
assert run('env','exec',name,'--','/bin/cat',path)==b'retained-store\n'
run('env','exec',name,'--','/bin/rm',path)
print('PASS graceful stop, store sync, restart and persistence',flush=True)
print(json.dumps({'pid':owner['pid'],'created':owner['created'],'control':row['control']},ensure_ascii=False),flush=True)
# Keep this new environment running for the authorized Wayland presentation test.
