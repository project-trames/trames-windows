# Windows compatibility diagnostics

Run native AMD64 Windows with WHPX enabled. Tests use the shared Runtime Linux
ABI and native Windows GPU drivers. Python 3 is the only harness dependency.
They create private registries under the requested output; existing product
environments are not used. Host interoperability is denied.

## gVisor

Prepare the pinned Runtime `tests/gvisor` AMD64 artifacts using its original
README. The input directory must contain `bin`, `build-record.json`,
`expanded.json`, and the original `inventory.json`. Copy Runtime's unchanged
`run.py`, `chunks.py`, `integrity.py`, and `upstream.json` into `harness` inside
that directory. The custom rootfs needs `/bin/sh`, `ip`, `/usr/bin/unshare`, Bash
and its loader, the original runfiles under `/opt/gvisor/runfiles`, and the
independent peer fixture under `/opt/gvisor/peer-fixture`.

```powershell
python tests/windows_gvisor.py --exe target/desktop/trames.exe `
  --inputs target/compat-inputs --rootfs C:/fixtures/gvisor-rootfs.tar.gz `
  --output target/gvisor-whpx
```

Selection comes from the checked inventory, including upstream disabled cases
and graph blockers in the integrity report. Passing results require original
GTest XML and a consistent process exit status. Aborted/timed out chunks split
into smaller retries. Each attempt clones a stopped store, enters a guest network
namespace and runs the test as PID 2. External UDP suites receive a guest-only
bridge eth0, documented addresses and default routes. Host PTY cases inherit fd 3
from the explicitly requested guest PTY; this is not host POSIX PTY passthrough.

`--suites` partitions whole groups into independent workers. `--reuse` retains
completed results only when executable/rootfs/test hashes and execution settings
match; it copies their original XML/logs and records their provenance. `--resume`
requires an identical plan. Neither option turns a missing result into a pass.
The original 1,800-second allowance for `MmapEternalTest.PageTableLeak` is retained.
`--memory-mib` defaults to 4096 and records the explicit guest budget.
`ReadvTestNoFixture.TruncatedAtMax` allocates over 2 GiB. Windows-specific
allowances of 600 seconds for it and 60 seconds for the 5,000-fork credential
race are recorded in the plan. Original shorter-budget results remain intact.
`--test-on-gvisor` uses the original wrapper's explicit upstream compatibility mode.

Compare complete selections with Runtime's original `tests/gvisor/compare.py`.
Native failures/skips are outside the Linux-passing denominator. A matching ELF
hash does not establish equivalence of missing PTY/network/peer fixtures; review
those separately. The LP64 guest's four no-op 32-bit guards are ABI N/A.

## Vulkan CTS

Build an unchanged pinned VK-GL-CTS checkout for Linux AMD64 using a private GNU
sysroot. `scripts/build-cts-amd64.py` records its commands and output hash. The
Linux headless platform must be enabled (`DEQP_USE_HEADLESS=ON`); a default build
without a display/headless platform has no Vulkan platform implementation.
The supplied build disables video and X11/Wayland/DRM integration.

Prepare a private glibc rootfs with `/opt/cts/deqp-vk`, original CTS Vulkan data
under `/opt/cts/data/vulkan`, and the unmodified Linux Vulkan loader under
`/opt/cts/lib/libvulkan.so.1`. The matching Trames ICD comes from `--assets`.

```powershell
python tests/windows_vulkan_cts.py --exe target/desktop/trames.exe `
  --rootfs C:/fixtures/cts-rootfs.tar.gz --assets target/desktop/guest `
  --caselist C:/fixtures/selected.txt --device NVIDIA --output target/cts-nvidia
```

Repeat with `--device Intel` and a different output directory. Cold device
selection must identify the intended real GPU; no host/native CTS result replaces
the guest-through-Runtime result. `--seed` can clone a stopped prior import only
with a matching rootfs hash. A changed ICD requires `--upgrade-seed-icd`;
the actual guest ICD is then checked against the requested bundle hash.
`--cts-binary` installs or verifies an existing identically hashed CTS ELF
without reimporting the rootfs. Each batch has unique guest input/QPA names.

Original QPA records determine outcomes. `NotSupported`, `ResourceError`, failed
assertions, crashes and watchdog timeouts remain separate. The process timeout is
a diagnostic limit, not a conformance waiver. No case output or CTS assertion is
rewritten. Completion means the selection was executed; inspect counts for test
failures even when the harness itself exits successfully. Selected groups are
not a full Khronos mustpass run or certification.


For native Windows driver attribution, build the same unchanged CTS tag with its
Win32 platform and select the physical device using `--deqp-vk-device-id` (1-based).
This is a different host executable, not a replacement for the original Linux ELF.
`compare_cts_images.py --native native.qpa --guest guest.qpa --output comparison.json`
checks original PNG streams and failure masks without changing test outcomes.
