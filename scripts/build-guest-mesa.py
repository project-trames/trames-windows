#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Cross-build the shared patched Mesa EGL/Zink pair for Linux amd64 musl.

Uses the exact patch list and Mesa options from the original Trames frontend.
The SDK supplies Alpine C/C++ headers, CRTs, development libraries and pkg-config
files. Only native build tools run on the build host. Does not install a guest.
"""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tarfile

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('--frontend', type=Path, required=True, help='Original Trames source checkout')
p.add_argument('--source', type=Path, required=True, help='mesa-25.1.9.tar.xz')
p.add_argument('--sysroot', type=Path, required=True)
p.add_argument('--scanner', type=Path, required=True, help='Native wayland-scanner')
p.add_argument('--sdk-manifest', type=Path, help='Pinned SDK package hashes for provenance')
p.add_argument('--linker', type=Path, required=True, help='GNU flavor ld.lld')
p.add_argument('--ar', type=Path, required=True, help='llvm-ar for Linux ELF archives')
p.add_argument('--nm', type=Path, required=True, help='llvm-nm for ELF symbol checks')
p.add_argument('--clang', default='clang')
p.add_argument('--clangxx', default='clang++')
p.add_argument('--meson', default='meson')
p.add_argument('--ninja', default='ninja')
p.add_argument('--jobs', type=int, default=4)
p.add_argument('--work', type=Path)
p.add_argument('--output', type=Path)
a = p.parse_args()
root = Path(__file__).resolve().parents[1]
frontend = a.frontend.resolve()
spec = importlib.util.spec_from_file_location('shared_mesa', frontend / 'scripts/build-zink-gallium.py')
shared = importlib.util.module_from_spec(spec)
spec.loader.exec_module(shared)
digest = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()
assert a.jobs > 0 and digest(a.source) == shared.SOURCE_SHA
sdk = a.sysroot.resolve()
work = (a.work or root / 'target/guest-mesa/amd64-musl').resolve()
work.mkdir(parents=True, exist_ok=True)
out = (a.output or root / 'guest/amd64/musl').resolve()
out.mkdir(parents=True, exist_ok=True)
patches = {name: digest(frontend / 'patches/mesa' / name) for name in shared.PATCHES}
source = work / ('mesa-' + shared.VERSION)
key = hashlib.sha256(json.dumps(patches, sort_keys=True).encode()).hexdigest()
stamp = work / 'source-patches.sha256'
if not stamp.exists() or stamp.read_text().strip() != key:
    if source.exists():
        shutil.rmtree(source)
    with tarfile.open(a.source) as tar:
        for m in tar:
            path = Path(m.name)
            if path.is_absolute() or '..' in path.parts:
                raise ValueError('unsafe Mesa archive member')
        tar.extractall(work)
    for name in shared.PATCHES:
        subprocess.run(['patch', '-p1', '-i', str(frontend / 'patches/mesa' / name)], cwd=source, check=True)
    stamp.write_text(key + '\n')
cxx_headers = next((sdk / 'usr/include/c++').iterdir())
cxx_arch = next(path for path in cxx_headers.iterdir() if path.is_dir() and 'x86_64' in path.name)
# A compiler wrapper keeps the private SDK CRTs in the right order for both
# shared libraries and executable Meson probes; no macOS runtime enters the ELF.
common = ['--target=x86_64-linux-musl', '--sysroot=' + str(sdk)]
link_options = ['--ld-path=' + str(a.linker.resolve()), '-nodefaultlibs', '-nostartfiles']
for name, compiler, extra in [('cc', a.clang, []), ('cxx', a.clangxx,
        ['-nostdinc++', '-isystem', str(cxx_headers), '-isystem', str(cxx_arch)])]:
    wrapper = work / ('musl-' + name)
    command = [shutil.which(compiler) or compiler, *common, *extra]
    wrapper.write_text('#!' + os.sys.executable + '\n' +
        'import os,sys\n' +
        'args=sys.argv[1:]\n' +
        'cmd=' + repr(command) + '\n' +
        'link=not any(x in args for x in ["-c","-E","-S","-fsyntax-only","-r"])\n' +
        'if link:\n' +
        ' cmd+=' + repr(link_options) + '\n' +
        ' cmd+=[] if "-shared" in args else ' + repr([str(sdk / 'usr/lib/Scrt1.o')]) + '\n' +
        ' cmd+=' + repr([str(sdk / 'usr/lib/crti.o')]) + '\n' +
        'cmd+=args\n' +
        'if link:cmd+=' + repr(['-L' + str(sdk / 'usr/lib'), '-L' + str(sdk / 'lib'),
            '-Wl,-rpath-link,' + str(sdk / 'usr/lib'), '-Wl,-rpath-link,' + str(sdk / 'lib'),
            *(['-lstdc++'] if name == 'cxx' else []), '-lm', '-l:libgcc_s.so.1', '-lc', str(sdk / 'usr/lib/crtn.o'),
            '-Wl,--dynamic-linker=/lib/ld-musl-x86_64.so.1']) + '\n' +
        'os.execv(cmd[0],cmd)\n')
    wrapper.chmod(0o755)
protocols = sdk / 'usr/share/pkgconfig/wayland-protocols.pc'
# Alpine's pc file already prefixes pkgdatadir with ${pc_sysrootdir}.
assert '${pc_sysrootdir}' in protocols.read_text()
scanner = a.scanner.resolve()
version = subprocess.check_output([str(scanner), '--version'], stderr=subprocess.STDOUT, text=True).strip().split()[-1]
native_pc = work / 'native-pc'
native_pc.mkdir(exist_ok=True)
(native_pc / 'wayland-scanner.pc').write_text('Name: Wayland Scanner\nDescription: Native protocol generator\nVersion: ' + version + '\nwayland_scanner=' + str(scanner) + '\n')
cross = work / 'cross.ini'
cross.write_text("[binaries]\nc = '" + str(work / 'musl-cc') + "'\ncpp = '" + str(work / 'musl-cxx') + "'\nar = '" + str(a.ar.resolve()) + "'\nnm = '" + str(a.nm.resolve()) + "'\npkg-config = 'pkg-config'\n[properties]\nneeds_exe_wrapper = true\nsys_root = '" + str(sdk) + "'\npkg_config_libdir = ['" + str(sdk / 'usr/lib/pkgconfig') + "', '" + str(sdk / 'usr/share/pkgconfig') + "']\n[host_machine]\nsystem = 'linux'\ncpu_family = 'x86_64'\ncpu = 'x86_64'\nendian = 'little'\n")
env = {**os.environ, 'PKG_CONFIG_PATH_FOR_BUILD': str(native_pc),
       'PATH': str(Path(shutil.which(a.ninja) or a.ninja).resolve().parent) + os.pathsep + os.environ['PATH']}
build = work / 'build'
subprocess.run([a.meson, 'setup', *(['--reconfigure'] if (build / 'build.ninja').exists() else []),
                str(build), str(source), '--cross-file', str(cross), *shared.OPTIONS], env=env, check=True)
targets = {'libEGL.so.1': 'src/egl/libEGL.so.1.0.0',
           'libgallium-' + shared.VERSION + '.so': 'src/gallium/targets/dri/libgallium-' + shared.VERSION + '.so'}
subprocess.run([a.ninja, '-C', str(build), '-j' + str(a.jobs), *targets.values()], env=env, check=True)
for name, path in targets.items():
    shutil.copyfile(build / path, out / name)
    data = (out / name).read_bytes()
    assert data[:6] == b'\x7fELF\x02\x01' and int.from_bytes(data[18:20], 'little') == 62
record = {'mesa': shared.VERSION, 'architecture': 'x86_64-linux-musl',
          'source': 'https://archive.mesa3d.org/mesa-' + shared.VERSION + '.tar.xz',
          'source_sha256': shared.SOURCE_SHA, 'patches': patches, 'options': shared.OPTIONS,
          'recipe_sha256': digest(Path(__file__)),
          'compiler': subprocess.check_output([a.clang, '--version'], text=True).splitlines()[0],
          'meson': subprocess.check_output([a.meson, '--version'], text=True).strip(),
          'linker': subprocess.check_output([str(a.linker), '--version'], text=True).strip(),
          'archiver': subprocess.check_output([str(a.ar), '--version'], text=True).splitlines()[0],
          'wayland_scanner': version,
          'sdk_packages': json.loads(a.sdk_manifest.read_text()) if a.sdk_manifest else None,
          'files': {name: digest(out / name) for name in targets}}
(out / 'mesa-build.json').write_text(json.dumps(record, indent=2) + '\n')
notices = out / 'Notices/Mesa'
notices.mkdir(parents=True, exist_ok=True)
shutil.copyfile(source / 'docs/license.rst', notices / 'license.rst')
for name in shared.PATCHES:
    shutil.copyfile(frontend / 'patches/mesa' / name, notices / name)
shutil.copyfile(frontend / 'scripts/build-zink-gallium.py', notices / 'build-zink-gallium.py')
shutil.copyfile(__file__, notices / Path(__file__).name)
for path in (source / 'src/util/blake3').glob('LICENSE*'):
    shutil.copyfile(path, notices / path.name)
print('Built amd64 Mesa pair:', json.dumps(record['files']), flush=True)
