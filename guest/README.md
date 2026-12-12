# Linux amd64 GPU SDK

`build-gui.ps1` copies locally built `guest/amd64/{musl,glibc}` into the desktop
bundle. The Runtime cold-start installer validates the guest ISA/libc and reuses
an installed matching ICD. `components.vulkan = "auto"` enables the bridge when
bundled or installed; `false` revokes the guest capability without deleting data.
Explicit `true` reports a missing SDK as a startup error.

Build from the original [Trames frontend](https://github.com/project-trames/trames-ipad/tree/main/accelerator/vulkan)
(`accelerator/vulkan`) and the Windows repository's exact Runtime stub:

```sh
python3 scripts/build-guest-vulkan.py \
  --frontend ../trames/accelerator/vulkan \
  --headers /path/to/Vulkan-Headers/include \
  --musl-sysroot /path/to/alpine-amd64-sdk \
  --glibc-sysroot /path/to/debian-amd64-sdk \
  --linker /path/to/ld.lld
```

SDKs are private sysroots with libc headers and link libraries; host packages and
system loader settings are not changed. Either libc argument may be omitted.
`TRAMES_GUEST_ASSETS` selects another absolute SDK root. The build manifest records
all frontend source hashes, the Runtime call stub and produced ELF hashes.

## OpenGL / Firefox through Zink

On a macOS or Linux build host, build the paired Mesa EGL and Gallium libraries
with the same patches used by the original frontend. Use an Alpine or Debian amd64 SDK
with libc and C++ headers/CRTs, libdrm/expat/zlib/Wayland development libraries,
Vulkan headers and wayland-protocols pkg-config files. Native build tools need
Python with Meson/Mako/PyYAML/packaging, Ninja, Bison > 2.3, Flex, pkg-config and
wayland-scanner; the archiver and symbol tool must support ELF.

```sh
python3 scripts/build-guest-mesa.py --frontend ../trames \
  --source /sources/mesa-25.1.9.tar.xz --sysroot /sdk/alpine-amd64 \
  --scanner /tools/wayland-scanner --linker /tools/ld.lld \
  --ar /tools/llvm-ar --nm /tools/llvm-nm
```

The source archive hash and shared patch list are checked before building.
`--sdk-manifest` optionally records the official SDK package hashes. Output goes
to `guest/amd64/musl`, with a build record and Mesa notices. Copy this guest SDK
to the native Windows checkout before the normal `build-gui.ps1 -Release -Install`.
The signed distro dependencies, including `mesa-gles` for GLES clients, remain
ordinary guest packages. The builder does not execute a Linux target binary.

Cold startup validates the guest ISA and libc, and installs the app-owned
libraries under `/usr/local/lib/trames/graphics`. The Runtime rejects incomplete
pairs and preserves unchanged inodes. With Vulkan enabled, the Windows product
prepends that directory and selects Zink/native Wayland WSI in the guest session
environment. With Vulkan disabled, it uses the distro's normal graphics library
search path; the distro-owned Mesa libraries are never replaced. No Firefox
force-enable preference, software Vulkan device or GL version override is set.

The default target is Alpine (musl). For Debian, repeat the command with
`--libc glibc --sysroot /sdk/debian-amd64`. Use a Debian multiarch sysroot with
the GCC and libstdc++ development trees under `usr`, target linker scripts,
startup objects, `libglvnd-dev`, `libglvnd-core-dev` and `libegl1`. Keep the two
build directories separate. The Debian builder enables GLVND and bundles
the SDK's EGL loader alongside `libEGL_mesa.so.0` and Gallium. Include
`libgl1`, `libglvnd0`, `libdrm2`, `libwayland-client0` and `libvulkan1` in the
Debian guest. The Windows session selects the private EGL vendor manifest
only when the graphics stack is active. This keeps Firefox and the vendor
on the same GL dispatch table without modifying system GL libraries.

Package both output directories, including `Notices` and the build records.
Rebuild the paired ICDs from the same frontend as the Runtime pin. Firefox ESR
can require robust EGL contexts. Zink needs native robust buffer access and
image robustness for this path.
