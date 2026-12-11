#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Network acceptance in the two existing Windows Dev environments; no registry clone."""
import argparse, base64, hashlib, json, os, pathlib, socket, subprocess, time, uuid
p = argparse.ArgumentParser()
p.add_argument('--output', type=pathlib.Path, required=True)
p.add_argument('--mode', choices=['cold'], default='cold')
a = p.parse_args()
a.output.mkdir(parents=True, exist_ok=True)
local = pathlib.Path(os.environ['LOCALAPPDATA'])
data = local / 'TramesDev'
exe = local / 'Programs/Trames/dev/trames.exe'
assert (exe.parent / 'trames-channel').read_text().strip() == 'dev'
assert not os.environ.get('TRAMES_HOME'), 'Run against installed Dev, without TRAMES_HOME'
results = []

def call(*args, body=None, code=0, timeout=60):
    r = subprocess.run([str(exe), *map(str, args)], input=None if body is None else json.dumps(body).encode(), capture_output=True, timeout=timeout)
    if r.returncode != code:
        raise AssertionError((args, r.returncode, r.stdout[-2000:].decode(errors='replace'), r.stderr[-2000:].decode(errors='replace')))
    return r.stdout.decode('utf-8')

def js(*args, **kw):
    return json.loads(call(*args, **kw))

def passed(name):
    results.append(name)
    print('PASS', name, flush=True)

def config(name):
    return js('env', 'config', 'get', name)

def reserve(kind=socket.SOCK_STREAM):
    with socket.socket(socket.AF_INET, kind) as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]

def state_write(state):
    state['passed'] = results
    (a.output / 'state-private.json').write_text(json.dumps(state, indent=2))
state = {}
existing = a.output / 'state-private.json'
if existing.exists() and json.loads(existing.read_text()).get('original'):
    raise SystemExit('Existing acceptance backup found; resume or restore it before another cold run')
try:
    snapshot = js('_manager', 'snapshot')
    assert os.path.samefile(snapshot['registry'], data)
    rows = {r['config']['environment']['name']: r for r in snapshot['environments']}
    assert {'alpine-native', 'cts'} <= rows.keys()
    assert all((not r['running'] for r in rows.values())), 'Stop existing Dev guests before the acceptance run'
    original = {str(x.relative_to(data)): base64.b64encode(x.read_bytes()).decode() for x in data.rglob('*.toml') if x.name in ['config.toml', 'env.toml', 'effective.toml', 'instance.toml', 'grants.toml']}
    state = {'version': 1, 'original': original, 'names': ['alpine-native', 'cts'], 'paths': {n: rows[n]['path'] for n in ['alpine-native', 'cts']}, 'networks': [], 'ports': {'tcp': reserve(), 'udp': reserve(socket.SOCK_DGRAM)}}
    state_write(state)
    assert 'network' in call('--help') and '--internal' in call('network', '--help') and ('publish' in call('env', '--help'))
    call('doctor')
    passed('offline network/env help and doctor')
    fields = {f['path'] for f in snapshot['fields']}
    assert {'network.mode', 'network.bridge', 'network.publish', 'interop.ports.enabled'} <= fields
    assert any((c['key'] == 'ports' for c in snapshot['capabilities']))
    prefix = 'phase1-' + uuid.uuid4().hex[:6]
    nat = prefix + '-nat'
    internal = prefix + '-internal'
    state['networks'] = [nat, internal]
    state_write(state)
    call('network', 'create', nat)
    call('network', 'create', internal, '--internal')
    listing = {n['name']: n for n in js('network', 'ls', '--json')}
    assert listing[nat]['nat'] and (not listing[internal]['nat'])
    assert nat in call('network', 'inspect', nat)
    passed('shared network create/list/inspect NAT and internal')
    name = 'alpine-native'
    before = config(name)
    net = {'mode': 'bridge', 'bridge': nat, 'publish': []}
    preview = js('env', 'config', 'set', name, 'network', json.dumps(net), '--preview', '--revision', before['revision'])
    assert preview['saved'] is False and config(name) == before
    passed('atomic mode/bridge CLI preview preserves profile')
    patch = {'version': 1, 'revision': before['revision'], 'changes': {'network.mode': 'bridge', 'network.bridge': nat, 'network.publish': [], 'interop.ports.enabled': True}}
    checked = js('_manager', 'validate', rows[name]['path'], body=patch)
    assert checked['changes'] and config(name) == before
    saved = js('_manager', 'save', rows[name]['path'], body=patch)
    assert saved['config']['network'] == net
    passed('manager validate/save uses the same cold manifest')
    call('env', 'publish', name, '127.0.0.1:' + str(state['ports']['tcp']), '34800', 'tcp')
    call('env', 'publish', name, '127.0.0.1:' + str(state['ports']['udp']), '34801', 'udp')
    assert len(config(name)['config']['network']['publish']) == 2
    extra = reserve()
    call('env', 'publish', name, '127.0.0.1:' + str(extra), '9')
    call('env', 'unpublish', name, '127.0.0.1:' + str(extra))
    assert len(config(name)['config']['network']['publish']) == 2
    passed('public TCP/UDP publication and removal persist atomically')
    call('env', 'grant', name, 'ports', 'off')
    assert not next((r for r in js('_manager', 'snapshot')['environments'] if r['config']['environment']['name'] == name))['grants']['ports']
    revision = config(name)['revision']
    granted = js('_manager', 'permission', rows[name]['path'], 'ports', 'on', revision)
    assert granted['grants']['ports'] and granted['applies_on_restart']
    call('_manager', 'permission', rows[name]['path'], 'ports', 'off', revision, code=1)
    assert 'ports = true' in call('env', 'grant', name)
    passed('independent host grant and stale manager revision guard')
    rev = config(name)['revision']
    bad = {'version': 1, 'revision': rev, 'changes': {'network.publish': [{'protocol': 'tcp', 'host': '127.0.0.1:0', 'guest': 80}]}}
    call('_manager', 'validate', rows[name]['path'], body=bad, code=1)
    rule = {'protocol': 'tcp', 'host': '127.0.0.1:' + str(state['ports']['tcp']), 'guest': 80}
    bad['changes']['network.publish'] = [rule, rule]
    call('_manager', 'validate', rows[name]['path'], body=bad, code=1)
    passed('invalid zero and duplicate host endpoints are rejected before startup')
    empty = prefix + '-empty'
    call('network', 'create', empty)
    call('network', 'remove', empty)
    assert empty not in {n['name'] for n in js('network', 'ls', '--json')}
    passed('unused network removal')
    state['cold_complete'] = True
    state['current_hashes'] = {str(x.relative_to(data)): hashlib.sha256(x.read_bytes()).hexdigest() for x in data.rglob('*.toml') if x.name in ['config.toml', 'env.toml', 'effective.toml', 'instance.toml', 'grants.toml']}
    state_write(state)
    (a.output / 'cold-results.json').write_text(json.dumps({'passed': results, 'complete': True, 'exe_sha256': hashlib.sha256(exe.read_bytes()).hexdigest()}, indent=2))
except BaseException:
    state_write(state)
    raise
