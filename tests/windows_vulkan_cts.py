#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run selected unmodified Linux AMD64 Vulkan CTS through Windows/WHPX.

This diagnostic preserves QPA, exact selection and binary hashes. It is not a
full mustpass run or conformance submission. Each GPU owns a private registry.
"""
import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import time
import xml.etree.ElementTree as ET


def parse_qpa(path):
    records, active, xml = [], None, []
    if not path.exists(): return records, active
    for line in path.read_text(errors='replace').splitlines():
        if line.startswith('#beginTestCaseResult '):
            active, xml = line.split(' ', 1)[1].strip(), []
        elif line == '#endTestCaseResult' and active:
            node = ET.fromstring('\n'.join(xml)); result = node.find('Result')
            records.append(dict(case=active, status=result.attrib['StatusCode'],
                                message=''.join(result.itertext()).strip()))
            active = None
        elif line.startswith('#terminateTestCaseResult') and active:
            records.append(dict(case=active, status=line.split(' ', 1)[1].strip(),
                                message='CTS terminated the active case'))
            active = None
        elif active: xml.append(line)
    return records, active


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('exe', 'rootfs', 'caselist', 'assets', 'output'):
        parser.add_argument('--' + name, type=Path, required=True)
    parser.add_argument('--device', required=True)
    parser.add_argument('--batch-size', type=int, default=32)
    parser.add_argument('--timeout', type=int, default=600)
    parser.add_argument('--resume', action='store_true')
    parser.add_argument('--seed', type=Path, help='Completed private import from a prior matching output')
    parser.add_argument('--upgrade-seed-icd', action='store_true', help='Clone prior rootfs and verify installation of a changed bundled ICD')
    parser.add_argument('--cts-binary', type=Path, help='Replace the CTS executable from a matching private build')
    args = parser.parse_args()
    for name in ('exe', 'rootfs', 'caselist', 'assets', 'output'):
        setattr(args, name, getattr(args, name).resolve())
    cases = [s.strip() for s in args.caselist.read_text().splitlines() if s.strip()]
    if not cases or len(cases) != len(set(cases)) or not all(c.startswith('dEQP-VK.') for c in cases):
        parser.error('expected unique original Vulkan CTS names')
    args.output.mkdir(parents=True, exist_ok=args.resume)
    sha = lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
    plan = dict(scope='Selected original CTS cases; not full mustpass or certification',
                device_filter=args.device, cases=cases, batch_size=args.batch_size,
                timeout=args.timeout, runner_sha256=sha(args.exe), rootfs_sha256=sha(args.rootfs),
                caselist_sha256=sha(args.caselist), harness_sha256=sha(Path(__file__)),
                icd_sha256=sha(args.assets / 'amd64/glibc/libtrames_vulkan_icd.so'))
    plan['cts_binary_sha256'] = sha(args.cts_binary) if args.cts_binary else None
    if args.seed:
        seed_plan = json.loads((args.seed / 'plan.json').read_text())
        plan['seed'] = dict(path=str(args.seed.resolve()), plan_sha256=sha(args.seed/'plan.json'),
                            icd_sha256=seed_plan['icd_sha256'], upgrade_icd=args.upgrade_seed_icd)
    if args.resume and json.loads((args.output / 'plan.json').read_text()) != plan:
        raise ValueError('resume inputs differ')
    (args.output / 'plan.json').write_text(json.dumps(plan, indent=2))
    registry = args.output / 'registry'
    env = dict(os.environ, TRAMES_HOME=str(registry), TRAMES_GUEST_ASSETS=str(args.assets),
               TRAMES_VULKAN_DEVICE=args.device)
    def call(argv, timeout=120, check=True):
        p = subprocess.run([str(args.exe), *argv], env=env, stdin=subprocess.DEVNULL,
                           capture_output=True, timeout=timeout)
        if check and p.returncode:
            raise RuntimeError((argv, p.returncode, p.stderr.decode(errors='replace')))
        return p
    if not registry.exists():
        if args.seed:
            seed_plan = json.loads((args.seed / 'plan.json').read_text())
            if seed_plan['rootfs_sha256'] != plan['rootfs_sha256']:
                raise ValueError('seed rootfs differs')
            if seed_plan['icd_sha256'] != plan['icd_sha256'] and not args.upgrade_seed_icd:
                raise ValueError('seed ICD differs; explicit --upgrade-seed-icd required')
            seed_env = dict(env, TRAMES_HOME=str((args.seed / 'registry').resolve()))
            snapshot = subprocess.run([str(args.exe), 'env', 'list'], env=seed_env,
                                      capture_output=True, check=True, timeout=30)
            entries = json.loads(snapshot.stdout)['environments']
            if len(entries) != 1 or entries[0]['running']: raise ValueError('seed must be a stopped private CTS environment')
            shutil.copytree(args.seed / 'registry', registry)
        else:
            registry.mkdir()
    if not any((registry / 'environments').glob('*/instance.toml')):
        capabilities = ('clipboard', 'files', 'host_cli', 'host_exec', 'host_ui', 'mounts', 'ports')
        config = ('version=1\ndefault_environment="cts"\n'
                  '[defaults.resources]\ncpus=4\nmemory="4096MiB"\n'
                  '[defaults.components]\nvulkan=true\n'
                  '[defaults.display]\nwindows=false\n'
                  '[defaults.network]\nmode="none"\n')
        for c in capabilities: config += '[defaults.interop.' + c + ']\nenabled=false\n'
        config += '[permission_defaults]\n' + ''.join(c + '=false\n' for c in capabilities)
        config += '[permission_defaults.shares]\n'
        (registry / 'config.toml').write_text(config)
        p = call(['env', 'create', 'cts', '--rootfs', str(args.rootfs)], timeout=900)
        (args.output / 'create.log').write_bytes(p.stdout + p.stderr)
    installed = call(['env', 'run', 'cts', '--', '/bin/cat', '/usr/lib/libtrames_vulkan_icd.so'])
    if hashlib.sha256(installed.stdout).hexdigest() != plan['icd_sha256']:
        raise ValueError('installed guest ICD does not match the requested bundle')
    report = json.loads((args.output / 'results.json').read_text()) if args.resume else dict(
        cases=[], attempts=[], infrastructure_error=None)
    guest_binary = '/opt/cts/deqp-vk'
    if args.cts_binary:
        guest_binary += '-' + plan['cts_binary_sha256'][:12]
        marker = args.output / 'deployed-cts.json'
        if not marker.exists():
            existing = call(['env', 'run', 'cts', '--', '/usr/bin/sha256sum', guest_binary],
                            check=False, timeout=180)
            reused = existing.returncode == 0
            if not reused:
                call(['env', 'put', 'cts', str(args.cts_binary.resolve()), guest_binary, '--executable'], timeout=300)
                existing = call(['env', 'run', 'cts', '--', '/usr/bin/sha256sum', guest_binary], timeout=180)
            if existing.stdout.decode('ascii').split()[0] != plan['cts_binary_sha256']:
                raise ValueError('installed guest CTS ELF hash mismatch')
            marker.write_text(json.dumps({'guest': guest_binary, 'sha256': plan['cts_binary_sha256'],
                                          'reused_seed_binary': reused}))
    done = {r['case'] for r in report['cases']}
    pending = [c for c in cases if c not in done]
    prefix = hashlib.sha256(str(args.output).encode()).hexdigest()[:12]
    def save():
        report['counts'] = dict(Counter(r['status'] for r in report['cases']))
        report['remaining'] = len(pending)
        report['complete'] = not pending and not report['infrastructure_error']
        temporary = args.output / 'results.tmp'
        temporary.write_text(json.dumps(report, indent=2)); temporary.replace(args.output / 'results.json')
    try:
        while pending:
            batch = pending[:args.batch_size]
            name = prefix + '-attempt-%04d' % len(report['attempts'])
            text = args.output / (name + '.txt'); text.write_text('\n'.join(batch) + '\n')
            call(['env', 'put', 'cts', str(text), '/opt/cts/' + name + '.txt'])
            command = [guest_binary, '--deqp-archive-dir=/opt/cts/data',
                       '--deqp-caselist-file=/opt/cts/' + name + '.txt',
                       '--deqp-log-filename=/opt/cts/' + name + '.qpa',
                       '--deqp-log-images=disable', '--deqp-log-shader-sources=disable',
                       '--deqp-log-flush=enable', '--deqp-watchdog=enable']
            shell = ('cd /opt/cts; export LD_LIBRARY_PATH=/opt/cts/lib '
                     'VK_DRIVER_FILES=/usr/share/vulkan/icd.d/trames.json; exec ' + shlex.join(command))
            started = time.monotonic(); timed = False
            with (args.output / (name + '.stdout')).open('wb') as out, (args.output / (name + '.stderr')).open('wb') as err:
                process = subprocess.Popen([str(args.exe), 'env', 'run', 'cts', '--', '/bin/sh', '-ec', shell],
                                           env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=err)
                try: process.wait(timeout=args.timeout)
                except subprocess.TimeoutExpired: timed = True; process.kill(); process.wait(timeout=15)
                finally:
                    if process.poll() is None: process.kill(); process.wait(timeout=15)
            exported = call(['env', 'run', 'cts', '--', '/bin/cat', '/opt/cts/' + name + '.qpa'], check=False)
            qpa = args.output / (name + '.qpa')
            if exported.returncode == 0: qpa.write_bytes(exported.stdout)
            else: (args.output / (name + '.export-error')).write_bytes(exported.stderr)
            records, active = parse_qpa(qpa)
            if active: records.append(dict(case=active, status='Timeout' if timed else 'Crash',
                                            message='Incomplete active CTS case; runner exit=' + str(process.returncode)))
            if not records: raise RuntimeError('No QPA case marker/result: ' + name + '; runner exit=' + str(process.returncode))
            if any(r['case'] not in batch for r in records) or len({r['case'] for r in records}) != len(records):
                raise RuntimeError('Unexpected/duplicate CTS case result')
            report['attempts'].append(dict(name=name, exit_code=process.returncode, timeout=timed,
                                           seconds=time.monotonic() - started, requested=len(batch)))
            report['cases'].extend(records)
            done = {r['case'] for r in records}; pending = [c for c in pending if c not in done]
            save(); print(args.device, len(report['cases']), len(cases), report['counts'], flush=True)
    except Exception as error:
        report['infrastructure_error'] = str(error)
        raise
    finally: save()


if __name__ == '__main__': main()
