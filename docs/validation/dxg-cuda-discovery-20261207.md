# Win32 dxg discovery and original CUDA initialization — 2026-12-07

This checkpoint implements native `/dev/dxg` adapter discovery. Guest CUDA is
**not supported yet**. The unmodified NVIDIA loader and driver reach their
first vendor-private adapter query, which is explicitly unsupported by this
checkpoint. No NVIDIA private protocol, CUDA API emulation, or success stub was
implemented.

The Runtime provides EnumAdapters2/3, OpenAdapterFromLuid, CloseAdapter and
pointer-free public QueryAdapterInfo structures. It retains native adapters in
the originating guest TGID's handle table. The original worker calls D3DKMT;
retained ioctl input/output handles real page waits without repeating effects.
Cancelled or faulting output releases unpublished handles. An inherited dxg FD
cannot be used by a different guest process.

Windows enables this experiment only with `TRAMES_DXG_EXPERIMENTAL=1`; normal
sessions keep the previous device view. `TRAMES_DXG_TRACE=1` records ioctl and
query metadata. This is a development gate, not a CUDA feature declaration.

## Real-machine results

Windows 11 Pro 26200.9974, Intel i7-12700K, NVIDIA RTX 4070 SUPER and Intel UHD
770. No WSL guest was started. Tests used the private CTS clone at
`target/dxg-research/guest-baseline/registry`, with Vulkan disabled.

| Independent Win32 SDK probe and actual WHPX Linux probe | Result |
| --- | --- |
| Adapter count | 3, identical |
| Intel LUID / PCI IDs / WDDM / type bits | 102193:0 / 8086:4680 / 3000 / 8995 |
| NVIDIA LUID / PCI IDs / WDDM / type bits | 96816:0 / 10de:2783 / 3200 / 795 |
| Microsoft software LUID / PCI IDs / WDDM / type bits | 102125:0 / 1414:008c / 3200 / 261 |
| Closed handle rejected | Pass |
| Wrong encoded ioctl structure size rejected | Pass |
| Inherited FD rejected after fork | Pass |

The SDK probe also compile-checks structure sizes and relevant offsets, including
EnumAdapters3, AdapterInfo, OpenAdapterFromLuid, QueryAdapterInfo,
QUERYREGISTRY's inline output and physical device IDs.

## Original vendor libraries

Both the original WSL public loader and original DriverStore Linux CUDA driver
now open `/dev/dxg` and report `cuDriverGetVersion=0`, version `13030`. The private
guest contains exact copies of the installed vendor ELF files in the standard
`/usr/lib/wsl/lib` and `/usr/lib/wsl/drivers/<driver-store-name>` discovery paths.
The existing unmodified DXCore library performs its character conversion and
DriverStore path rewriting. Library hashes match the preceding
[research baseline](../research/dxg-cuda-20261207.md).

For both entry points, `cuInit=801`, followed by `cuDeviceGetCount=3`
(NOT_INITIALIZED). The actual trace reaches QueryAdapterInfo type 0 with a
50,600-byte vendor-private buffer. We currently return EPERM, matching the dxg
mapping of STATUS_NOT_SUPPORTED, rather than sending an unexamined private
payload to the host driver. Probe process exit zero is not CUDA acceptance.

This is an implementation gap in our compatibility layer, not evidence of a
GPU or NVIDIA driver failure. The next step is to establish this request's
buffer contract and retain the original vendor processing. It does not require
reimplementing the vendor algorithm. Microsoft's public
[query contract](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmddi/ns-d3dkmddi-_dxgkarg_queryadapterinfo)
explicitly permits proprietary input on UMDRIVERPRIVATE, so arbitrary private
queries cannot be assumed to be output-only or pointer-free.

CreateDevice, context/allocation/submission, mapped CPU/GPU fences, private
Escape and CUDA memory transfer/kernel execution remain unimplemented. No
vector-add result is claimed for this guest checkpoint. The preceding native
nvcuda.dll vector-add result remains a separate host baseline.

## Validation and scope

- Windows and Apple: two device lifetime/cancellation tests and one original
  ioctl copyout/FD-reuse test pass on each platform.
- Windows and Apple: affected package Clippy checks pass; the final Windows
  native backend check passes. Existing dependency warnings are retained.
- Linux amd64: shared host cross-check passes with the pinned native C sysroot.
- Execution-boundary guard and diff whitespace checks pass.
- Existing io_uring fixtures using `std::os::unix` are now Unix-gated so they do
  not prevent the independent Windows ioctl regression from compiling.
- The first device-view attempt exposed a missing capability in the private VFS
  query projection; that was fixed and covered before final device acceptance.
- CUDA version and registry queries and the DriverStore fixture were added from
  actual call traces, followed by native/guest device-ID comparison.

Installed CLI, GPU DLL and WinUI DLL hashes match the prior checkpoint. Ordinary
`alpine-native` configuration revision remains
`74422caeceba1928071e46454760e2b94f1c8e30843684dadcb7893258f64f1c`.
Only the source candidate and private CTS test environment were changed; no
CUDA product deployment or full unrelated gVisor/Vulkan CTS rerun was made.

Candidate executable SHA-256:
`8a5818d30ea764f1c44a153662f87d3aa5854f13bbcb05c56d2a65950d118e7a`.

[Evidence archive](dxg-cuda-discovery-20261207/evidence.tgz) contains 53 text/source
records, native and guest results, call traces, build/check logs, the fixture
hashes and a per-file SHA-256 manifest. No vendor ELF, DLL or executable is
published. Archive SHA-256:
`090fc1300218aed981e3ed2d80193ea1310ffc4b0fa1891c2cbf247a580b1ed1`.
