# Windows WHPX v3 — Stage 1/2 and native shootdown probe (2026-12-09)

Runtime pin: `3d3e8019d38ddda6305496d92cac86d5c2543078`.
The shared implementation and complete gate history are documented in
[runtime/docs/validation/whpx-v3-20261209.md](../../runtime/docs/validation/whpx-v3-20261209.md).

This checkpoint includes uncontended sched_yield reuse, amortized historical
native RSS sampling and a fixed 512-entry Windows residency buffer. The owner's
explicit acceptance of approximate historical RSS permits a sampling cadence
scaled by live native capacity; current RSS and memory-limit semantics remain
unchanged. Tests cover individual and bulk sparse unmaps, last-extent accounting
and avoiding an extra peak scan on unobserved store destruction.

| Full 20-core/systemd/memory-auto run | Single | Multi | Native residency queries | Query time |
|---|---:|---:|---:|---:|
| [v2](https://browser.geekbench.com/v6/cpu/19577191) | 1708 | 4216 | 499,839 | 9.295 s |
| [Stage 1](https://browser.geekbench.com/v6/cpu/19577363) | 1711 | 4242 | 500,164 | 9.407 s |
| [First sampling iteration](https://browser.geekbench.com/v6/cpu/19577454) | 1734 | 4500 | 194,600 | 3.211 s |
| [Corrected Stage 2](https://browser.geekbench.com/v6/cpu/19577537) | **1768** | **4506** | **17,551** | **0.254 s** |

Official scores were verified through Firefox accessibility. The corrected run
completed all 32 workloads / exit 0 in 505.740 s. It restored the exact original
CTS configuration and stopped all guests. Stage 2 passes both collection gates.
Stage 1 remains below its score targets: latest multi Text 1188 (single 1712),
Object 614 (single 878); PDF multi 562 (single 1338). No broad multicore-parity
claim is made. The owner explicitly authorized fixing collection first and then
continuing whole-mm optimization while retaining this unmet Stage 1 conclusion.

The native probe ran before production shootdown work. It passed 10,000 direct
Ring 3 cancellation/resume iterations with all GPR/XMM/YMM/FS/GS canaries intact
and no get/set/get_xsave/set_xsave within the loop. Same-value CR3 writes revoked
hot translations in 256/256 unmap and 256/256 RW-to-RO trials. Total test time was
6.76 s. This verifies the primitive; the multiworker shootdown protocol and its
full stress acceptance remain outstanding.

Validation: Windows memory 327 passed / 3 ignored, WHPX 72 passed / 3 ignored,
strict Clippy passed; native probe separately passed. Shared Apple memory 375
passed / 3 ignored plus 8 integration and 1 doc check; Linux memory 362 passed /
3 ignored plus 8 integration checks. Stage 1 shared Session conformance passed
575 / 7 ignored on both Apple and Linux; ordinary Session 23 Apple / 22 Windows.
Known unrelated repository-wide formatting and execution-boundary-script issues
are not relabeled as passing checks.

Evidence on the Windows machine: `target/windows-v3-stage1-20261209`,
`target/windows-v3-stage2-20261209`, `target/windows-v3-stage2-batched-20261209`,
and `target/windows-v3-mm-probe.log`. Source hashes were checked before the full
run. Existing Dev was installed with the official script; Stable hashes were
unchanged. The measured build was marked dirty with the v2 parent revisions;
accepted hashes identify its actual tested source. No third installation,
registry, TRAMES_HOME or guest clone was used.
