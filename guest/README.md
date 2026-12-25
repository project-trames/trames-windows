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

## VA-API video decode

The Windows host uses the Windows SDK and D3D11 video decode. Install a Linux
amd64 VA driver in each supported guest SDK before building the desktop product.
Run the following from the Windows repository on a Linux build host with libva
headers and both target compilers. Use target sysroot wrappers for other toolchains.

```sh
for abi in glibc musl; do
    compiler=gcc
    if [ "$abi" = musl ]; then compiler=musl-gcc; fi
    TRAMES_VIDEO_ARCH=amd64 TRAMES_VIDEO_CC="$compiler" \
    TRAMES_VIDEO_OUTPUT="$PWD/guest/amd64/$abi" \
        bash runtime/scripts/build-video-guest.sh
done
```

Keep the paired `trames_drv_video.so` in each ABI directory. Rebuild the Guest
RAM templates and set `TRAMES_SESSION_IMAGES` to their directory when running
`scripts/build-gui.ps1 -Release -Install`. Both kernels use `components.vaapi`.
Auto requires a matching driver and host capability. False removes the grant on
cold start and leaves the file in place. True requires both. The device works
without Vulkan or a desktop. The adapter follows `TRAMES_VULKAN_DEVICE` by name
when set. Set `TRAMES_VIDEO_TRACE=1` on the host to log the adapter and failures.

This path supports progressive 8-bit H.264 4:2:0 with NV12 output. The guest
driver passes picture parameters, scaling matrices and compressed slices to the
native decoder. Frame reads and CPU mappings download on demand. When Zink and video
are both enabled, the launcher also exposes the VA driver directory on the
graphics library search path for sandboxed Firefox. The decoder samples the
Vulkan adapter choice and exports two GPU textures for import, keeping native
handles on the host. Video-only sessions still work without Vulkan.

For a browser check, use a graphical session with its presenter attached.
Start the Dev environment with `TRAMES_VIDEO_TRACE=1` on the host. Copy
`runtime/tests/perf/firefox-video.py` and
`runtime/tests/acceptance/release/guest.py` into the guest. Run
`python3 firefox-video.py clip.mp4 guest.py` with a short fast-start H.264 clip.
Verify VA initialization, frame callbacks, both R8 and RG8 imports in the
host log, and no D3D11VA CPU readback. A completed video alone can be software
decoded.

The RTX 4070 SUPER passed Firefox 142 H.264 playback on Hosted and Guest.
The UHD 770 with Windows driver 30.0.101.1002 passed Vulkan and EGL pixel
checks, but Firefox could stall before the page loaded. A pending GPU
wait also delayed shutdown. Intel browser playback is still unverified.

Build the Linux driver probe with `cc runtime/tests/abi/guest/video_vaapi.c -ldl
-o video-vaapi` and run it inside the environment. A libva and FFmpeg installation
can also exercise the full API on an H.264 stream.

```sh
ffmpeg -xerror -hwaccel vaapi -hwaccel_device /dev/dri/renderD128 \
    -hwaccel_output_format vaapi -i sample.h264 -vf hwdownload,format=nv12 \
    -c:v rawvideo -f framemd5 -
```
