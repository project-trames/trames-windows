# Windows file workload baseline • 2027-01-02

A 4 KiB cyclic read in the private WHPX Guest went from **1,188 to 29 MiB/s** when its working set grew from 256 to 257 pages. Three runs at 257 pages ranged from 28.86 to 30.01 MiB/s. A second experiment held the working set at 2 MiB. Splitting it between two files brought throughput from 28.69 to 1,188 MiB/s. This is the first issue to investigate for page-oriented databases.

[All 72 medians](summary.csv) · [1,332 measurements from 51 invocations](runs.csv) · [Test program](vfs.c) · [Read-ahead experiment and VFS plan](study/README.md)

## Environment and limits

- Windows x64, Core i7-12700K, 20 logical processors. Windows used a user directory on NTFS C:. Trames Dev used the existing alpine-native store on the same volume. Production services remained running. No operating system cache flush, direct IO, sustained saturation, power-loss testing or physical drive measurement.
- Installed Windows Dev 0.2.0 product 74f255269690a8ea286161107e51e0c477c45660, Runtime a47287d6a961cb815b7838c9a00732f633069d61. This records the installed build. The repository pin is newer. No Runtime changes were installed.
- Hosted exposed 20 CPUs. Guest used 8 vCPUs, 4096 MiB, offline. Per-test worker counts are identical. Different schedulers, available CPUs, OS APIs and libc implementations affect comparisons. Tests ran serially in groups. A median describes these runs, not a confidence interval.
- Overlay used a fresh overlay mounted inside Guest with private upper, work and empty lower directories. It isolates the upper path. It does not measure lower-layer copy-up or Docker daemon costs. Guest tmpfs used a 512 MiB mount. Its sync timings carry no persistence guarantee.
- Five base runs each on Windows, Hosted and Guest private storage. Three for Overlay and tmpfs. Three runs per path for each of sweep and edge. Basic Windows round 1 and Guest private rounds 1–5 preceded addition of the optional command modes. Each mode used the same workload on both targets. All runs returned verified, including bulk byte comparison, concurrent file checks, database reopen, blob comparison and SQLite quick_check in base mode.
- Rates include in-process timing overhead. Per-run p50 and p95 in runs.csv are sampled operation microseconds, zero for uninstrumented parallel runs. A single observation is a duration, not a tail estimate. Summary reports median rates or median elapsed milliseconds per operation. The last column divides Guest median elapsed by Windows median elapsed. Values above one mean Guest took longer.

## Read path

| Workload, MiB/s | Windows | Hosted | Guest | Overlay | tmpfs |
|---|---:|---:|---:|---:|---:|
| 256 pages, cyclic | 2930 | 367 | 1188 | 1106 | 1009 |
| 257 pages, cyclic | 2954 | 250 | 29 | 29 | 845 |
| 2 MiB across one file | 2857 | 260 | 29 | 30 | 880 |
| 2 MiB across two files | 2893 | 337 | 1188 | 973 | 1148 |
| 16 MiB sequential, 4 KiB reads | 1862 | 237 | 19 | 18 | 943 |
| 128 MiB first scan, 1 MiB reads | 6736 | 1234 | 160 | 150 | 4739 |
| 128 MiB repeat scan | 7189 | 1667 | 283 | 289 | 4336 |

The [private cache](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/crates/trames-vfs/src/file_cache.rs#L426-L453) looks for a recyclable page once the file reaches 256 entries. Pinned or mapped pages can exceed that target. Cyclic access just beyond the target is consistent with repeated evictions. Hosted shows a smaller transition. The difference implicates the cost of refilling a Guest page as well as cache policy. No eviction or VM-exit counters were sampled.

[Guest read submission](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/crates/trames-vfs/src/file_cache.rs#L489-L546) recognizes sequential mapping faults with end equal to offset. Explicit one-page reads request only one page. In the 4 MiB block sweep, Guest read 28.8 MiB/s at 4 KiB and 254.3 MiB/s at 64 KiB. This suggests a separate experiment with bounded read-ahead. Track useful pages, amplification, random-read regressions, memory pressure and reclaim before choosing a policy.

## Transactions and writes

| SQLite operation, ms | Windows | Hosted | Guest | Overlay | tmpfs |
|---|---:|---:|---:|---:|---:|
| 512-byte insert transaction | 0.312 | 0.746 | 1.020 | 0.950 | 0.021 |
| 6,074,541-byte insert | 22.56 | 79.36 | 186.43 | 196.15 | 13.35 |
| TRUNCATE checkpoint after insert | 15.67 | 107.21 | 472.88 | 476.28 | 12.94 |
| Update integer beside blob | 11.08 | 76.81 | 611.86 | 620.97 | 22.27 |
| Update separate small row | 0.343 | 0.705 | 0.891 | 0.945 | 0.028 |
| Read blob after reopen | 4.04 | 39.99 | 362.76 | 355.35 | 7.89 |

SQLite 3.55.0 used WAL, FULL synchronous, 4096-byte pages and explicit checkpoints. The single large-row update changed 0 to 1. The separate table increments an integer in 16 transactions. These are application patterns with different cache states. The timing difference alone cannot establish how many pages SQLite rewrote. The synthetic test uses the observed request size without private chat data or the live service schema.

A Guest 4 KiB write plus sync took 0.678 ms versus 0.211 ms on Windows. Flushing after the 128 MiB append took 45.8 versus 38.1 ms. A SQLite checkpoint includes reads and writes in addition to flushes. Isolate those operations before attributing the gap to fsync.

Eight Guest workers writing separate files reached 165 MiB/s. Eight workers writing disjoint regions of a shared file reached 48 MiB/s, down from 78 at two workers. The comparison includes file growth, shared handle and thread creation. Profile inode transactions, extension and completion ordering separately. Overlay metadata is also distinct. Rename fell from 30,866 to 2,122 ops/s and unlink from 40,517 to 2,331 ops/s compared with Guest private files. Investigate overlay path handling separately from large reads.

## Reproduction

Build on the development machine with Zig 0.14.1 and a SQLite amalgamation directory in SQL. The measured sqlite3.c came from libsqlite3-sys 0.41.0 with SHA-256 d16663a4682aed21b2e595c68d94758b94c1efba655636093cf18f12b4c1df5a.

```sh
for t in x86_64-linux-musl x86_64-windows-gnu; do
    zig cc -target "$t" -O2 -DSQLITE_OMIT_LOAD_EXTENSION -c "$SQL/sqlite3.c" -o "$t.o"
done
zig cc -target x86_64-linux-musl -static -O2 -s -I"$SQL" vfs.c x86_64-linux-musl.o -o bench
zig cc -target x86_64-windows-gnu -O2 -s -I"$SQL" vfs.c x86_64-windows-gnu.o -o bench.exe
```

Use the installed Dev environment. Place bench in /root and mark executable. Run each command separately, in a writable directory with at least 200 MiB free. Supply a new simple directory name, relative to the working directory. The program refuses existing directories, removes its own files on success, emits CSV on stdout and reports verification on stderr. Use cmd.exe for binary redirection on Windows.

```bat
bench.exe base-win
bench.exe sweep-win sweep
bench.exe edge-win edge
trames-dev env exec alpine-native -T -- /root/bench base-linux
trames-dev env exec alpine-native -T -- /root/bench sweep-linux sweep
trames-dev env exec alpine-native -T -- /root/bench edge-linux edge
```

Use the same Linux commands after starting the stopped environment with either `trames-dev env start alpine-native --kernel hosted` or `trames-dev env start alpine-native --kernel guest --offline --cpus 8 --memory-mib 4096`. For additional mounts use the exec option `--cwd /path/to/mount`.

The base file grows on the 4 KiB write pass. The 64 KiB and 1 MiB passes overwrite it. Each read pass follows a flush without cache eviction. Random offsets use a fixed coprime stride. mmap touches one byte per page. Parallel writes use 1 MiB per worker in 4 KiB units without a timed flush. The sweep uses 4096 timed reads after warming each working set, a 4 MiB sequential pass per block size, split and combined WAL-like frames and a 128 MiB extension. Edge warms each set and cycles eight times. The two-file control alternates files and keeps total reads fixed.
