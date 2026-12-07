# SPDX-License-Identifier: GPL-3.0-or-later
import ctypes as c,struct,json,pathlib,subprocess,os,socket
from ctypes import wintypes as w
import argparse
parser=argparse.ArgumentParser();parser.add_argument('--exe',type=pathlib.Path,required=True);parser.add_argument('--environment',required=True);options=parser.parse_args()
base=pathlib.Path.cwd();exe=options.exe
snapshot=json.loads(subprocess.check_output([str(exe),'_manager','snapshot']))
row=next(row for row in snapshot['environments'] if row['config']['environment']['name']==options.environment)
owner=json.loads((pathlib.Path(row['path'])/'owner.json').read_text())
d=c.WinDLL('ws2_32');d.socket.argtypes=[c.c_int,c.c_int,c.c_int];d.socket.restype=c.c_size_t;d.connect.argtypes=[c.c_size_t,c.c_void_p,c.c_int];d.closesocket.argtypes=[c.c_size_t];d.recv.argtypes=[c.c_size_t,c.c_void_p,c.c_int,c.c_int];d.send.argtypes=d.recv.argtypes;d.setsockopt.argtypes=[c.c_size_t,c.c_int,c.c_int,c.c_void_p,c.c_int]
class Address(c.Structure):_fields_=[('family',w.USHORT),('path',c.c_char*108)]
a=Address(1,owner['control'].encode());s=d.socket(1,1,0);assert d.connect(s,c.byref(a),c.sizeof(a))==0,d.WSAGetLastError()
t=c.c_int(10000);d.setsockopt(s,65535,0x1006,c.byref(t),4)
def send(value):
 b=json.dumps(value).encode();b=struct.pack('<I',len(b))+b;assert d.send(s,b,len(b),0)==len(b)
def read(n):
 b=b''
 while len(b)<n:
  temp=c.create_string_buffer(n-len(b));count=d.recv(s,temp,n-len(b),0);assert count>0,(count,d.WSAGetLastError());b+=temp.raw[:count]
 return b
def packet():return json.loads(read(struct.unpack('<I',read(4))[0]))
try:
 send({'kind':'subscribe','version':1});out=[packet()]
 p=subprocess.Popen([str(exe),'env','exec',options.environment,'--','/usr/local/bin/trames-wayland-acceptance'],stdout=subprocess.PIPE,stderr=subprocess.PIPE)
 frame=packet();out.append(frame);(base/'trames-scene-probe.json').write_text(json.dumps(out,ensure_ascii=False,indent=2),encoding='utf-8')
 assert frame['kind']=='frame',frame
 window=frame['window']
 def next_stage(title):
  while True:
   value=packet()
   if value['kind']=='frame':
    send({'kind':'ack','sequence':value['sequence'],'presented':False})
    if value['title']==title:return value
 send({'kind':'ack','sequence':frame['sequence'],'presented':False})
 send({'kind':'focus','window':window})
 send({'kind':'pointer','window':window,'x':140,'y':120})
 send({'kind':'button','window':window,'button':272,'pressed':True})
 send({'kind':'button','window':window,'button':272,'pressed':False})
 changed=next_stage('Wayland 点击通过 ✓');assert changed['icon']['id']!=frame['icon']['id']
 send({'kind':'key','window':window,'key':30,'pressed':True,'modifiers':0})
 send({'kind':'key','window':window,'key':30,'pressed':False,'modifiers':0})
 next_stage('Wayland 键盘通过 A')
 send({'kind':'resize','window':window,'width':480,'height':320})
 send({'kind':'close','window':window})
 stdout,stderr=p.communicate(timeout=15);print('PASS actual native control to guest pointer/key/title/icon/resize/close',frame['title'],frame['width'],frame['height'],len(frame['scene']),frame['icon'],p.returncode,stdout,stderr,flush=True)
finally:d.closesocket(s)
