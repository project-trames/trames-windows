#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the original shared ICD frontend for Windows' Linux amd64 guests.

Requires the project-trames/trames frontend checkout, pinned Vulkan headers,
clang/ld.lld and at least one private Linux libc SDK. Does not install packages.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--frontend', type=Path, required=True, help='trames/accelerator/vulkan')
parser.add_argument('--headers', type=Path, required=True, help='Vulkan-Headers/include')
parser.add_argument('--musl-sysroot', type=Path)
parser.add_argument('--glibc-sysroot', type=Path)
parser.add_argument('--clang', default='clang')
parser.add_argument('--linker', type=Path, required=True, help='LLVM ld.lld (or an existing GNU-flavor wrapper)')
parser.add_argument('--output', type=Path)
args = parser.parse_args()
root = Path(__file__).resolve().parents[1]
out = (args.output or root / 'guest').resolve()
frontend = args.frontend.resolve()
stub = root / 'runtime/crates/trames-vulkan/guest/calls-amd64.S'
if not stub.is_file():
    # Development work copies may point at the already checked out Runtime.
    parser.error('initialize the exact runtime submodule before building guest assets')
if not (args.musl_sysroot or args.glibc_sysroot):
    parser.error('provide --musl-sysroot and/or --glibc-sysroot')
def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()
records = {}
for libc, sdk in [('musl', args.musl_sysroot), ('glibc', args.glibc_sysroot)]:
    if sdk is None:
        continue
    sdk = sdk.resolve()
    library = sdk / ('usr/lib' if libc == 'musl' else 'usr/lib/x86_64-linux-gnu')
    destination = out / 'amd64' / libc / 'libtrames_vulkan_icd.so'
    destination.parent.mkdir(parents=True, exist_ok=True)
    command = [args.clang, '--target=x86_64-linux-' + ('musl' if libc == 'musl' else 'gnu'),
               '--sysroot=' + str(sdk), '--ld-path=' + str(args.linker.resolve()),
               '-nodefaultlibs', '-nostartfiles', '-O2', '-shared', '-fPIC', '-fvisibility=hidden',
               '-I' + str(args.headers.resolve()), '-I' + str(frontend), '-L' + str(library),
               str(frontend / 'icd.c'), str(stub), '-lc', '-Wl,--no-undefined', '-Wl,-z,noexecstack',
               '-o', str(destination)]
    subprocess.run(command, check=True)
    data = destination.read_bytes()
    if data[:7] != b'\x7fELF\x02\x01\x01' or int.from_bytes(data[16:18], 'little') != 3 or int.from_bytes(data[18:20], 'little') != 62:
        raise ValueError('ICD is not a dynamic ELF64 amd64 library')
    records[str(destination.relative_to(out))] = digest(destination)
shutil.copy2(root / 'runtime/LICENSE', out / 'GPL-3.0.txt')
(out / 'vulkan-build.json').write_text(json.dumps({
    'target': 'amd64', 'profile': 65542, 'stub_sha256': digest(stub),
    'frontend_sha256': {p.name: digest(p) for p in sorted(frontend.iterdir()) if p.suffix in ('.c', '.inc', '.S')},
    'files': records,
}, indent=2) + '\n')
print('Built guest ICD assets in', out)
