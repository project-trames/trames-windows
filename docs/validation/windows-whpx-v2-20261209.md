# WHPX v2: shared memory, complete monitor context and vDSO (2026-12-09)

Scope follows `whpx-performance-plan-v2.md`, with the owner's subsequent instruction to stop polishing Stage 1 and complete the other stages. This is a dev update, not a stable promotion. Shared Runtime: `cd59c172` (paired by the product gitlink). The performance targets are acceptance references, not claimed achievements.

## Implementation

- Unlimited systemd cgroups retain native memory ranges; finite `memory.max` / `memory.high` on any ancestor use the existing limit path. Original allocation charges supply `memory.current`, `memory.stat`, COW and migration accounting. There is no new residency provider or batching service.
- The shared mapping journal retains 512 generations / 4096 intervals. WHPX consumes the journal once, examines affected cached pages, and retires changed leaves. The original 2 MiB range interface and allocator remain; unchanged leaves keep their original owner.
- The opt-in amd64 monitor saves complete XSAVE/FXSAVE and TLS into its private mailbox at syscall / non-page-fault exits. Internal shadow page faults skip this work. The original worker receives a complete movable CPU state; the deferred-syscall whitelist and `DeferredContext` are removed. Native XSAVE reads remain only for genuine cold live-state capture; native XSAVE writes are removed. KVM retains its existing opt-out path.
- A real-app regression exposed overly broad mailbox invalidation: writing CR3 after preparing a restore, then canceling before guest entry, recaptured the previous task's hardware TLS/FP. The new deterministic test failed on the original implementation (FS base `0x100000000` instead of `0x100001000`). Only captured-register writes now invalidate that snapshot. Page-table, RIP, topology and event writes preserve pending restore commands. No additional per-entry register checks were added.
- Standard amd64 vDSO exports already existed. WHPX previously disabled wall/boot fast paths because its counter alone could not detect suspend. One process-lifetime `PowerRegisterSuspendResumeNotification` registration now invalidates the original read-only clock page before suspend and refreshes its original host sample on resume. It reuses `ClockObserver`; no polling, message loop or Runtime worker was added. Dead weak observers are pruned on registration. The counter still truthfully reports `includes_suspend=false`.

See Runtime [monitor protocol](../../runtime/docs/architecture/x86-monitor.md), [memory ownership](../../runtime/docs/architecture/region-memory.md) and [vDSO](../../runtime/docs/architecture/vdso.md).

## Doorbell decision

Native Windows, same vCPU for 100,000 verified round trips per candidate, three trials. Values are ns/round trip including exit/resume and required register writes.

| Candidate | Trial 1 | Trial 2 | Trial 3 | Resume |
|---|---:|---:|---:|---|
| OUT + RIP | 3659 | 3716 | 3719 | Explicit RIP |
| HLT | 3458 | 3506 | 3515 | RIP advances; direct resume |
| HLT + RIP | 3668 | 3706 | 3672 | Explicit RIP |
| Unmapped GPA write + RIP | 3979 | 4008 | 4128 | Explicit RIP |
| CPUID + RIP | 3676 | 3670 | 3702 | Explicit RIP |

HLT is usable and about 5.6% / 0.21 microseconds faster here. Following the owner's maintenance-priority instruction, production retains OUT rather than introducing another monitor/transport protocol for this measured difference. This does not mean HLT was slower. An unconditional InternalActivityState write was rejected by WHP (`0xc0350006`); the corrected probe only attempts that optional strategy when direct resume needs it. None of this diagnostic code executes in production.

## Native state and clock verification

- Ring-0 probe passed XSAVE/FXSAVE × FSGSBASE/MSR, all four combinations: x87, MXCSR, XMM0–15 and FS/GS restore correctly (YMM0–15 with XSAVE enabled) with only the final OUT exit. Test input/output lives on the second mailbox page, outside production control fields.
- WHPX ordinary and profiler-enabled suites each passed 71 tests (2 ignored diagnostics), and strict Clippy passed. Tests cover complete syscall handoffs, 20 real vCPU YMM migration, signals/rt_sigreturn, fork/COW, invalid MXCSR, explicit host edits and canceled pending restores. The syscall hot-path test performs 1,000 syscalls with zero native register/XSAVE reads and only the existing RIP write.
- Native vDSO seccomp proof denies the corresponding syscalls, then completes 50,000 realtime/coarse/gettimeofday/time calls. A 40,000-call wall-time loop takes about 0.83 ms; 1,000 raw clock syscalls take 24–28 ms. These are correctness/fast-path probes, not substitutes for application benchmarks.
- The registered power callback was exercised with suspend/resume event values and verified frequency=0, fresh sample, sequence advance and guest read-only protection. Physical S3/S4 sleep was not tested; the user's PC was not put to sleep.

## Cross-platform validation

Unchanged passing tests were reused; failed or affected tests were rerun.

| Area | Apple arm64 | Linux amd64 | Windows amd64 |
|---|---|---|---|
| Memory | 372 passed, 3 ignored | 359 passed, 3 ignored | 324 passed, 3 ignored |
| VFS | 1352 passed, 2 ignored | 1361 passed, 2 ignored | 1283 passed, 3 ignored |
| Session workers / memory policy | 79 + 3 passed, 2 ignored | 79 + 3 passed, 2 ignored | Standard session tests below |
| Session standard | 23 passed | 24 passed | 22 passed |
| Shared x86 monitor/paging | 12 passed | 12 passed | Covered by native WHPX |
| vDSO shared | 10 passed | 10 passed | Covered by real guest ABI |

Apple full product workspace check passed after refreshing the source-checked guest CLI manifest for the lockfile dependency edge. Native Windows guest CLI, release backend and WinUI build/install passed. Apple VFS initially had 14 sandbox-blocked socket/clock-event tests and one fixture with the old unlimited-membership assumption. The fixture now exercises a finite high limit; all 15 failed cases passed on rerun. Unix-only terminal test fixtures and the AArch64-native test dependency are now correctly target-gated.

## Comparable full benchmarks

Windows i7-12700K, 20 logical CPUs, 64 GB, RTX 4070 SUPER; Geekbench 6.7.1 amd64 AVX2. Every Runtime run uses the existing CTS Debian guest with **systemd retained, all 20 cores, memory=auto**. Each run normally stops the guest and restores its exact prior config. Results are uploaded as authorized. Profiling durations overlap across calls/threads and must not be added into wall time.

| Run | Single | Multi | Elapsed seconds |
|---|---:|---:|---:|
| [Windows host](https://browser.geekbench.com/v6/cpu/19572622) | 1907 | 11883 | 305.456 |
| [Before v2](https://browser.geekbench.com/v6/cpu/19575759) | 1291 | 2978 | 687.027 |
| [Earlier Stage 1 trial](https://browser.geekbench.com/v6/cpu/19576834) | 1714 | 3642 | 574.048 |
| [Stage 2](https://browser.geekbench.com/v6/cpu/19576999) | 1687 | 3772 | 554.693 |
| [Final simplified implementation](https://browser.geekbench.com/v6/cpu/19577191) | **1708** | **4216** | **512.673** |

The earlier Stage 1 trial reduced missing-page exits from 14,994,669 to 2,098,700, page scanning from 252.547 s to 16.324 s, and enabled 168,506 2 MiB mappings. Stage 2 recorded 646,088 / 11.804 s XSAVE reads, **zero XSAVE writes**, 2,415,913 / 15.978 s register reads and 4,847,152 / 17.198 s register writes. These improve the baseline but do **not** satisfy the plan's cold-capture or application targets. Stage 2 multi PDF/Photo/Text/Object scores were 400/1121/962/434. No claim that the multi-core bottleneck is solved.

Stage 1 diagnostic attribution identified expensive peak-RSS native residency queries during PDF. A new batched residency-provider experiment was withdrawn when the owner asked to stop accumulating local optimizations. Its passing microbenchmarks are not part of the delivered implementation or claimed gains.

## Withdrawal of the additional subextent implementation

Real Firefox acceptance caught guest stack/TLS corruption from the overly broad register invalidation described above, then allocator / unmapped-address failures with the additional 64 KiB–1 MiB range path. A controlled build retaining Stage 2/4 and 2 MiB admissions but omitting subextent admissions passed both profile and trace Firefox runs (7.523 / 6.772 s first window, 11.285 / 10.533 s WebGL PASS, normal exit 0). These observations identify the subextent path as an implicated change, not a fully isolated instruction-level root cause.

The owner explicitly prioritized finishing the other stages and avoiding accumulated local optimization complexity. The subextent API, size-class GPA allocator, variable-length backend ranges and tests specific to that withdrawn feature were therefore removed completely. Existing 2 MiB page borrowing, partial withdrawal, COW, accounting and cancellation coverage remains. There is no permanent diagnostic switch or new slow-path whitelist. The earlier Stage 1/2 benchmark rows above describe historical trials that included the now-withdrawn extension; the final row in the benchmark table is the delivered implementation.



## Final benchmark outcome

Final scores are 89.6% / 35.5% of the Windows host, up 32.3% / 41.6% from
1291 / 2978. All 32 workloads completed with exit 0; elapsed time fell 25.4%.
The single-core reference target is met; the 7500 multi-core target is not.
Multi PDF / Photo / Text / Object scores are 567 / 2511 / 1203 / 631.
Photo now exceeds its single-core score; PDF, Text and Object still do not.

| Full-run counter | Before v2 | Final | Reference target |
|---|---:|---:|---|
| 2 MiB admissions | 0 | 170,595 | Enabled: met |
| Missing-page exits | 14,994,669 | 4,075,025 | < 3,000,000: unmet |
| Page-scan time | 252.547 s | 30.647 s | < 30 s: unmet |
| Journal fallback/overflow | Not instrumented | 661 | Near zero: unmet |
| Native register reads | 4,460,692 / 30.267 s | 2,488,635 / 16.034 s | < 100,000 / < 1 s: unmet |
| Native register writes | 18,034,412 / 70.402 s | 6,766,126 / 27.149 s | Reduced, original OUT retained |
| Native XSAVE reads | 2,708,754 / 36.172 s | 670,302 / 11.984 s | < 50,000 / < 1 s: unmet |
| Native XSAVE writes | 1,337,116 / 18.809 s | **0** | Met |
| Native residency queries | Not instrumented | 499,839 / 9.295 s | Diagnostic only |

The ordinary syscall fast path eliminates native FP/TLS reads as tested, but
cold live-state captures remain frequent in real workloads. This delivery does
not claim that cold interruptions, multi-core scaling or all Stage 1 gates are
solved. The owner explicitly chose completion of the remaining stages over
another round of local optimizations. No new optimization was added after final
application acceptance; only rustfmt and documentation followed.

## Final Firefox and startup timeline

Final simplified source, the existing warm Firefox profile and live D-Bus,
20 cores / memory=auto. No third installation or cloned registry was created.

| Run | First visible window | WebGL PASS | Normal close |
|---|---:|---:|---|
| WHPX profiler | 6.521 s | 10.280 s | exit 0 |
| Runtime / Wayland trace | 6.769 s | 10.780 s | exit 0 |

Both runs drew 12 WebGL 2 frames, returned RGBA `[255,127,0,255]`, and reported
no lost context. Host capture identifies NVIDIA RTX 4070 SUPER and one GPU
plane; Firefox's masked WebGL renderer string alone is not used as GPU proof.
All guests stopped normally and both configurations were restored exactly.

Trace milestones relative to Firefox launch: Wayland registry 1.069 s, renderer
surface 2.789 s, window surface 5.445 s, xdg toplevel/title 6.403 s, first window
buffer attachment 6.457 s, native WSI authentication 6.920 s, WebGL PASS title
10.439 s. The native-window poll has 250 ms resolution.

Before the first window, the main thread's 172 suspended futex pairs total
about 1.659 s; the longest is 0.939 s from 2.937 to 3.875 s. Its matching wake
comes from thread 24, identified through `/proc/10/task/24/comm` as
`IPC I/O Parent`. Main-thread mmap/mprotect/munmap suspended intervals total
approximately 0.489/0.127/0.106 s. The log reader samples every 20 ms and logging
can buffer: these are suspended-to-return observations, including scheduling,
not exact syscall CPU costs. Parallel-thread waits are not added to wall time.

The previous two 2.5 s hostname/DNS waits did not recur. Remaining startup is
spread across loading/mapping and browser initialization, including that IPC
wait; a single residual root cause is not established. **Sub-3 s startup is
not achieved.** This phase diagnoses the timeline without adding another
application-specific scheduling or memory workaround.

## Delivery and evidence

The final benchmark source is frozen for its complete run. Subsequent changes
are rustfmt-only in four files and documentation; both source manifests are
retained. Changed Rust files pass rustfmt. The whole Runtime formatting check
still reports pre-existing differences in unrelated distro/imported-memory,
network, VFS and Vulkan files; those subsystems were not reformatted. The execution-boundary script also fails
its pre-existing worker-name assertion (`execute` versus the already published
`execute_deferred` call); both files match the parent commit byte-for-byte.
Repository-wide gates are not claimed green.

[Source hashes, sanitized timeline, full benchmark/profile summaries, test and
build logs](windows-whpx-v2-20261209/evidence.zip). Raw process traces, pixels,
proprietary benchmark files and Geekbench claim keys are excluded. Profiler
counters are measurements with overlapping scopes, not additive wall time.
The clean installed Dev receipt follows. Stable remains
unchanged.


## Clean Dev installation receipt

Installed product `fc5c9ac4c8538188ef0e940055463115df502eeb`, Runtime
`cd59c1721de2ccb0ce63bf8ed495e81ccef46cb6`, built
`2026-12-09T10:59:06.1273173Z`, channel `dev`, `dirty=false`.
All 46 final source hashes match. Guest Mesa files and recipe match their
existing build manifest. Only the existing Dev installation and data were used.

Installed hostname initialization/lookup passed. EGL selected zink on NVIDIA
RTX 4070 SUPER (0.515 s), and 60 Vulkan frames completed with exit 0 (0.907 s).
Six guest 2 ms timer/wait APIs each completed 30 samples with expected return
values. Their medians range from 2.626 to 2.994 ms and maxima remain below 4.33 ms;
this smoke run did not reproduce 15.6 ms quantization. This is a short idle
acceptance sample, not a loaded scheduling latency guarantee.

The original Alpine config is unchanged, every guest is stopped, and Stable
component SHA-256 values match the pre-task baseline. The installed binary is
from the production commit above; the following receipt commit changes only
validation documentation, so it does not trigger another build or benchmark.

[Installed metadata and smoke](windows-whpx-v2-20261209/installed-smoke.json),
[component hashes](windows-whpx-v2-20261209/installed-components.json),
[timer samples](windows-whpx-v2-20261209/installed-guest-timers.csv),
[timer summary](windows-whpx-v2-20261209/installed-timer-summary.json),
[clean build log](windows-whpx-v2-20261209/installed-build.log).
