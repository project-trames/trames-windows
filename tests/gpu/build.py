#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Cross-build the real Linux amd64 Vulkan/Wayland pixel oracles."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
p = argparse.ArgumentParser(description=__doc__)
for name in ['headers', 'musl-sysroot', 'wayland-headers', 'wayland-libdir', 'linker']:
    p.add_argument('--' + name, type=Path, required=True)
p.add_argument('--include', type=Path, action='append', default=[])
p.add_argument('--clang', default='clang')
p.add_argument('--output', type=Path)
a = p.parse_args()
root = Path(__file__).resolve().parent
out = (a.output or root.parents[1] / 'target/gpu-fixtures').resolve()
out.mkdir(parents=True, exist_ok=True)
libs = a.musl_sysroot.resolve() / 'usr/lib'
cc = [a.clang, '--target=x86_64-linux-musl', '--sysroot=' + str(a.musl_sysroot.resolve()),
      '--ld-path=' + str(a.linker.resolve()), '-nodefaultlibs', '-nostartfiles', '-O2',
      '-I' + str(a.headers.resolve()), '-I' + str(a.wayland_headers.resolve()), '-I' + str(root),
      *['-I' + str(i.resolve()) for i in a.include], '-L' + str(libs), '-L' + str(a.wayland_libdir.resolve())]
def build(name, sources, extra=(), *, vulkan=True):
    subprocess.run([*cc, '-pie', str(libs / 'Scrt1.o'), str(libs / 'crti.o'),
                    *map(str, sources), *extra, *(['-l:libvulkan.so.1'] if vulkan else []), '-lc', str(libs / 'crtn.o'),
                    '-Wl,--dynamic-linker=/lib/ld-musl-x86_64.so.1', '-o', str(out / name)], check=True)
build('vulkan-compute', [root / 'vulkan-compute.c'])
build('mixed-wsi', [root / 'mixed-wsi.c', root / 'wayland-target.c', root / 'xdg-shell-protocol.c'],
      ['-DTRAMES_WSI_WAYLAND', '-l:libwayland-client.so.0'])
build('frame-clock', [root / 'frame-clock.c', root / 'xdg-shell-protocol.c'],
      ['-l:libwayland-client.so.0'], vulkan=False)
shutil.copy2(root / 'vulkan-compute.spv', out / 'vulkan-compute.spv')
digest = lambda f: hashlib.sha256(f.read_bytes()).hexdigest()
(out / 'build.json').write_text(json.dumps({
    'source_sha256': {f.name: digest(f) for f in sorted(root.iterdir()) if f.suffix in ('.c', '.h', '.comp', '.spv')},
    'binary_sha256': {name: digest(out / name) for name in ['vulkan-compute', 'mixed-wsi', 'frame-clock', 'vulkan-compute.spv']},
}, indent=2) + '\n')
print(out)
