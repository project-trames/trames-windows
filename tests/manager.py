# SPDX-License-Identifier: GPL-3.0-or-later
import json,pathlib,subprocess,sys
sys.stdout.reconfigure(encoding='utf-8')
import argparse
parser=argparse.ArgumentParser();parser.add_argument('--exe',type=pathlib.Path,required=True);parser.add_argument('--environment',required=True);options=parser.parse_args()
e=options.exe
def call(args,input=None,ok=True):
 p=subprocess.run([str(e),*args],input=None if input is None else json.dumps(input).encode(),stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=30)
 if ok:assert p.returncode==0,(args,p.stdout,p.stderr)
 else:assert p.returncode!=0,(args,p.stdout,p.stderr)
 return p

def row():return next(r for r in json.loads(call(['_manager','snapshot']).stdout)['environments'] if r['config']['environment']['name']==options.environment)
a=row();identity=a['config']['environment'].copy();old=a['config']['resources']['cpus']
request={'version':1,'revision':a['revision'],'changes':{'resources.cpus':2,'display.windows':True}}
preview=json.loads(call(['_manager','validate',a['path']],request).stdout);assert any(c['path']=='resources.cpus' for c in preview['changes'])
assert row()['revision']==a['revision'],'preview mutated configuration'
b=json.loads(call(['_manager','save',a['path']],request).stdout);assert b['config']['resources']['cpus']==2
assert b['config']['environment']==identity
call(['_manager','save',a['path']],request,False)
assert row()['config']['resources']['cpus']==2
for changes in [{'resources.cpus':0},{'display.windows':1},{'environment.uuid':'changed'},{'components.audio':True}]:
 call(['_manager','save',a['path']],{'version':1,'revision':b['revision'],'changes':changes},False)
call(['_manager','save',a['path']],{'version':1,'revision':b['revision'],'changes':{'resources.cpus':old}})
assert row()['config']['resources']['cpus']==old
print('PASS cold preview, original manifest validation, JSON types, immutable identity and stale revision rejection; original CPU setting restored',flush=True)
