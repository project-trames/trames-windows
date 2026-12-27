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

### Run another application

Use `--cuda` on the Windows command that launches the environment. It
appends the Linux driver directory to `PATH` and `LD_LIBRARY_PATH` for
the session. Supply an absolute executable to `env run`. The following
commands use `/usr/bin/env` for name lookup.

```powershell
$cli = "$env:LOCALAPPDATA\Programs\Trames\dev\trames.exe"
& $cli env run cuda-dev --cuda --kernel hosted --no-pty -- /usr/bin/env nvidia-smi
& $cli env run cuda-dev --cuda --kernel guest --offline --cpus 4 --memory-mib 4096 -- /usr/bin/env nvidia-smi
```

For a resident session, enable CUDA on `start` or `restart`. Its Linux
processes, including subsequent `exec` calls, share that grant.

```powershell
& $cli env start cuda-dev --cuda --kernel guest --offline --cpus 4 --memory-mib 4096
try {
    & $cli env exec cuda-dev --no-pty -- /usr/bin/env nvidia-smi -L
} finally {
    & $cli env stop cuda-dev
}
```

Place the flag just after the environment name or after `--kernel MODE`.
The flag is never saved. Without the legacy Windows process setting
`TRAMES_DXG_EXPERIMENTAL=1`, restarting without the flag removes the
device. Setting a variable inside Linux cannot enable it.

### Optional CUDA Runtime and PyTorch checks

Compile the CUDA Runtime probe on amd64 Linux with the CUDA 12.9 toolkit.
Select the target architecture for your GPU. The command below targets
the RTX 4070 SUPER. The link-time driver stub stays on the build machine.

```sh
nvcc --std=c++17 -O2 -arch=sm_89 -cudart=static -Xcompiler -pthread \
    tests/gpu/cuda-runtime.cu -L/usr/local/cuda/lib64/stubs -lcuda -o cuda-runtime
```

Copy the executable to `target/cuda-runtime` on Windows. The preparation
script runs each mode in a separate Linux process. All eleven modes require
a passing result, including repeated unaligned host registration, unified
memory, VMM aliases, three concurrent callers, graph replay, callbacks,
asynchronous pool allocation and device reset. The optional `--telemetry`
includes NVML and checks 32 CSV fields for identity, memory, sensors,
performance state, clocks, power and PCIe status. It also parses the
full `nvidia-smi -q -x` report, checks `-q -d UTILIZATION,CLOCK` history
and compares all supported clock rows when testing both kernels.
An unavailable optional feature may be reported as `N/A`. The read-only
device grant excludes the `accounted_processes` list. Use `--nvml` alone
on hardware without all the tested sensors or clock tables.

```powershell
python scripts/prepare-cuda.py --environment cuda-dev --telemetry --probe target/cuda-vector --runtime-probe target/cuda-runtime
```

If CUDA-enabled PyTorch and cuDNN are installed in Linux, supply the
absolute path of that environment's Python executable. The script
copies only the test source in addition to the local driver components.
The check uses synthetic tensors, verifies CUDA placement and compares
the results with CPU reference values. No package or model download is
required. The Python path below is an example.

```powershell
python scripts/prepare-cuda.py --environment cuda-dev --pytorch /opt/venv/bin/python3
```

Host process enumeration and clock or power changes are outside this
grant. The process table in `nvidia-smi` cannot establish that a Windows
GPU is idle. See [DXG](../../runtime/docs/architecture/dxg.md) for the
supported layouts and shared address-space limits.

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
