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
