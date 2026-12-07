#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate resident exec using an owned Windows system console, no desktop focus."""
import argparse,ctypes,ctypes.wintypes as w,json,os,pathlib,subprocess,time
p=argparse.ArgumentParser();p.add_argument('--exe',type=pathlib.Path,required=True);p.add_argument('--registry',type=pathlib.Path,required=True);p.add_argument('--environment',required=True);p.add_argument('--output',type=pathlib.Path,required=True);a=p.parse_args();exe=str(a.exe.resolve());env=dict(os.environ,TRAMES_HOME=str(a.registry.resolve()));k=ctypes.WinDLL('kernel32',use_last_error=True)
class Coord(ctypes.Structure):_fields_=[('X',ctypes.c_short),('Y',ctypes.c_short)]
class Rect(ctypes.Structure):_fields_=[('Left',ctypes.c_short),('Top',ctypes.c_short),('Right',ctypes.c_short),('Bottom',ctypes.c_short)]
class Key(ctypes.Structure):_fields_=[('down',w.BOOL),('repeat',w.WORD),('virtual',w.WORD),('scan',w.WORD),('char',w.WCHAR),('control',w.DWORD)]
class Event(ctypes.Union):_fields_=[('key',Key),('size',Coord),('padding',ctypes.c_byte*16)]
class Record(ctypes.Structure):_fields_=[('kind',w.WORD),('event',Event)]
for name,restype,argtypes in [('GetStdHandle',w.HANDLE,[w.DWORD]),('SetStdHandle',w.BOOL,[w.DWORD,w.HANDLE]),('CreateFileW',w.HANDLE,[w.LPCWSTR,w.DWORD,w.DWORD,w.LPVOID,w.DWORD,w.DWORD,w.HANDLE]),('CloseHandle',w.BOOL,[w.HANDLE]),('SetHandleInformation',w.BOOL,[w.HANDLE,w.DWORD,w.DWORD]),('GetConsoleMode',w.BOOL,[w.HANDLE,ctypes.POINTER(w.DWORD)]),('SetConsoleScreenBufferSize',w.BOOL,[w.HANDLE,Coord]),('SetConsoleWindowInfo',w.BOOL,[w.HANDLE,w.BOOL,ctypes.POINTER(Rect)]),('WriteConsoleInputW',w.BOOL,[w.HANDLE,ctypes.POINTER(Record),w.DWORD,ctypes.POINTER(w.DWORD)]),('FlushConsoleInputBuffer',w.BOOL,[w.HANDLE])]:
 f=getattr(k,name);f.restype=restype;f.argtypes=argtypes
saved=[k.GetStdHandle(x) for x in [-10,-11,-12]];handles=[];child=None;rows=[]
def ok(value):
 if not value:raise ctypes.WinError(ctypes.get_last_error())
def call(*args,code=0):
 r=subprocess.run([exe,*args],input=b'',capture_output=True,env=env,timeout=30);assert r.returncode==code,(args,r.returncode,r.stdout,r.stderr);return r.stdout
def read(path):return call('env','exec',a.environment,'--no-pty','--','/bin/cat',path)
def until(path,expected=None):
 end=time.monotonic()+15
 while time.monotonic()<end:
  try:
   data=read(path)
   if expected is None or data==expected:return data
  except AssertionError:pass
  time.sleep(.05)
 raise AssertionError(('guest marker not ready',path,expected))
def mode(h):v=w.DWORD();ok(k.GetConsoleMode(h,ctypes.byref(v)));return v.value
def inject(record):n=w.DWORD();ok(k.WriteConsoleInputW(handles[0],ctypes.byref(record),1,ctypes.byref(n)));assert n.value==1
try:
 k.FreeConsole();ok(k.AllocConsole())
 for path in ['CONIN$','CONOUT$']:
  h=k.CreateFileW(path,0xC0000000,3,None,3,0,None);assert h and h!=ctypes.c_void_p(-1).value;handles.append(h);ok(k.SetHandleInformation(h,1,1))
 ok(k.SetConsoleWindowInfo(handles[1],1,ctypes.byref(Rect(0,0,79,19))));ok(k.SetConsoleScreenBufferSize(handles[1],Coord(120,300)));ok(k.FlushConsoleInputBuffer(handles[0]));before=[mode(h) for h in handles]
 startup=subprocess.STARTUPINFO();startup.dwFlags|=subprocess.STARTF_USESTDHANDLES;startup.hStdInput=handles[0];startup.hStdOutput=handles[1];startup.hStdError=handles[1]
 script='stty -echo; trap \'stty size > /tmp/cli-console-resize\' WINCH; trap \'printf interrupted > /tmp/cli-console-int; exit 42\' INT; stty size > /tmp/cli-console-initial; while :; do read line; case "$line" in unicode:*) printf "%s" "$line" > /tmp/cli-console-unicode;; esac; done'
 child=subprocess.Popen([exe,'env','exec',a.environment,'--','/bin/sh','-c',script],startupinfo=startup,close_fds=False,env=env)
 assert until('/tmp/cli-console-initial')==b'20 80\n';rows.append('automatic guest PTY receives native viewport')
 # Native input records, including surrogate pairs, use the existing console decoder.
 units='unicode:中🚀\r'.encode('utf-16-le')
 for at in range(0,len(units),2):inject(Record(1,Event(key=Key(1,1,0,0,chr(int.from_bytes(units[at:at+2],'little')),0))))
 assert until('/tmp/cli-console-unicode')=='unicode:中🚀'.encode();rows.append('native Unicode key records reach guest shell')
 ok(k.SetConsoleWindowInfo(handles[1],1,ctypes.byref(Rect(0,0,89,24))));inject(Record(4,Event(size=Coord(120,300))))
 assert until('/tmp/cli-console-resize')==b'25 90\n';rows.append('native viewport resize reaches existing guest PTY/SIGWINCH')
 inject(Record(1,Event(key=Key(1,1,0x43,0,'\x03',8))))
 assert child.wait(timeout=15)==42;assert read('/tmp/cli-console-int')==b'interrupted';rows.append('native Ctrl+C reaches guest foreground process')
 assert [mode(h) for h in handles]==before;rows.append('native console modes restored after pending input cancellation')
finally:
 if child and child.poll() is None:child.kill();child.wait()
 for h in handles:k.CloseHandle(h)
 k.FreeConsole()
 for index,h in zip([-10,-11,-12],saved):k.SetStdHandle(index,h)
 a.output.write_text(json.dumps({'passed':rows},indent=2)+'\n')
print(json.dumps({'passed':rows}))
