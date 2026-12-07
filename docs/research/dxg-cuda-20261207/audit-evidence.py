#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Recheck research evidence; never count native CUDA as guest success."""
import argparse,tarfile,tempfile,json,hashlib
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('--archive',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
with tempfile.TemporaryDirectory() as folder:
 root=Path(folder)
 with tarfile.open(a.archive) as tar:
  for m in tar:
   assert m.isfile() and not Path(m.name).is_absolute() and '..' not in Path(m.name).parts
   dst=root/m.name;dst.parent.mkdir(parents=True,exist_ok=True);dst.write_bytes(tar.extractfile(m).read())
 def read(name):return json.loads((root/name).read_text(encoding='utf-8-sig'))
 sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
 files=read('manifest.json')['files'];assert set(files)=={f.relative_to(root).as_posix() for f in root.rglob('*') if f.is_file() and f!=root/'manifest.json'}
 for name,digest in files.items():assert sha(root/name)==digest,name
 cuda=read('native-cuda.json');assert cuda['vector_add'] and cuda['elements_verified']==128 and all(rc==0 for rc in cuda['calls'].values())
 kmt=read('native-kmt.json');luid=int.from_bytes(bytes.fromhex(cuda['device_luid_hex']),'little');gpu=next(x for x in kmt['adapters'] if (x['luid_low'] | ((x['luid_high']&0xffffffff)<<32))==luid);assert gpu['vendor']==0x10de and not gpu['software'] and gpu['adapter_flags']&1
 physical=[x for x in kmt['adapters'] if not x['software'] and x['adapter_flags']&1]
 assert len(physical)==2
 for x in physical:
  assert all(x[key]=='0x00000000' for key in ['open','query_adapter_type','create_device','create_paging_queue','create_monitored_fence','destroy_paging_queue','destroy_monitored_fence','destroy_device','close_adapter'])
  assert x['paging_fence_cpu_mapping'] and x['sync_fence_cpu_mapping']
 baseline=read('guest-baseline/results.json');plan=read('guest-build.json');post=read('post-research.json');assert sha(root/'probes/dxg-guest-probe.c')==plan['source_sha256'] and baseline['inputs']['probe']==plan['binary_sha256']
 calls=baseline['calls'][-2:];assert all(c['code']==0 and 'dxg_open=-1 errno=2' in c['stdout'] for c in calls)
 assert 'cuDriverGetVersion=304' in calls[0]['stdout'] and 'cuInit=304' in calls[0]['stdout']
 assert 'cuDriverGetVersion=0 version=13030' in calls[1]['stdout'] and 'cuInit=100' in calls[1]['stdout'] and 'cuDeviceGetCount=3' in calls[1]['stdout']
 assert baseline['runner_sha256']==post['cli_sha256']=='637ed1021e125b0480a4525b2f7e7f19e056eba8f276c0ac0868bd260f13d886'
 assert len(post['regular_environments'])==1 and post['regular_environments'][0]['running'] is False and post['regular_environments'][0]['revision']=='74422caeceba1928071e46454760e2b94f1c8e30843684dadcb7893258f64f1c'
 report={'files_verified':len(files),'native_cuda_driver_version':cuda['driver_api_version'],'native_vector_add_elements':128,'native_cuda_luid_low':gpu['luid_low'],'native_kmt_physical_adapters':[x['name'] for x in physical],'guest_driver_version_query':'passed','guest_cuda_initialization':'CUDA_ERROR_NO_DEVICE (100); unsupported baseline','guest_cuda_supported':False,'loader_error':'CUDA_ERROR_OPERATING_SYSTEM (304)','production_changed':False}
 a.output.write_text(json.dumps(report,indent=2)+'\n');print(json.dumps(report))
