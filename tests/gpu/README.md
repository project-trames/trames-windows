# Windows GPU acceptance

`build.py` cross-builds the original compute oracle and a real Wayland GPU/SHM
client using private Linux amd64 SDKs. The compute shader and its source are
included; the mixed client uses two swapchain generations, 16 GPU frames,
a rotated/scaled half-transparent SHM child and an opaque root with alpha=0.
It dispatches Wayland configure events between presents.

```sh
python3 tests/gpu/build.py --headers /sdk/Vulkan-Headers/include \
  --musl-sysroot /sdk/alpine --wayland-headers /sdk/wayland/include \
  --wayland-libdir /sdk/alpine-wayland/usr/lib --include /sdk/xcb/include \
  --linker /tools/ld.lld
```

Install `vulkan-loader`, `vulkan-tools` and Wayland client dependencies in an
amd64 test environment. Import the resulting client, shader and mixed fixture
with `trames env put` while the environment is stopped. Run the compute client
in `coherent`, `template` and `batch` modes. Restart with
`TRAMES_VULKAN_DEVICE=Intel` to select the integrated GPU; guest device index
remains zero because Runtime exposes one selected physical device per session.

`capabilities.py --exe PATH --environment NAME` is a separate control-protocol
negative test. It intentionally supplies an event handle as a GPU allocation,
checks disconnection before import, verifies Runtime still answers, then stops
the test environment to drain the parked workload. It requires no other
presenter and does not count as pixel presentation acceptance.

`../native/gpu.ps1` runs on the interactive desktop using the case JSON under
`target/gpu-ui-case.json` (`name`, `mode`: cube/mixed/shm/fallback). It uses the
built desktop bundle and the `alpine-native` acceptance environment. The test
captures actual Vulkan output under `target/gpu-matrix/NAME`; normal presentation
does not read GPU pixels back. The existing SHM acceptance client is used for
native title/icon/resize/close and software fallback. OS mouse/key injection
still requires an unlocked input desktop.

`frame-clock` is a real Wayland wire-protocol regression. It alternates two SHM
buffers across eight presentations, sleeping 30 ms between frames, and requires
the callback timestamps to advance (with normal 32-bit wrap semantics). A
frontend that acknowledges every new image with timestamp zero fails this test,
even if ordinary animation clients keep drawing. It needs Wayland client
libraries; it does not link the guest Vulkan loader. Import it into the existing
stopped dev guest and run it with the installed dev presenter attached.

`firefox-webgl2.html` draws a real WebGL2 shader triangle, waits for twelve
animation callbacks, then reads the pixel and checks for context loss/GL errors.
RGBA endpoints must match exactly; the half-valued green channel permits one
UNORM quantization step around 128. The result is shown in the page and serialized
into its ordinary Wayland window title, which the native acceptance harness can
read without privileged browser automation. Run the original Firefox with the
installed dev session's normal environment; no graphics preferences or sandbox
bypass are needed. Native GPU-frame capture and natural close/CLI exit are
checked separately. The original `about:support#graphics` page provides the
browser's compositor/driver report.

## CUDA on Windows Dev

Use a **trusted**, stopped Dev environment with amd64 glibc Linux, a shell,
coreutils, a writable `/usr/lib/wsl` and the 4-vCPU, 4096-MiB Guest profile.
The tested Windows PC had an RTX 4070 SUPER, NVIDIA 610.88, the Windows
WSL Linux loaders and the matching Linux libraries in DriverStore.
The installation uses local driver files. No running WSL distribution or
Docker daemon is needed for the probe. The GPU address space is shared
within a Windows process. Leave the experiment off for unrelated sessions.

Compile the probe on amd64 Linux and copy the ELF to `target/cuda-vector`
in the Windows checkout. A CUDA toolkit is unnecessary for this step.

```sh
cc -O2 -Wall -Wextra -Werror tests/gpu/cuda-vector.c -ldl -o cuda-vector
```

From Windows PowerShell, change the environment name if necessary.

```powershell
python scripts/prepare-cuda.py --environment cuda-dev --nvml --probe target/cuda-vector
```

The script checks the installed Dev registry and discovers the active signed
display driver. It preflights destination files, imports missing components
and verifies SHA-256 after staging. A different file at an existing destination
stops preparation. Review staged files when changing the driver. The optional
`--nvml` stages NVML and `nvidia-smi`. The optional `--probe` installs the
ELF under a content-derived name in `/opt`. By default the script tests both
kernels. Use `--kernel hosted` or `--kernel guest` to select one.

Expect the device name, driver, memory and
`vector_add=PASS elements=65539 rounds=3 launches=1027` twice. The test
loads PTX with the actual driver and checks every result, including the
last partial block and a complete hardware queue slot wrap.

For another application, set `TRAMES_DXG_EXPERIMENTAL=1` on the Windows
process that **starts** the environment. Set the Linux library search path
inside it. The following PowerShell block scopes the opt-in to these calls.

```powershell
$cli = "$env:LOCALAPPDATA\Programs\Trames\dev\trames.exe"
$prior = $env:TRAMES_DXG_EXPERIMENTAL
try {
    $env:TRAMES_DXG_EXPERIMENTAL = '1'
    $cmd = @('/usr/bin/env', 'LD_LIBRARY_PATH=/usr/lib/wsl/lib',
             '/usr/lib/wsl/lib/nvidia-smi', '--query-gpu=name,driver_version,memory.total',
             '--format=csv,noheader')
    & $cli env run cuda-dev --kernel hosted --no-pty -- @cmd
    & $cli env run cuda-dev --kernel guest --offline --cpus 4 --memory-mib 4096 -- @cmd
} finally {
    $env:TRAMES_DXG_EXPERIMENTAL = $prior
}
```

Only basic NVML identification and memory queries have been verified.
The default dashboard can show missing sensor and utilization data.
See [DXG](../../runtime/docs/architecture/dxg.md) for supported layouts.

### Optional offline inference check

The additional test expects user-provided TEI 1.9.4 files in
`/opt/tei-cuda`. Place the executable `entrypoint.sh` and
`text-embeddings-router` there, matching shared libraries in `lib/` and
the complete local Qwen/Qwen3-Embedding-0.6B snapshot in `model/`.
The tested revision was `97b0c614be4d77ee51c0cef4e5f07c00f9eb65b3`.
Prepare NVML as above. The guest also needs Bash with TCP redirection and
GNU timeout. Run from Windows with the environment stopped.

```powershell
python tests/gpu/cuda-embeddings.py --environment cuda-dev
```

The test starts the original entrypoint on guest loopback port 17891, posts
a five-string batch to `/embed`, and stops the server. It requires the CUDA
backend log and GPU response header, checks vector shapes and norms, and
compares Guest against Hosted. To compare each kernel to a separate saved
response, pass `--reference path/to/response.json` containing the JSON array
for the exact request in the script. See the
[hardware results](../../runtime/docs/validation/windows-cuda-20261227.md).
