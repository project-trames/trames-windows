#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Cross-build unchanged Linux AMD64 Vulkan CTS with a private GNU sysroot."""
import argparse
import hashlib
import json
from pathlib import Path
import shlex
import subprocess


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for name in ('source', 'sysroot', 'clang', 'clangxx', 'linker', 'ar', 'ranlib', 'cmake', 'ninja', 'output'):
        p.add_argument('--' + name, type=Path, required=True)
    p.add_argument('--jobs', type=int, default=6)
    p.add_argument('--build-directory', type=Path, help='Reuse an existing matching CMake build')
    a = p.parse_args()
    for name, value in vars(a).items():
        # Preserve tool symlink names: clang++ and llvm-ranlib select their mode
        # from argv[0], so resolving them to clang / llvm-ar changes behavior.
        if isinstance(value, Path): setattr(a, name, value.absolute())
    a.output.mkdir(parents=True, exist_ok=True)
    for name, compiler in [('cc', a.clang), ('cxx', a.clangxx)]:
        command = [str(compiler), '-Wno-unused-command-line-argument', '--target=x86_64-linux-gnu',
                   '--sysroot=' + str(a.sysroot), '--gcc-toolchain=' + str(a.sysroot / 'usr'),
                   '--ld-path=' + str(a.linker)]
        wrapper = a.output / name
        wrapper.write_text('#!/bin/sh\nexec ' + shlex.join(command) + ' "$@"\n')
        wrapper.chmod(0o755)
    # Set all target tools before CMake's initial compiler detection. Host ar /
    # ranlib can silently create archives without an ELF symbol index on macOS.
    settings = dict(CMAKE_SYSTEM_NAME='Linux', CMAKE_SYSTEM_PROCESSOR='x86_64',
                    CMAKE_C_COMPILER=a.output / 'cc', CMAKE_CXX_COMPILER=a.output / 'cxx',
                    CMAKE_AR=a.ar, CMAKE_RANLIB=a.ranlib, CMAKE_FIND_ROOT_PATH=a.sysroot,
                    CMAKE_FIND_ROOT_PATH_MODE_PROGRAM='NEVER', CMAKE_FIND_ROOT_PATH_MODE_LIBRARY='ONLY',
                    CMAKE_FIND_ROOT_PATH_MODE_INCLUDE='ONLY', CMAKE_TRY_COMPILE_TARGET_TYPE='STATIC_LIBRARY')
    toolchain = a.output / 'toolchain.cmake'
    toolchain.write_text(''.join('set(' + key + ' "' + str(value) + '")\n' for key, value in settings.items()))
    build = a.build_directory or a.output / 'build'
    configure = [str(a.cmake), '-S', str(a.source), '-B', str(build), '-G', 'Ninja',
                 '-DCMAKE_TOOLCHAIN_FILE=' + str(toolchain), '-DCMAKE_MAKE_PROGRAM=' + str(a.ninja),
                 '-DCMAKE_BUILD_TYPE=Release', '-DCMAKE_C_FLAGS_RELEASE=-O1 -DNDEBUG -g0',
                 '-DCMAKE_CXX_FLAGS_RELEASE=-O1 -DNDEBUG -g0', '-DDE_PTR_SIZE=8', '-DDE_CPU=DE_CPU_X86_64',
                 '-DDEQP_TARGET=default', '-DDEQP_USE_HEADLESS=ON', '-DDEQP_DISABLE_VK_VIDEO_TESTS=ON', '-DDEQP_SUPPORT_DRM=OFF',
                 '-DCMAKE_DISABLE_FIND_PACKAGE_X11=TRUE', '-DCMAKE_DISABLE_FIND_PACKAGE_XCB=TRUE',
                 '-DCMAKE_DISABLE_FIND_PACKAGE_Wayland=TRUE']
    compile_command = [str(a.ninja), '-C', str(build), '-j' + str(a.jobs), 'deqp-vk']
    for command, name in [(configure, 'configure.log'), (compile_command, 'compile.log')]:
        with (a.output / name).open('wb') as log:
            subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
    binary = build / 'external/vulkancts/modules/vulkan/deqp-vk'
    header = binary.read_bytes()[:20]
    if header[:6] != b'\x7fELF\x02\x01' or header[18:20] != b'\x3e\x00':
        raise RuntimeError('expected little-endian ELF64 AMD64')
    record = dict(architecture='amd64', scope='Linux CTS diagnostic; WSI/video not built',
                  configure=configure, compile=compile_command,
                  binary_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                  source_cmake_sha256=hashlib.sha256((a.source / 'CMakeLists.txt').read_bytes()).hexdigest())
    (a.output / 'build.json').write_text(json.dumps(record, indent=2) + '\n')
    print(binary)


if __name__ == '__main__': main()
