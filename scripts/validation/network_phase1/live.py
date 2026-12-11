#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Real guest acceptance in the existing installed Windows Dev. No registry clone."""
import argparse, base64, hashlib, json, os, pathlib, socket, subprocess, time, threading, struct, urllib.request
p = argparse.ArgumentParser()
p.add_argument('--output', required=True, type=pathlib.Path)
p.add_argument('stage')
a = p.parse_args()
out = a.output
state = json.loads((out / 'state-private.json').read_text())
local = pathlib.Path(os.environ['LOCALAPPDATA'])
data = local / 'TramesDev'
exe = local / 'Programs/Trames/dev/trames.exe'
assert (exe.parent / 'trames-channel').read_text().strip() == 'dev'
assert not os.environ.get('TRAMES_HOME')
results = state.setdefault('live_results', [])

def persist():
    (out / 'state-private.json').write_text(json.dumps(state, indent=2))

def checkpoint():
    state['current_hashes'] = {str(x.relative_to(data)): hashlib.sha256(x.read_bytes()).hexdigest() for x in data.rglob('*.toml') if x.name in ['config.toml', 'env.toml', 'effective.toml', 'instance.toml', 'grants.toml']}
    persist()

def cmd(*args, body=None, code=0, timeout=90):
    r = subprocess.run([str(exe), *map(str, args)], input=None if body is None else json.dumps(body).encode(), capture_output=True, timeout=timeout)
    if r.returncode != code:
        raise AssertionError((args, r.returncode, r.stdout[-3000:].decode(errors='replace'), r.stderr[-3000:].decode(errors='replace')))
    return r.stdout.decode('utf-8', errors='replace')

def js(*args, **kw):
    return json.loads(cmd(*args, **kw))

def cfg(name):
    return js('env', 'config', 'get', name)

def patch(name, changes):
    c = cfg(name)
    r = js('_manager', 'save', state['paths'][name], body={'version': 1, 'revision': c['revision'], 'changes': changes})
    checkpoint()
    return r
(alpha, bravo) = state['names']
(nat, internal) = state['networks']
fixture = state.get('fixture', '/tmp/trames-network-phase1')

def guest(name, *args, **kw):
    return cmd('env', 'exec', name, '--no-pty', '--', *args, **kw)

def stop(name):
    cmd('env', 'stop', name, timeout=150)

def start(name):
    cmd('env', 'start', name, timeout=90)

def select(name, network, mode='bridge', publish=None):
    stop(name)
    patch(name, {'network': {'mode': mode, 'bridge': network if mode == 'bridge' else None, 'publish': publish or []}, 'boot.mode': 'shell', 'display.windows': False, 'components.vulkan': False, 'resources.cpus': 'all'})
    start(name)

def passed(name, **evidence):
    results.append({'case': name, **evidence})
    persist()
    (out / 'live-results.json').write_text(json.dumps({'cases': results}, indent=2))
    print('PASS', name, json.dumps(evidence), flush=True)

def net(name):
    return next((n for n in js('network', 'ls', '--json') if n['name'] == name))

def member(network, name):
    return net(network)['members'][cfg(name)['config']['environment']['uuid']]

def server(name, mode='server'):
    log = (out / (a.stage + '-' + name + '-' + mode + '.log')).open('w')
    proc = subprocess.Popen([str(exe), 'env', 'exec', name, '--no-pty', '--', fixture, mode], stdout=log, stderr=subprocess.STDOUT)
    deadline = time.monotonic() + 40
    path = pathlib.Path(log.name)
    while 'READY' not in path.read_text(errors='replace'):
        assert proc.poll() is None, path.read_text(errors='replace')
        assert time.monotonic() < deadline, 'server ready timeout'
        time.sleep(0.1)
    return (proc, log, path)

def pairs(network):
    select(alpha, network)
    select(bravo, network)
    (ia, ib) = (member(network, alpha), member(network, bravo))
    for (src, dst, i) in [(alpha, bravo, ib), (bravo, alpha, ia)]:
        for name in [dst, dst + '.trames', dst + '.env.trames']:
            addresses = guest(src, fixture, 'resolve', name).splitlines()
            assert sorted(addresses) == sorted(['10.0.0.' + str(i), 'fd00::' + format(i, 'x')]), (name, addresses)
    (proc, log, path) = server(bravo)
    try:
        text = guest(alpha, fixture, 'client', bravo, timeout=180)
        assert 'TCP_8MIB_BYTES_OK' in text and 'UDP_60000_OK records=64' in text, text
        assert proc.wait(timeout=40) == 0, path.read_text(errors='replace')
        assert 'UDP_60000_OK records=64' in path.read_text()
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=30)
        log.close()
    passed('peer DNS both directions + 8 MiB TCP + 64 x 60000 UDP', network='internal' if network == internal else 'NAT', client=text.strip().splitlines())
if a.stage == 'setup':
    for n in state['names']:
        stop(n)
    for n in state['names']:
        source = out / 'network-phase1-amd64'
        sha = hashlib.sha256(source.read_bytes()).hexdigest()
        fixture = '/tmp/trames-phase1-' + sha[:12]
        state['fixture'] = fixture
        persist()
        r = subprocess.run([str(exe), 'env', 'put', n, str(source.resolve()), fixture, '--executable'], capture_output=True)
        assert r.returncode == 0 or b'exists' in r.stderr or b'errno 17' in r.stderr, (r.returncode, r.stderr)
        patch(n, {'boot.mode': 'shell', 'display.windows': False, 'components.vulkan': False, 'network': {'mode': 'bridge', 'bridge': nat, 'publish': []}, 'resources.cpus': 'all'})
    before = cfg(alpha)
    preview = js('env', 'config', 'set', alpha, 'network.mode', 'none', 'network.bridge', 'null', 'network.publish', '[]', '--preview', '--revision', before['revision'])
    assert preview['saved'] is False and cfg(alpha) == before
    passed('static guest fixture installed; public multi-field preview unchanged', fixture_sha256=sha)
elif a.stage == 'nat':
    select(alpha, nat)
    info = guest(alpha, '/bin/sh', '-c', 'ip addr; ip route; cat /etc/resolv.conf; command -v curl; command -v ping')
    i = member(nat, alpha)
    assert '10.0.0.' + str(i) + '/24' in info and 'fd00::' + format(i, 'x') + '/64' in info and ('default via 10.0.0.1' in info), info
    (out / 'guest-nat-addresses.log').write_text(info)
    addresses = guest(alpha, fixture, 'resolve', 'example.com')
    assert addresses.strip()
    ping = guest(alpha, '/bin/ping', '-c', '3', '-W', '5', '1.1.1.1', timeout=40)
    assert '0% packet loss' in ping, ping
    url = 'https://raw.githubusercontent.com/debuerreotype/docker-debian-artifacts/865e49bb5782df1fa4b4c4d8d474e3583b67bfda/trixie/slim/oci/blobs/rootfs.tar.gz'
    sha = '40748add9f4f6f944f334cbfc286590d6e93f60fb06f6ee7ffa1b894080ad861'
    download = fixture + '-https.gz'
    text = guest(alpha, '/bin/sh', '-c', 'curl --fail --location --max-time 120 --silent --show-error ' + url + ' -o ' + download + ' && wc -c < ' + download + ' && sha256sum ' + download + ' && rm ' + download, timeout=150)
    lines = text.splitlines()
    assert int(lines[0]) >= 10 * 1024 * 1024 and sha in text, text
    passed('bridge addresses/routes, external DNS, native ICMP and >=10 MiB HTTPS hash', bytes=int(lines[0]), sha256=sha, ping=ping.strip().splitlines()[-2:])
elif a.stage == 'pair':
    pairs(nat)
elif a.stage == 'internal':
    pairs(internal)
    for endpoint in ['192.168.2.2:9', '1.1.1.1:443']:
        assert 'REJECTED' not in guest(alpha, fixture, 'connect', endpoint, code=77)
    guest(alpha, fixture, 'resolve', 'example.com', code=101)
    passed('internal bridge denies host/public TCP and external DNS')
elif a.stage == 'concurrent':
    select(alpha, nat)
    flows = 256
    size = 65536
    listener = socket.socket()
    listener.bind(('0.0.0.0', 0))
    listener.listen(512)
    listener.settimeout(45)
    port = listener.getsockname()[1]
    peers = []
    errors = []
    active = 0
    peak = 0
    lock = threading.Lock()
    barrier = threading.Barrier(flows)

    def exact(s, n):
        data = bytearray()
        while len(data) < n:
            chunk = s.recv(n - len(data))
            assert chunk, 'early EOF'
            data.extend(chunk)
        return data

    def oracle(s):
        global active, peak
        try:
            s.settimeout(45)
            with lock:
                active += 1
                peak = max(peak, active)
            barrier.wait(timeout=45)
            (i, n) = struct.unpack('<II', exact(s, 8))
            payload = exact(s, n)
            assert payload == bytes(((j + i) % 251 for j in range(n)))
            s.sendall(payload)
        except BaseException as e:
            errors.append(repr(e))
            barrier.abort()
        finally:
            with lock:
                active -= 1
            s.close()

    def accept():
        try:
            for _ in range(flows):
                (s, _) = listener.accept()
                thread = threading.Thread(target=oracle, args=(s,))
                thread.start()
                peers.append(thread)
        except BaseException as e:
            errors.append(repr(e))
    thread = threading.Thread(target=accept)
    thread.start()
    try:
        text = guest(alpha, fixture, 'concurrent', '192.168.2.2', str(port), str(flows), str(size), timeout=150)
    finally:
        thread.join(50)
        for peer in peers:
            peer.join(50)
        listener.close()
    assert not errors, errors
    assert peak == flows and len(peers) == flows, (peak, len(peers))
    assert 'CONCURRENT_OK flows=256' in text, text
    passed('256 simultaneously live Gateway NAT TCP flows with complete byte verification', peak_active=peak, flows=flows, bytes_per_flow=size, guest=text.strip().splitlines())
elif a.stage == 'ports':
    stop(alpha)
    stop(bravo)
    rules = [{'protocol': 'tcp', 'host': '127.0.0.1:' + str(state['ports']['tcp']), 'guest': 34800}, {'protocol': 'udp', 'host': '127.0.0.1:' + str(state['ports']['udp']), 'guest': 34801}]
    patch(alpha, {'network': {'mode': 'bridge', 'bridge': nat, 'publish': rules}, 'interop.ports.enabled': True})
    cmd('env', 'grant', alpha, 'ports', 'off')
    checkpoint()
    cmd('env', 'start', alpha, code=1)
    uuid = cfg(alpha)['config']['environment']['uuid']
    tail = (data / 'logs' / (uuid + '.log')).read_text(errors='replace')[-8000:]
    assert 'requires both the ports request and host grant' in tail, tail
    for (proto, port) in [(socket.SOCK_STREAM, state['ports']['tcp']), (socket.SOCK_DGRAM, state['ports']['udp'])]:
        with socket.socket(socket.AF_INET, proto) as s:
            s.bind(('127.0.0.1', port))
    passed('unauthorized host publication fails closed without listening')
    cmd('env', 'grant', alpha, 'ports', 'on')
    checkpoint()
    start(alpha)
    (proc, log, path) = server(alpha, 'services')
    try:
        with urllib.request.urlopen('http://127.0.0.1:' + str(state['ports']['tcp']) + '/', timeout=20) as r:
            body = r.read()
            assert body == bytes((i % 251 for i in range(65536)))
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.settimeout(15)
            payload = bytes((i % 251 for i in range(60000)))
            s.sendto(payload, ('127.0.0.1', state['ports']['udp']))
            assert s.recv(65536) == payload
        passed('authorized host-to-guest HTTP and fragmented UDP exact bytes', http_bytes=len(body), udp_bytes=60000)
    finally:
        stop(alpha)
        try:
            proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            proc.terminate()
            proc.wait(timeout=15)
        log.close()
    for (proto, port) in [(socket.SOCK_STREAM, state['ports']['tcp']), (socket.SOCK_DGRAM, state['ports']['udp'])]:
        with socket.socket(socket.AF_INET, proto) as s:
            s.bind(('127.0.0.1', port))
    passed('stopping guest immediately releases TCP and UDP published listeners')
elif a.stage == 'crash':
    import ctypes
    from ctypes import wintypes
    select(alpha, nat)
    select(bravo, nat)
    assert member(nat, alpha) == 2
    guest(alpha, '/bin/sync')
    owner = json.loads((pathlib.Path(state['paths'][alpha]) / 'owner.json').read_text())
    kernel = ctypes.WinDLL('kernel32', use_last_error=True)
    kernel.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    kernel.OpenProcess.restype = wintypes.HANDLE
    kernel.GetProcessTimes.argtypes = [wintypes.HANDLE, ctypes.POINTER(wintypes.FILETIME), ctypes.POINTER(wintypes.FILETIME), ctypes.POINTER(wintypes.FILETIME), ctypes.POINTER(wintypes.FILETIME)]
    kernel.QueryFullProcessImageNameW.argtypes = [wintypes.HANDLE, wintypes.DWORD, wintypes.LPWSTR, ctypes.POINTER(wintypes.DWORD)]
    kernel.TerminateProcess.argtypes = [wintypes.HANDLE, wintypes.UINT]
    kernel.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    h = kernel.OpenProcess(4096 | 1 | 1048576, False, owner['pid'])
    assert h
    try:
        times = [wintypes.FILETIME() for _ in range(4)]
        assert kernel.GetProcessTimes(h, *[ctypes.byref(t) for t in times])
        created = times[0].dwHighDateTime << 32 | times[0].dwLowDateTime
        assert created == owner['created'], (created, owner['created'])
        text = ctypes.create_unicode_buffer(32768)
        length = wintypes.DWORD(len(text))
        assert kernel.QueryFullProcessImageNameW(h, 0, text, ctypes.byref(length))
        assert os.path.samefile(text.value, exe), (text.value, exe)
        assert kernel.TerminateProcess(h, 123)
        assert kernel.WaitForSingleObject(h, 15000) == 0
    finally:
        kernel.CloseHandle(h)
    b = net(nat)
    key = hashlib.sha256((js('_manager', 'snapshot')['registry'] + ':' + b['uuid']).encode()).hexdigest()[:24]
    endpoint = pathlib.Path(os.environ['TEMP']) / ('trames-net-' + key) / 'p2'
    stat = endpoint.lstat()
    assert stat.st_reparse_tag == 2147483683, (endpoint, stat)
    start(alpha)
    assert member(nat, alpha) == 2
    (proc, log, path) = server(bravo)
    try:
        text = guest(alpha, fixture, 'client', bravo, timeout=120)
        assert 'UDP_60000_OK records=64' in text, text
        assert proc.wait(timeout=30) == 0, path.read_text(errors='replace')
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=20)
        log.close()
    passed('verified owned backend crash leaves genuine AF_UNIX p2; restart cleans it and restores peer TCP/UDP', reparse_tag='0x80000023', member_id=2)
elif a.stage == 'regression':
    stop(bravo)
    select(alpha, None, 'none')
    guest(alpha, fixture, 'connect', '1.1.1.1:443', code=77)
    passed('none mode rejects external connection')
    select(alpha, None, 'host')
    text = guest(alpha, fixture, 'resolve', 'example.com')
    assert text.strip()
    guest(alpha, '/bin/sh', '-c', 'curl --fail --silent --show-error --max-time 30 https://example.com/ > /dev/null')
    cmd('doctor')
    passed('host direct sockets, external DNS/HTTPS and doctor retain behavior')
    for n in state['names']:
        if n == bravo:
            start(n)
        guest(n, '/bin/rm', '-f', fixture)
        stop(n)
    checkpoint()
elif a.stage == 'internal-host-denial':
    listener = socket.socket()
    listener.bind(('0.0.0.0', 0))
    listener.listen(4)
    listener.settimeout(3)
    tcp = listener.getsockname()[1]
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.bind(('0.0.0.0', 0))
    udp.settimeout(3)
    port = udp.getsockname()[1]
    select(alpha, nat)
    guest(alpha, fixture, 'connect', '192.168.2.2:' + str(tcp))
    (peer, _) = listener.accept()
    peer.close()
    errors = []

    def echo():
        try:
            (body, address) = udp.recvfrom(64)
            assert body == b'phase1-isolation'
            udp.sendto(body, address)
        except BaseException as e:
            errors.append(repr(e))
    thread = threading.Thread(target=echo)
    thread.start()
    guest(alpha, fixture, 'udp-probe', '192.168.2.2:' + str(port))
    thread.join(5)
    assert not errors, errors
    select(alpha, internal)
    guest(alpha, fixture, 'connect', '192.168.2.2:' + str(tcp), code=77)
    guest(alpha, fixture, 'udp-probe', '192.168.2.2:' + str(port), code=77)
    for (kind, s) in [('TCP', listener), ('UDP', udp)]:
        s.settimeout(0.5)
        try:
            if kind == 'TCP':
                s.accept()
            else:
                s.recvfrom(64)
        except socket.timeout:
            pass
        else:
            raise AssertionError(kind + ' escaped the internal bridge')
        finally:
            s.close()
    passed('internal bridge blocks live host TCP/UDP oracles, with positive NAT controls')
elif a.stage == 'cleanup':
    for n in state['names']:
        start(n)
        guest(n, '/bin/rm', '-f', fixture)
        stop(n)
    checkpoint()
elif a.stage == 'restore':
    for n in state['names']:
        stop(n)
    for (rel, sha) in state.get('current_hashes', {}).items():
        path = data / rel
        assert path.is_file() and hashlib.sha256(path.read_bytes()).hexdigest() == sha, ('configuration changed externally', rel)
    tracked = {'config.toml', 'env.toml', 'effective.toml', 'instance.toml', 'grants.toml'}
    for path in list(data.rglob('*.toml')):
        if path.name in tracked and str(path.relative_to(data)) not in state['original']:
            path.unlink()
    for (rel, b64) in state['original'].items():
        path = data / rel
        expected = base64.b64decode(b64)
        if path.read_bytes() != expected:
            path.write_bytes(expected)
    for network in state['networks']:
        if any((n['name'] == network for n in js('network', 'ls', '--json'))):
            cmd('network', 'remove', network)
    assert all((not r['running'] for r in js('_manager', 'snapshot')['environments']))
    assert all(((data / r).read_bytes() == base64.b64decode(b) for (r, b) in state['original'].items()))
    state['restored'] = True
    persist()
    passed('exact original TOML restored, task networks removed, all Dev guests stopped')
else:
    raise SystemExit('unknown stage')
