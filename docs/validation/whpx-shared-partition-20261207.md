# One native WHPX partition, independent worker CPUs — 2026-12-07

WHPX now keeps one process-owned partition and up to 64 retained vCPU leases.
Each worker creates/uses its own thread-affine Machine and disjoint control RAM,
GPA range and page tables. Entry, register transfer, and RAM access have no
partition-wide execution lock. Only cold processor-ID membership is shared.

Cancellation retains the exact original processor, control RAM and ID. A CPU ID
cannot be recycled while a cancellation clone or table owner remains. Final CPU
teardown precedes unmapping/freeing its control RAM. Native teardown failure
retains the RAM and ID instead of allowing dangling hardware aliases. Keeping
the single partition for process lifetime also avoids a teardown/create race
against this host's one-partition-per-process restriction.

Physical Windows 11 x64 acceptance:

- Four native host threads created four simultaneous vCPUs, ran CPL3 amd64 stores
  and syscalls, and checked distinct original register tags and RAM: passed.
- Existing complete smoke suite passed: syscall arguments/return/GPRs, baseline
  CPUID, FS/GS/x87/XMM15 task switching, six privilege/page exceptions, native
  write/exit payload, cancellation and incomplete checkpoint rejection.
- Windows-target workspace/all-targets clippy with warnings denied passed.

The complete Runtime Session graph separately builds at Runtime c837bd7b.
The next attachment binds its original HardwareStorage pages and scheduled task
contexts; this control/fixture adapter alone is not a complete Linux Session.
