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
