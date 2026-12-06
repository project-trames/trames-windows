import hashlib
import pathlib
import subprocess
import sys
import threading

exe = pathlib.Path(sys.argv[1])
root = pathlib.Path(sys.argv[2])
def payload(name):
    return max(root.rglob(name + '.elf'), key=lambda p: p.stat().st_mtime)

def launch(name, *args):
    p = subprocess.Popen([str(exe), 'run', str(payload(name)), *args], stdin=subprocess.PIPE,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
    timer = threading.Timer(20, p.kill)
    timer.start()
    return p, timer

p, timer = launch('session', 'argument')
try:
    out, err = p.communicate(timeout=20)
    assert p.returncode == 0 and out == b'child\nparent ok\n' and err == b'', (p.returncode, out, err)
    print('PASS full original Linux ELF through native CLI stdio', flush=True)
finally:
    timer.cancel()
    if p.poll() is None: p.kill()
    p.wait()

p, timer = launch('stdio')
try:
    assert p.stdout.readline() == b'ready\n'
    assert p.stdout.readline() == b'blocked\n'
    data = bytes(range(256)) * 32
    out, err = p.communicate(data, timeout=20)
    expected = data + bytes([0xa5]) * 1048576
    assert p.returncode == 0 and out == expected and err == b'stderr ok\n', (p.returncode, len(out), hashlib.sha256(out).hexdigest(), err)
    print('PASS genuine stdin EAGAIN/epoll/EOF + 8192 binary bytes + 1 MiB backpressure/final drain', flush=True)
finally:
    timer.cancel()
    if p.poll() is None: p.kill()
    p.wait()

p, timer = launch('cancel-stdio')
try:
    # Keep the original native stdin writer open and empty through guest exit.
    assert p.wait(timeout=20) == 0
    assert p.stdout.read() == b'waiting\n' and p.stderr.read() == b''
    p.stdin.close()
    print('PASS guest exit cancels blocked native stdin while its writer remains open', flush=True)
finally:
    timer.cancel()
    if p.poll() is None: p.kill()
    p.wait()
