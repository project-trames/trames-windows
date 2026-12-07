#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare original native/bridged CTS failure images without rewriting results."""
import argparse,base64,hashlib,json,re
from pathlib import Path
import xml.etree.ElementTree as ET
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--native',type=Path,required=True);p.add_argument('--guest',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
def sha(data):return hashlib.sha256(data).hexdigest()
def cases(path):
 out={}
 for m in re.finditer(r'(<TestCaseResult.*?</TestCaseResult>)',path.read_text(),re.S):
  root=ET.fromstring(m[1]);name=root.attrib['CasePath'];images={}
  for group in root.findall('.//ImageSet'):
   for im in group.findall('Image'):
    key=group.attrib['Name']+'/'+im.attrib['Name']
    if key in images:raise ValueError('duplicate image: '+name+'/'+key)
    data=base64.b64decode(im.text or '')
    if im.attrib['CompressionMode']!='PNG' or not data.startswith(b'\x89PNG\r\n\x1a\n'):raise ValueError('not original PNG data')
    images[key]=dict(metadata=im.attrib,sha256=sha(data))
  if name in out:raise ValueError('duplicate case: '+name)
  out[name]=(root.find('Result').attrib['StatusCode'],images)
 return out
native,guest=cases(a.native),cases(a.guest);rows=[]
for name,(status,images) in guest.items():
 ns,ni=native[name];masks={k:v for k,v in images.items() if k.endswith('/ErrorMask')};nm={k:v for k,v in ni.items() if k.endswith('/ErrorMask')}
 rows.append(dict(case=name,native_status=ns,guest_status=status,images=len(images),error_masks=len(masks),identical_png_sets=images==ni,identical_error_masks=bool(masks) and masks==nm))
report=dict(native_qpa_sha256=sha(a.native.read_bytes()),guest_qpa_sha256=sha(a.guest.read_bytes()),cases=rows,summary=dict(cases=len(rows),images=sum(r['images'] for r in rows),error_masks=sum(r['error_masks'] for r in rows),identical_png_sets=sum(r['identical_png_sets'] for r in rows),identical_error_masks=sum(r['identical_error_masks'] for r in rows)))
a.output.write_text(json.dumps(report,indent=2)+'\n');print(json.dumps(report['summary']))
raise SystemExit(int(not rows or any(r['native_status']!='Fail' or r['guest_status']!='Fail' or not r['identical_error_masks'] for r in rows)))
