#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the pinned original AMD64 GTests through native Windows/WHPX.

The original Runtime harness supplies wrappers, case deadlines, retry partitioning
and strict XML validation. Each attempt clones a stopped private registry. Guest
network namespaces have only loopback, and host interoperability is denied.
"""
import argparse
from collections import Counter
import hashlib
import fnmatch
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('exe', 'inputs', 'rootfs', 'output'):
        parser.add_argument('--' + name, type=Path, required=True)
    parser.add_argument('--suites')
    parser.add_argument('--case-filter', help='Colon-separated original case-name patterns')
    parser.add_argument('--timeout', type=float, default=20)
    parser.add_argument('--memory-mib', type=int, default=4096)
    parser.add_argument('--chunk-size', type=int, default=50)
    parser.add_argument('--resume', action='store_true')
    parser.add_argument('--test-on-gvisor', action='store_true', help='Use upstream TEST_ON_GVISOR mode; recorded separately')
    parser.add_argument('--reuse', type=Path, help='Reuse completed matching input/fixture results from a prior run')
    args = parser.parse_args()
    if args.memory_mib < 64 or args.timeout <= 0 or args.chunk_size < 1:
        parser.error('positive timeout/chunk size and at least 64 MiB guest memory required')
    if os.name != 'nt' or platform.machine().lower() not in ('amd64', 'x86_64'):
        parser.error('requires native AMD64 Windows')
    for name in ('exe', 'inputs', 'rootfs', 'output'):
        setattr(args, name, getattr(args, name).resolve())
    sys.path.insert(0, str(args.inputs / 'harness'))
    from chunks import Progress, xml_rows
    from integrity import audit
    from run import (SINGLE_CASE_SUITES, TRACEE_WAIT, UPSTREAM_WAIT_TIMEOUTS,
                     classify, guest_binary, guest_terminal, guest_wrapper, save, suite_flags)
    digest = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()
    inventory = json.loads((args.inputs / 'inventory.json').read_text())
    integrity = audit(args.inputs / 'bin', inventory)
    if not integrity['selection_complete']:
        raise RuntimeError(integrity['errors'])
    selected = set(args.suites.split(',')) if args.suites else None
    suites = [dict(name=g['suite'], sha256=g['sha256'], cases=[c for c in g['enabled']
                       if not args.case_filter or any(fnmatch.fnmatchcase(c, pattern) for pattern in args.case_filter.split(':'))])
              for g in inventory['groups'] if g['enabled'] and
              (selected is None or g['suite'] in selected)]
    suites = [s for s in suites if s['cases']]
    if not suites or selected and selected != {s['name'] for s in suites}:
        raise ValueError('invalid/empty suite selection')
    args.output.mkdir(parents=True, exist_ok=args.resume)
    logs = args.output / 'logs'
    logs.mkdir(exist_ok=args.resume)
    windows_waits = {'readv': {'ReadvTestNoFixture.TruncatedAtMax': 600},
                     'socket_unix_pair': {'UnixSocketPeerCredRaceTest.SendCredsRacesWithPeerReap': 60}}
    plan = dict(platform='whpx', runner_sha256=digest(args.exe),
                harness_sha256=digest(Path(__file__)), rootfs_sha256=digest(args.rootfs),
                upstream=integrity['upstream'], suites=suites, cpus=4, memory_mib=args.memory_mib,
                chunk_size=args.chunk_size, timeout=args.timeout, test_on_gvisor=args.test_on_gvisor,
                windows_wait_timeouts=windows_waits,
                isolation='fresh private registry; private guest netns; host interop denied',
                network_fixture='external UDP suites: guest-only bridge eth0, 192.0.2.1/24 and 2001:db8::1/64, default routes via eth0',
                host_pty_fixture='explicit guest PTY over original Windows I/O handles; inherited fd 3',
                fixture_limits=['no host POSIX PTY passthrough or external network peer implied'],
                original_harness_sha256={p.name: digest(p) for p in
                    (args.inputs / 'harness').glob('*.py')})
    if args.resume and json.loads((args.output / 'plan.json').read_text()) != plan:
        raise ValueError('resume inputs differ')
    save(args.output / 'plan.json', plan)
    save(args.output / 'input-integrity.json', integrity)
    rows = json.loads((args.output / 'results.json').read_text()) if args.resume else []
    if args.reuse and not args.resume:
        previous = json.loads((args.reuse / 'plan.json').read_text())
        for field in ('runner_sha256', 'rootfs_sha256', 'harness_sha256', 'original_harness_sha256',
                      'isolation', 'cpus', 'memory_mib', 'timeout', 'chunk_size', 'test_on_gvisor',
                      'windows_wait_timeouts', 'network_fixture', 'host_pty_fixture'):
            if previous[field] != plan[field]: raise ValueError('reuse differs: ' + field)
        identities = {s['name']: s['sha256'] for s in previous['suites']}
        if any(identities.get(s['name']) != s['sha256'] for s in suites): raise ValueError('reuse binaries differ')
        expected = {(s['name'], c) for s in suites for c in s['cases']}
        prior = json.loads((args.reuse / 'results.json').read_text())
        for row in prior:
            if (row['suite'], row['case']) not in expected: continue
            copied = dict(row, reused_from=str(args.reuse), original_log_stem=row['log_stem'])
            copied['log_stem'] = 'reused-' + row['log_stem']
            for suffix in ('.stdout', '.stderr', '.xml', '.export-error'):
                source = args.reuse / 'logs' / (row['log_stem'] + suffix)
                target = logs / (copied['log_stem'] + suffix)
                if source.exists() and not target.exists(): shutil.copy2(source, target)
            rows.append(copied)
    done = {(r['suite'], r['case']) for r in rows}
    seed = args.output / '_seed'
    work = args.output / '_attempt'
    suite_seed = args.output / '_suite'

    def environment(registry):
        return dict(os.environ, TRAMES_HOME=str(registry))

    def call(registry, argv, timeout=60, check=True):
        result = subprocess.run([str(args.exe), *argv], env=environment(registry),
                                stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout)
        if check and result.returncode:
            raise RuntimeError((argv, result.returncode, result.stderr.decode(errors='replace')))
        return result

    if not seed.exists():
        seed.mkdir()
        capabilities = ('clipboard', 'files', 'host_cli', 'host_exec', 'host_ui', 'mounts', 'ports')
        config = ('version=1\ndefault_environment="gvisor"\n'
                  f'[defaults.resources]\ncpus=4\nmemory="{args.memory_mib}MiB"\n'
                  '[defaults.components]\nvulkan=false\n'
                  '[defaults.display]\nwindows=false\n')
        for capability in capabilities:
            config += '[defaults.interop.' + capability + ']\nenabled=false\n'
        config += '[permission_defaults]\n' + ''.join(c + '=false\n' for c in capabilities)
        config += '[permission_defaults.shares]\n'
        (seed / 'config.toml').write_text(config)
        created = call(seed, ['env', 'create', 'gvisor', '--rootfs', str(args.rootfs)], timeout=120)
        (args.output / 'seed-create.log').write_bytes(created.stdout + created.stderr)
    serial = len(list(logs.glob('*.stdout')))

    def checkpoint():
        save(args.output / 'results.json', rows)
        save(args.output / 'summary.json', dict(platform='whpx', completed=len(rows),
             selected=sum(len(s['cases']) for s in suites),
             counts=dict(Counter(r['status'] for r in rows)),
             complete=len(rows) == sum(len(s['cases']) for s in suites)))

    def allowance(suite, case):
        return max(args.timeout, UPSTREAM_WAIT_TIMEOUTS.get(suite, {}).get(case, 0),
                   windows_waits.get(suite, {}).get(case, 0))

    def attempt(suite, cases):
        nonlocal serial
        if not cases:
            return
        if len(cases) > 1 and TRACEE_WAIT in cases:
            at = cases.index(TRACEE_WAIT)
            attempt(suite, cases[:at]); attempt(suite, [TRACEE_WAIT]); attempt(suite, cases[at + 1:])
            return
        stem = 'chunk-%06d' % serial
        serial += 1
        stdout, stderr, xml = [logs / (stem + ext) for ext in ('.stdout', '.stderr', '.xml')]
        if shutil.disk_usage(args.output).free < 4 * 1024**3:
            raise RuntimeError('less than 4 GiB free disk')
        shutil.copytree(suite_seed, work)
        wrapper = ('ip link set lo up; export GVISOR_PLATFORM_SUPPORT='
                   '32BIT:FALSE,ALIGNMENT_CHECK:FALSE,INT3:TRUE,VSYSCALL:FALSE,MULTIPROCESS:TRUE; '
                   + guest_wrapper(suite, pid2=True, test_on_gvisor=args.test_on_gvisor, mount_fusectl=True))
        if suite in ('socket_ipv4_udp_unbound_external_networking',
                     'socket_ipv6_udp_unbound_external_networking'):
            wrapper = ('ip link add eth0 type bridge; '
                       'ip addr add 192.0.2.1/24 brd + dev eth0; '
                       'ip -6 addr add 2001:db8::1/64 dev eth0; '
                       'ip link set eth0 up; ip route add default dev eth0; '
                       'ip -6 route add default dev eth0; ' + wrapper)
        terminal, wrapper = guest_terminal(suite, wrapper)
        argv = ['env', 'run', 'gvisor', terminal, '--', '/usr/bin/unshare', '-n', '/bin/sh', '-ec',
                wrapper, 'trames-gvisor', '/tmp/gvisor', *guest_binary(suite), *suite_flags(suite),
                '--gtest_color=no', '--gtest_filter=' + ':'.join(cases),
                '--gtest_output=xml:/tmp/gvisor/result.xml']
        progress = Progress(stdout, cases, lambda case: allowance(suite, case) if case else 60)
        started = time.monotonic()
        timed = False
        try:
            with stdout.open('wb') as out, stderr.open('wb') as err:
                process = subprocess.Popen([str(args.exe), *argv], env=environment(work),
                                           stdin=subprocess.DEVNULL, stdout=out, stderr=err)
                try:
                    while process.poll() is None:
                        if progress.remaining() <= 0 or time.monotonic() - started > 60 + sum(allowance(suite, c) for c in cases):
                            timed = 'timeout'; process.kill(); break
                        time.sleep(0.1)
                    process.wait(timeout=10)
                finally:
                    if process.poll() is None:
                        process.kill(); process.wait(timeout=10)
            code = process.returncode
            progress.remaining()
            exported = call(work, ['env', 'run', 'gvisor', '--', '/bin/cat',
                                  '/tmp/gvisor/result.xml'], check=False)
            if exported.returncode == 0:
                xml.write_bytes(exported.stdout)
            else:
                xml.with_suffix('.export-error').write_bytes(exported.stderr)
            parsed = xml_rows(xml, code, cases, stderr) if not timed else None
        finally:
            shutil.rmtree(work)
        if parsed is not None:
            if suite == '32bit':
                for row in parsed:
                    if row['status'] == 'passed':
                        row['raw_status'] = 'passed'; row['status'] = 'not_applicable_guest_abi'
                        row['messages'] = ['LP64 guest; upstream 32BIT:FALSE branch has no assertion']
            rows.extend(dict(r, suite=suite, code=code, log_stem=stem) for r in parsed)
            checkpoint()
            print(len(rows), suite, len(cases), dict(Counter(r['status'] for r in parsed)), flush=True)
        elif len(cases) == 1:
            status, messages = classify(xml, code, timed, cases[0])
            rows.append(dict(suite=suite, case=cases[0], status=status, messages=messages,
                             code=code, seconds=time.monotonic() - started, log_stem=stem))
            checkpoint(); print(len(rows), suite, cases[0], status, flush=True)
        else:
            completed = [c for c in cases if c in progress.completed]
            active = progress.active if progress.active in cases and progress.active not in completed else None
            if completed and len(completed) < len(cases):
                attempt(suite, completed)
                if active: attempt(suite, [active])
                attempt(suite, [c for c in cases if c not in completed and c != active])
            elif active:
                attempt(suite, [active]); attempt(suite, [c for c in cases if c != active])
            else:
                mid = len(cases) // 2
                attempt(suite, cases[:mid]); attempt(suite, cases[mid:])

    try:
        for suite in suites:
            if suite_seed.exists(): shutil.rmtree(suite_seed)
            shutil.copytree(seed, suite_seed)
            call(suite_seed, ['env', 'put', 'gvisor', str(args.inputs / 'bin' / (suite['name'] + '_test')),
                             '/opt/gvisor/' + suite['name'] + '_test', '--executable'])
            remaining = [c for c in suite['cases'] if (suite['name'], c) not in done]
            size = 1 if suite['name'] in SINGLE_CASE_SUITES else args.chunk_size
            for start in range(0, len(remaining), size):
                attempt(suite['name'], remaining[start:start + size])
            shutil.rmtree(suite_seed)
    finally:
        checkpoint()
    expected = {(s['name'], c) for s in suites for c in s['cases']}
    if {(r['suite'], r['case']) for r in rows} != expected or len(rows) != len(expected):
        raise RuntimeError('result identity mismatch')
    print(json.dumps(json.loads((args.output / 'summary.json').read_text())), flush=True)


if __name__ == '__main__':
    main()
