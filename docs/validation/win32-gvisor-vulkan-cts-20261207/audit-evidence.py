from pathlib import Path
import argparse,collections,hashlib,json,sys,tarfile,xml.etree.ElementTree as ET

parser=argparse.ArgumentParser(description='Verify archived Windows gVisor XML and Vulkan CTS QPA evidence')
parser.add_argument('--archive',type=Path,required=True)
parser.add_argument('--output',type=Path,required=True)
args=parser.parse_args()
base=args.output.resolve();base.mkdir(parents=True,exist_ok=True)
archive=args.archive.resolve()
root=base/'evidence';root.mkdir(exist_ok=True)
with tarfile.open(archive,'r:gz') as source:
    for member in source:
        target=(root/member.name).resolve();target.relative_to(root.resolve())
        if not member.isfile():raise RuntimeError('Unexpected evidence type: '+member.name)
        target.parent.mkdir(parents=True,exist_ok=True);target.write_bytes(source.extractfile(member).read())
read=lambda p:json.loads(p.read_text(encoding='utf-8-sig'))
manifest=read(root/'manifest.json')
for name,item in manifest['files'].items():
    data=(root/name).read_bytes()
    assert len(data)==item['bytes'] and hashlib.sha256(data).hexdigest()==item['sha256'],name
sys.path.insert(0,str(root/'original-harness'))
from chunks import xml_rows
from run import digest
harness_hashes={hashlib.sha256(p.read_bytes()).hexdigest() for p in (root/'execution').glob('*.py')}
inventory=read(root/'inputs/inventory.json')
expected={(g['suite'],c) for g in inventory['groups'] for c in g['enabled']}
all_rows=[];all_suites=[];checked_xml=0;reused=0;plans=[]
for worker in sorted((root/'gvisor-whpx-shards').glob('worker-*')):
    plan=read(worker/'plan.json');rows=read(worker/'results.json');summary=read(worker/'summary.json')
    assert summary['complete'] and plan['harness_sha256'] in harness_hashes
    for name,value in plan['original_harness_sha256'].items():
        assert hashlib.sha256((root/'original-harness'/name).read_bytes()).hexdigest()==value
    selection={(g['name'],c) for g in plan['suites'] for c in g['cases']}
    assert selection=={(x['suite'],x['case']) for x in rows} and len(rows)==len(selection)
    assert dict(collections.Counter(x['status'] for x in rows))==summary['counts']
    chunks=collections.defaultdict(list)
    for row in rows:chunks[row['log_stem']].append(row)
    for stem,chunk in chunks.items():
        proven=[r for r in chunk if r['status'] in ['passed','failed','skipped','fixture_failed','not_applicable_guest_abi']]
        if not proven:continue
        assert len(proven)==len(chunk)
        xml=worker/'logs'/(stem+'.xml');stderr=worker/'logs'/(stem+'.stderr')
        parsed=xml_rows(xml,chunk[0]['code'],[r['case'] for r in chunk],stderr)
        assert parsed is not None,(worker,stem)
        lookup={r['case']:r for r in parsed}
        for row in chunk:
            wanted='passed' if row['status']=='not_applicable_guest_abi' else row['status']
            assert lookup[row['case']]['status']==wanted,(worker,stem,row['case'])
        checked_xml+=len(chunk)
    reused+=sum('reused_from' in r for r in rows)
    all_rows.extend(dict(r,evidence_worker=str(worker.relative_to(root))) for r in rows)
    all_suites.extend(plan['suites']);plans.append(plan)
assert expected=={(r['suite'],r['case']) for r in all_rows} and len(all_rows)==len(expected)==14606
assert len({g['name'] for g in all_suites})==len(all_suites)==260
assert len({p['runner_sha256'] for p in plans})==1
full=base/'gvisor-full';full.mkdir(exist_ok=True)
(full/'plan.json').write_text(json.dumps(dict(plans[0],suites=all_suites),indent=2))
(full/'results.json').write_text(json.dumps(all_rows,indent=2))
summary={'archive_sha256':hashlib.sha256(archive.read_bytes()).hexdigest(),
         'manifest_files_verified':len(manifest['files']),
         'gvisor':{'cases':len(all_rows),'counts':dict(collections.Counter(r['status'] for r in all_rows)),
                   'xml_supported_cases':checked_xml,'reused_cases':reused,'groups':len(all_suites),
                   'runner_sha256':plans[0]['runner_sha256']},'cts':{},'release_checks':{}}
sys.path.insert(0,str(root/'execution'))
from windows_vulkan_cts import parse_qpa
for device in ['NVIDIA','Intel']:
    folder=root/'cts-whpx-cts-headless'/(device+'-selected')
    plan=read(folder/'plan.json');report=read(folder/'results.json')
    assert report['complete'] and not report['infrastructure_error']
    assert len(report['cases'])==len(plan['cases'])==1601
    assert {r['case'] for r in report['cases']}==set(plan['cases'])
    raw=[]
    for attempt in report['attempts']:
        selected=(folder/(attempt['name']+'.txt')).read_text().splitlines()
        records,active=parse_qpa(folder/(attempt['name']+'.qpa'))
        if active:
            records.append({'case':active,'status':'Timeout' if attempt['timeout'] else 'Crash'})
        assert len({r['case'] for r in records})==len(records)
        assert all(r['case'] in selected for r in records)
        raw.extend(records)
    assert len(raw)==len(report['cases']) and {r['case']:r['status'] for r in raw}=={r['case']:r['status'] for r in report['cases']}
    summary['cts'][device]={'cases':len(report['cases']),'counts':report['counts'],
                            'qpa_supported_cases':len(raw),'runner_sha256':plan['runner_sha256'],
                            'cts_binary_sha256':plan['cts_binary_sha256'],
                            'nonpassing':[r for r in report['cases'] if r['status'] not in ['Pass','NotSupported']]}
for name in ['gvisor-whpx-alignment','gvisor-whpx-eternal-release','gvisor-whpx-release-retry','gvisor-whpx-readv-release','gvisor-whpx-processvm-release']:
    folder=root/name;plan=read(folder/'plan.json');rows=read(folder/'results.json')
    selection={(g['name'],c) for g in plan['suites'] for c in g['cases']}
    assert selection=={(r['suite'],r['case']) for r in rows} and len(rows)==len(selection)
    grouped=collections.defaultdict(list)
    for row in rows:grouped[row['log_stem']].append(row)
    for stem,chunk in grouped.items():
        if not all(r['status'] in ['passed','failed','skipped'] for r in chunk):continue
        parsed=xml_rows(folder/'logs'/(stem+'.xml'),chunk[0]['code'],[r['case'] for r in chunk],folder/'logs'/(stem+'.stderr'))
        assert parsed is not None and {r['case']:r['status'] for r in parsed}=={r['case']:r['status'] for r in chunk}
    summary['release_checks'][name]={'cases':len(rows),'counts':dict(collections.Counter(r['status'] for r in rows)),
       'runner_sha256':plan['runner_sha256'],'memory_mib':plan['memory_mib'],'timeout':plan['timeout'],'rows':rows}
(base/'audit-summary.json').write_text(json.dumps(summary,indent=2))
print(json.dumps({k:v for k,v in summary.items() if k not in ['cts','release_checks']},indent=2))
print(json.dumps({d:{k:v for k,v in r.items() if k!='nonpassing'} for d,r in summary['cts'].items()},indent=2))
