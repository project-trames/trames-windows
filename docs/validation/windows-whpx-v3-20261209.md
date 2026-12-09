# Windows WHPX v3 — collection and mapping rendezvous (2026-12-09)

Runtime pin: `f1299d7b55e2041af00b658ec00e4bc4db109838`.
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
6.76 s. This verifies the primitive; the subsequent production multiworker protocol
and stress acceptance are recorded below.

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


## Stage 3 first production run

The pure-mm original-worker rendezvous passed the native 20-thread test:
187,111 successful in-place resumptions, 4,000 expected unmap/RO SIGSEGVs,
17 peers with every GPR and all 16 YMM canaries intact, exit 0 in 5.72 s.
Shared full Session conformance passed 578 / 7 ignored on Apple and Linux;
two additional Domain protocol tests also passed on both. Ordinary Session:
26 Apple / 24 Windows. WHPX: 72 passed / 4 ignored plus the explicit stress;
strict Clippy passed. New journal attribution checks passed on all three hosts.

The full 20-core/systemd/auto result is
[1736 / 4442](https://browser.geekbench.com/v6/cpu/19577760), verified through
Firefox accessibility. All 32 workloads completed / exit 0 in 508.710 s;
original config was restored and all guests stopped. Multi PDF is 581 (single
1688), Text 1198 (1649), Object 825 (866). **Stage 3 performance gates failed.**
No broad multicore improvement over Stage 2 has been demonstrated.

The profile recorded 226,764 in-place resumptions; 483,213 XSAVE reads / 9.516 s
(v2: 670,302 / 11.984 s); 2,023,725 get calls / 13.018 s; and 1,246 fallback
scans / 10.225 s. Reset counts: expired history 584, Snapshot replacement 99,
new space 563, COW/oversized change zero. These are counts, not per-reason timing.
Native residency remains within its gate: 18,982 queries / 0.276 s.

Evidence: `target/windows-v3-stage3-20261209`; accepted hashes cover 20 source
files. Installed Dev was the dirty Stage 2 parent with these source changes,
built at 2026-12-09 13:39:14 UTC; Stable hashes remained unchanged. Follow-up
journal retention and capture/scan attribution were not part of this first
measured run; the following run includes them and the cancellation handoff fix.


## Stage 3 final journal/cancellation run

The same Dev with 2,048-entry history and constant-time history range accounting
completed all 32 workloads / exit 0 in 524.000 s, restoring CTS configuration and
stopping all guests. [Official result](https://browser.geekbench.com/v6/cpu/19577873):
**1705 / 4251** (Firefox accessibility); multi PDF 492, Text 1154, Object 572.
Stage 3 performance gates remain **failed**, with no demonstrated broad multicore
improvement. Native residency queries still pass: **17,548 / 0.283 s**.

Successful in-place resumes: 240,287; get 2,205,290 / 13.904 s; XSAVE 510,908 /
9.917 s; full scans 960 / 5.840 s. Of the latter, expired history costs 5.823 s
(272 events); Snapshot replacement 0.015530 s (85), new spaces 0.000690 s (603).
COW/oversized resets are zero. Increasing history further is not an accepted
substitute for diagnosing the remaining cost.

Cold user captures: deadline 294,260, ordinary control 13,508, memory 7,093.
Deadline takes precedence when causes overlap. These counters do not attribute
the other 196,047 XSAVE calls outside user capture. Deadline captures alone
exceed the plan's whole-run 30,000 target; pure-mm resume with the existing
quantum and mandatory monitor fallback cannot by itself meet that target under
these measured conditions. No deadline extension or deferred FP state was added.

Static review also fixed an aborted-view handoff race. Its deterministic test
passed on Apple, Linux and Windows. The final journal/cancellation source passed
WHPX 72 / 4 ignored, strict Clippy and the explicit 20-thread test: 189,329 mm
resumes, 4,000 expected SIGSEGVs, intact GPR/YMM, 3.02 s. Three affected Memory
journal regressions passed on all three hosts; unchanged full-suite results are
reused as recorded in Runtime. An off/on/on/off profiler stress comparison took
2.912 / 2.976 / 2.986 / 2.951 s, all exit 0 (enabled mean +1.69%). This small
fixture does not establish whole-Geekbench observer cost or statistical significance.

Evidence: `target/windows-v3-stage3-journal-20261209`, accepted hashes for 21
source files. Measured Dev: dirty Stage 2 parents, built 14:11:33 UTC. Stable
hashes were unchanged. Core-count/Firefox checks below are diagnosis and
regression verification on the same source; they do not clear the failed gate.


## Core-count diagnosis and Firefox

Same source, systemd and memory=auto:

| Guest vCPUs | Official single / multi | PDF multi | Photo multi | Text multi | Object multi | Run seconds |
|---|---:|---:|---:|---:|---:|---:|
| [20](https://browser.geekbench.com/v6/cpu/19577873) | 1705 / 4251 | 492 | 2243 | 1154 | 572 | 524.000 |
| [12](https://browser.geekbench.com/v6/cpu/19577888) | 1725 / 5399 | 1069 | 4629 | 1452 | 2619 | 426.671 |

Both finished 32 workloads / exit 0. The 12-vCPU result is 27.0% higher in this
pair, evidence that concurrency width matters. No P/E/SMT affinity was fixed;
this does not isolate heterogeneous-core latency from Runtime contention and
scheduling. The default was not reduced to 12 and this is not the required
20-core gate. Exact CTS configuration was restored; all guests stopped.
At 12 vCPUs, XSAVE was 332,343 / 6.066 s, get 1,266,154 / 8.137 s, fallback
scan 755 / 1.770 s and successful mm resumes 167,979. Evidence:
`target/windows-v3-stage4-12-20261209`.

Warm Alpine Firefox with all 20 CPUs and the existing profile passed GPU
rendering and normal close: RTX 4070 SUPER GPU plane; WebGL2 12 frames, expected
pixel [255,127,0,255], glError=0, contextLost=false, exit 0. First window **7.773 s**,
PASS **12.034 s**, versus v2's 6.521 / 10.280 s. Startup has not improved and
remains above the owner's 3 s expectation. The known Zink custom-border-color
warning remains. Exact original Alpine configuration was restored, presenter
task removed and all guests stopped. Evidence:
`target/windows-v3-stage4-firefox-20261209`.

These results retain the failed Stage 1/3 performance conclusions. They do not
justify another local cap increase or an unmeasured claim about E cores. The
remaining issue is whole-scheduler/mm contention and cold-handoff behavior.
