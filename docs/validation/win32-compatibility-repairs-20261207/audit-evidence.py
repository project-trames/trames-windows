#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Audit frozen Windows repair XML/QPA, inputs, runner snapshots and overlays."""
import argparse,hashlib,json,re,tarfile,tempfile,subprocess,sys
from pathlib import Path
from collections import Counter
import xml.etree.ElementTree as ET
p=argparse.ArgumentParser(description=__doc__);p.add_argument('--directory',type=Path);p.add_argument('--archive',type=Path);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
temporary=None
if a.archive:
 temporary=tempfile.TemporaryDirectory();root=Path(temporary.name)
 with tarfile.open(a.archive) as t:
  for m in t:
   path=Path(m.name)
   assert m.isfile() and not path.is_absolute() and '..' not in path.parts
   target=root/path;target.parent.mkdir(parents=True,exist_ok=True);target.write_bytes(t.extractfile(m).read())
else:root=a.directory
assert root
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
manifest=json.loads((root/'manifest.json').read_text())
for name,digest in manifest['files'].items():assert sha(root/name)==digest,name
assert {p.relative_to(root).as_posix() for p in root.rglob('*') if p.is_file() and p!=root/'manifest.json'}==set(manifest['files'])
published=json.loads((root/'inputs/published-source.json').read_text())
for key,entry in published.items():
 for name,digest in entry['sha256'].items():assert sha(root/'sources'/key/name)==digest,(key,name)
inventory=json.loads((root/'inputs/inventory.json').read_text());binary_hashes={g['suite']:g['sha256'] for g in inventory['groups']}
baseline=json.loads((root/'baseline/comparison.json').read_text());details=baseline['details'];old={(d['suite'],d['case']):dict(d['trames']) for d in details};native={(d['suite'],d['case']):d['native']['status'] for d in details};default={k:dict(v) for k,v in old.items()}
snapshots=json.loads((root/'runner-snapshots.json').read_text())
accepted=['gvisor-whpx-release-retry','gvisor-whpx-eternal-release','gvisor-whpx-processvm-release','gvisor-repair-final-focused','gvisor-repair-network-v4','gvisor-repair-regression']
xml_cases=0
run_reports={}
def apply(name,view,require_pass=False):
 global xml_cases
 folder=root/'runs'/name;plan=json.loads((folder/'plan.json').read_text());rows=json.loads((folder/'results.json').read_text());requested={(s['name'],c) for s in plan['suites'] for c in s['cases']}
 assert requested=={(r['suite'],r['case']) for r in rows}
 assert len(rows)==len(requested)
 for s in plan['suites']:assert s['sha256']==binary_hashes[s['name']]
 if name.startswith('gvisor-repair'):
  assert plan['runner_sha256']==json.loads((root/'validated-source.json').read_text())['runner_sha256']
  assert plan['harness_sha256'] in snapshots,name
  assert sha(root/snapshots[plan['harness_sha256']])==plan['harness_sha256']
  for file,h in plan['original_harness_sha256'].items():assert sha(root/'inputs/harness'/file)==h
 parsed={}
 for row in rows:
  key=(row['suite'],row['case']);assert key in view
  if require_pass:assert row['status']=='passed',(name,key,row['status'])
  if row['status'] in {'passed','skipped','failed'}:
   stem=row['log_stem'];xml=folder/'logs'/(stem+'.xml')
   if stem not in parsed:
    parsed[stem]={}
    for tc in ET.parse(xml).iter('testcase'):
     case=tc.attrib['classname']+'.'+tc.attrib['name'];status='failed' if tc.findall('failure') else 'skipped' if tc.findall('skipped') or tc.attrib.get('status')=='notrun' else 'passed';parsed[stem][case]=status
   assert parsed[stem][row['case']]==row['status'],(name,key)
   if require_pass:assert row['code']==0
   xml_cases+=1
  view[key]=dict(row,validation_run=name,runner_sha256=plan['runner_sha256'])
 run_reports[name]={'cases':len(rows),'counts':dict(Counter(r['status'] for r in rows)),'runner_sha256':plan['runner_sha256'],'memory_mib':plan['memory_mib'],'timeout':plan['timeout']}
for name in accepted:apply(name,default,name.startswith('gvisor-repair'))
compat={k:dict(v) for k,v in default.items()};apply('gvisor-repair-guards-v2',compat,True)
assert all(default[k]['status']=='passed' for k,v in old.items() if v['status']=='passed'),'previous pass was downgraded'
assert all(default[k]['status']=='passed' for k,v in old.items() if v['status']=='passed' and native[k]=='failed'),'native-failed Trames passes were changed'
cts={}
for device in ['NVIDIA','Intel']:
 folder=root/'runs'/('cts-repair-'+device);plan=json.loads((folder/'plan.json').read_text());report=json.loads((folder/'results.json').read_text());assert report['complete'] and not report['infrastructure_error'];assert plan['cts_binary_sha256']=='5c1b468821a69dbb172043189553aaf7f77e2618e331a5e9e3ffdb50a1242f9c';assert sha(root/'tools/windows_vulkan_cts.py')==plan['harness_sha256'];assert plan['runner_sha256']==json.loads((root/'validated-source.json').read_text())['runner_sha256']
 found={}
 for file in folder.glob('*.qpa'):
  text=file.read_text();assert len(re.findall(r'#beginTestCaseResult ',text))==len(re.findall(r'#endTestCaseResult',text))
  for m in re.finditer(r'(<TestCaseResult.*?</TestCaseResult>)',text,re.S):
   node=ET.fromstring(m[1]);case=node.attrib['CasePath'];assert case not in found;found[case]=node.find('Result').attrib['StatusCode']
 assert set(found)==set(plan['cases']) and len(found)==len(report['cases'])==1601
 assert all(found[c['case']]==c['status'] for c in report['cases'])
 cts[device]={'cases':len(found),'counts':dict(Counter(found.values()))}
a.output.mkdir(parents=True,exist_ok=True)
image_report=a.output/'intel-image-comparison.json'
subprocess.run([sys.executable,str(root/'tools/compare-cts-images.py'),'--native',str(root/'native-cts/oracle-images/intel.qpa'),'--guest',str(root/'runs/cts-intel-images/results.qpa'),'--output',str(image_report)],check=True,capture_output=True)
images=json.loads(image_report.read_text())
assert images==json.loads((root/'tools/cts-intel-image-comparison.json').read_text())
deployment=json.loads((root/'deployment/repair-deployment.json').read_text())
assert deployment['cli_sha256']==json.loads((root/'validated-source.json').read_text())['runner_sha256']
assert deployment['regular_environments']==json.loads((root/'predeployment-state.json').read_text())['regular_environments']
post=json.loads((root/'deployment/post-smoke-state.json').read_text())
assert post['regular_environments']==deployment['regular_environments'] and post['cli_sha256']==deployment['cli_sha256']
for device in ['NVIDIA','Intel']:
 folder=root/'runs'/('cts-repair-deployed-'+device);plan=json.loads((folder/'plan.json').read_text());report=json.loads((folder/'results.json').read_text())
 assert plan['runner_sha256']==deployment['cli_sha256'] and plan['icd_sha256']==deployment['icd_sha256']['amd64/glibc/libtrames_vulkan_icd.so']
 found={}
 for file in folder.glob('*.qpa'):
  for m in re.finditer(r'(<TestCaseResult.*?</TestCaseResult>)',file.read_text(),re.S):
   node=ET.fromstring(m[1]);assert node.attrib['CasePath'] not in found;found[node.attrib['CasePath']]=node.find('Result').attrib['StatusCode']
 assert set(found)==set(plan['cases']) and len(found)==23
 assert report['complete'] and not report['infrastructure_error'] and all(found[c['case']]==c['status'] for c in report['cases'])
 assert dict(Counter(found.values()))=={'Pass':22,'NotSupported':1}
source=json.loads((root/'native-source/transport-manifest.json').read_text());match=json.loads((root/'native-source/linux-source-match.json').read_text())
assert source['archive_sha256']==match['transport_archive_sha256'] and len(source['files'])==match['matched_original_cts_tree_files']
np=[d for d in details if d['native']['status']=='passed']
counts=lambda v:dict(Counter(r['status'] for r in v.values()))
summary={'files_verified':len(manifest['files']),'xml_rows_checked':xml_cases,'cases':len(default),'default_counts':counts(default),'compat_counts':counts(compat),'default_on_native_passed':dict(Counter(default[(d['suite'],d['case'])]['status'] for d in np)),'compat_on_native_passed':dict(Counter(compat[(d['suite'],d['case'])]['status'] for d in np)),'previous_passes_preserved':sum(v['status']=='passed' for v in old.values()),'previous_native_failed_passes_preserved':sum(v['status']=='passed' and native[k]=='failed' for k,v in old.items()),'runs':run_reports,'cts':cts,'intel_images':images['summary'],'deployed_gpu_info':{'NVIDIA':{'Pass':22,'NotSupported':1},'Intel':{'Pass':22,'NotSupported':1}},'native_cts_sources_verified':len(source['files'])}
a.output.mkdir(parents=True,exist_ok=True);(a.output/'summary.json').write_text(json.dumps(summary,indent=2)+'\n');(a.output/'default-results.json').write_text(json.dumps(list(default.values()),indent=2)+'\n');(a.output/'compat-results.json').write_text(json.dumps(list(compat.values()),indent=2)+'\n');print(json.dumps({k:v for k,v in summary.items() if k!='runs'},ensure_ascii=False))
