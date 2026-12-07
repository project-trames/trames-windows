# SPDX-License-Identifier: GPL-3.0-or-later
"""Reject a recycled/wrong GPU kernel object before native import (Windows).

Run with a stopped/idle test presenter and a running disposable guest. The
workload must be finite; this protocol test does not count as pixel acceptance.
"""
import argparse
import ctypes as c
from ctypes import wintypes as w
import json
from pathlib import Path
import socket  # Initializes Winsock on Python builds without socket.AF_UNIX.
import struct
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--exe', type=Path, required=True)
parser.add_argument('--environment', required=True)
args = parser.parse_args()
row = next(x for x in json.loads(subprocess.check_output([str(args.exe), 'env', 'list']))['environments']
           if x['config']['environment']['name'] == args.environment)
d = c.WinDLL('ws2_32')
d.socket.argtypes = [c.c_int, c.c_int, c.c_int]; d.socket.restype = c.c_size_t
d.connect.argtypes = [c.c_size_t, c.c_void_p, c.c_int]
d.closesocket.argtypes = [c.c_size_t]
d.recv.argtypes = [c.c_size_t, c.c_void_p, c.c_int, c.c_int]; d.send.argtypes = d.recv.argtypes
d.setsockopt.argtypes = [c.c_size_t, c.c_int, c.c_int, c.c_void_p, c.c_int]
class Address(c.Structure):
    _fields_ = [('family', w.USHORT), ('path', c.c_char * 108)]
address = Address(1, row['control'].encode())
def connect():
    handle = d.socket(1, 1, 0)
    assert d.connect(handle, c.byref(address), c.sizeof(address)) == 0, d.WSAGetLastError()
    timeout = c.c_int(5000); d.setsockopt(handle, 65535, 0x1006, c.byref(timeout), 4)
    return handle
def send(handle, value):
    data = json.dumps(value).encode(); data = struct.pack('<I', len(data)) + data
    assert d.send(handle, data, len(data), 0) == len(data)
def packet(handle):
    def read(length):
        result = b''
        while len(result) < length:
            data = c.create_string_buffer(length - len(result))
            count = d.recv(handle, data, len(data), 0)
            if count == 0:
                raise EOFError
            if count < 0:
                raise OSError(d.WSAGetLastError())
            result += data.raw[:count]
        return result
    return json.loads(read(struct.unpack('<I', read(4))[0]))
k = c.WinDLL('kernel32', use_last_error=True)
k.CreateEventW.argtypes = [c.c_void_p, w.BOOL, w.BOOL, w.LPCWSTR]; k.CreateEventW.restype = w.HANDLE
k.CloseHandle.argtypes = [w.HANDLE]
s = connect(); event = k.CreateEventW(None, False, False, None)
assert event
try:
    send(s, {'kind': 'subscribe', 'version': 1}); assert packet(s)['kind'] == 'hello'
    process = subprocess.Popen([str(args.exe), 'env', 'exec', args.environment, '--',
                                '/usr/bin/vkcube', '--wsi', 'wayland', '--c', '8'],
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    frame = packet(s)
    while frame['kind'] != 'frame' or not frame['gpus']:
        if frame['kind'] == 'frame':
            send(s, {'kind': 'ack', 'sequence': frame['sequence'], 'presented': False})
        frame = packet(s)
    # This valid event handle belongs to the correct receiver process, but is
    # a different kernel object than every retained GPU allocation.
    send(s, {'kind': 'validate_gpu', 'sequence': frame['sequence'],
             'handles': [int(event)] * len(frame['gpus'])})
    try:
        while True:
            value = packet(s)
            assert value['kind'] != 'gpu_validated', value
    except EOFError:
        pass
    probe = connect()
    try:
        send(probe, {'kind': 'ping'}); assert packet(probe)['kind'] == 'pong'
    finally:
        d.closesocket(probe)
    subprocess.run([str(args.exe), 'env', 'stop', args.environment], check=True, timeout=20)
    process.communicate(timeout=20)
    print('PASS wrong GPU object rejected before import; Runtime alive; stop drains parked GPU guest')
finally:
    k.CloseHandle(event); d.closesocket(s)
