#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Recheck frozen CLI evidence without launching an environment."""
import argparse,hashlib,json,tarfile,tempfile,re,xml.etree.ElementTree as ET
from pathlib import Path
from collections import Counter
p=argparse.ArgumentParser();p.add_argument('--archive',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
with tempfile.TemporaryDirectory() as tmp:
 root=Path(tmp)
 with tarfile.open(a.archive) as t:
  for m in t:
   assert m.isfile() and not Path(m.name).is_absolute() and '..' not in Path(m.name).parts
   dst=root/m.name;dst.parent.mkdir(parents=True,exist_ok=True);dst.write_bytes(t.extractfile(m).read())
 sha=lambda x:hashlib.sha256(x.read_bytes()).hexdigest()
 manifest=json.loads((root/'manifest.json').read_text())['files']
 assert set(manifest)=={f.relative_to(root).as_posix() for f in root.rglob('*') if f.is_file() and f!=root/'manifest.json'}
 for name,digest in manifest.items():assert sha(root/name)==digest,name
 source=json.loads((root/'tools/cli-published-source.json').read_text())
 for key,entry in source.items():
  for name,digest in entry['sha256'].items():assert sha(root/'sources'/key/name)==digest,(key,name)
 report=json.loads((root/'cli-finish-final-summary.json').read_text());final=json.loads((root/'runs/cli-finish-final/results.json').read_text());deploy=json.loads((root/'cli-finish-deployment.json').read_text());post=json.loads((root/'post-smoke.json').read_text())
 assert report['complete'] and final['complete'] and report['checks_passed']==final['passed']
 assert report['runner_sha256']==final['runner_sha256']==deploy['cli_sha256']==post['cli_sha256']=='637ed1021e125b0480a4525b2f7e7f19e056eba8f276c0ac0868bd260f13d886'
 assert source['windows']['revision']==deploy['product'] and source['runtime']['revision']==deploy['runtime']
 assert deploy['regular_environments']==post['environments']
 assert len(report['native_console']['passed'])==5 and report['original_regressions']==['manager','resident']
 for name in ['manager','resident']:assert 'PASS' in (root/'runs/cli-finish-final'/(name+'-regression.log')).read_text()
 assert '9 passed; 0 failed' in (root/'logs/cli-finish-host-tests.log').read_text()
 assert '8 passed; 0 failed; 1 ignored' in (root/'logs/cli-finish-v6-tests.log').read_text()
 for name in ['cli-finish-apple-tests.log','cli-finish-host-apple-tests.log','cli-finish-host-linux-check.log','cli-finish-host-apple-clippy.log','cli-finish-linux-check.log','cli-finish-apple-clippy.log']:
  text=(root/'mac-checks'/name).read_text();assert 'error:' not in text and ('Finished ' in text),name
 devices={}
 for device in ['NVIDIA','Intel']:
  folder=root/'runs'/('cts-cli-finish-'+device);plan=json.loads((folder/'plan.json').read_text());assert plan['runner_sha256']==deploy['cli_sha256'];rows={}
  for f in folder.glob('*.qpa'):
   for m in re.finditer(r'(<TestCaseResult.*?</TestCaseResult>)',f.read_text(),re.S):
    node=ET.fromstring(m[1]);name=node.attrib['CasePath'];assert name not in rows;rows[name]=node.find('Result').attrib['StatusCode']
  assert set(rows)==set(plan['cases']) and len(rows)==23 and dict(Counter(rows.values()))=={'Pass':22,'NotSupported':1};devices[device]=dict(Counter(rows.values()))
 result={'files_verified':len(manifest),'sources':{k:v['revision'] for k,v in source.items()},'cli_sha256':deploy['cli_sha256'],'final_cli_check_markers':len(final['passed']),'native_console_assertions':5,'original_regressions':report['original_regressions'],'gpu_info':devices,'regular_environments':post['environments']}
 a.output.write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n');print(json.dumps(result,ensure_ascii=False))
