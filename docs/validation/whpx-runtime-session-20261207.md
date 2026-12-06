# Native WHPX Runtime CPU and ELF Session — 2026-12-07

The Windows transport now implements the original `trames_engine::Cpu<X86_64Abi>`.
Runtime retains ELF loading, Linux syscalls, task scheduling, fork/COW, signals,
VFS, waits and device policy. The CLI still exposes doctor/smoke; distro and
interactive-console management and the WinUI frontend remain in development.

## Ownership and execution

- Canonical Runtime pages use retained native VirtualAlloc/file mappings with
  independently allocated GPAs. Guest RAM has no bring-up arena size ceiling.
  Private monitor/page-table pages use a separate per-vCPU recycling pool.
- Original host byte guards synchronously revoke the physical WHPX alias before
  host access and restore it afterward. Only that physical page's waiters wake.
  Independently mapped aliases of one native file offset share this same gate
  while retaining their supplied original host pointers.
- Shadow translations use original Runtime admission, permissions, COW and write
  publication. Inactive roots revalidate original journals; the root cache is
  bounded to 32 and retired control pages wait for an observed CR3 flush.
- Cpu owns movable Linux user state. Native vCPUs stay on their original worker;
  checkpoint convergence rejects unsupported events and completes partial saves.
  Native threadpool timers cancel the retained CPU at its original assignment
  deadline. Callback rundown precedes reuse, and stale native cancellation does
  not renew a fresh assignment's time credit. No Rust timer/service thread exists.
- Native unmap/delete failure retains backing storage and CPU/GPA ownership,
  preventing hardware access to freed host memory.

## Physical Windows acceptance

Windows 11 x64 (10.0.26200), Intel Core i7-12700K, WHPX enabled, Rust
nightly-2026-10-16. Native SDK/MSVC and Clang intrinsic headers must not be mixed:
`scripts/native-build-env.ps1` places SDK headers after Clang's own headers.
Native Python and Perl are required by Runtime's original C providers.

`cargo test --locked -p trames-whpx --lib`: **16 passed**, including:

- Actual static Linux amd64 ELF through `Runtime<Cpu>::load/run`, separately with
  1 and 4 CPU slots: argv, SIGUSR1 action/return, mmap, fork/wait and child exit 7,
  private COW, read-only SIGSEGV with original siginfo/ucontext, pipe read/write,
  openat/write/seek/read/close, getrandom, clock_gettime, nanosleep and munmap.
  Exit 0, stdout `child\nparent ok\n`, empty stderr, VFS file `/native.txt` = `disk`.
- Concurrent native loop writes an original Runtime page. Another host thread
  revokes that GPA, immediately changes the canonical bytes and observes the
  native worker parked on its exact page lease; resume reads those host bytes.
- Separate page borrows complete their own waiters independently; independent
  native file mappings coalesce physical identity without replacing pointers.
- Original CPU trait COW/permissions, same-address cached-root isolation,
  inactive replacement/protection, bounded retirement and no retained dead RAM.
- Native FS/GS and faults, media calls opt-in/task-local/marker validation,
  public interruption, stale handles, retained short-syscall budgets, four native
  workers and cancellation before a native Run call.

Native Windows all-targets `cargo clippy -p trames-whpx -- -D warnings` also
passed. Runtime is pinned to `8a566775`, whose native-image fix passed 43 Windows
and 45 Apple accelerator library tests.

The first ELF test completed all guest assertions but its post-run test used
`Vfs::executable` on a mode-0644 data file and correctly received EACCES. The
final fixture reads that file through ordinary open/read and passes both counts.
The linked OpenSSL archive emits existing missing-debug-PDB linker warnings;
these do not indicate unresolved symbols or a failed native link.

## Remaining product acceptance

This proves a full original Runtime ELF Session over WHPX, not distro/GUI
completion. Alpine/Debian lifecycle, interactive console cancellation/readiness,
WinUI create/start/stop, real Wayland presentation/input, and exact native window
title/icon propagation still need end-to-end application acceptance. AVX/XSAVE,
AMX and CET are not advertised. Existing Win32 provider limits in Runtime's
network/VFS validation records remain explicit.
