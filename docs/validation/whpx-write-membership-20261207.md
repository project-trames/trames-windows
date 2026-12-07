# WHPX write publication membership, 2026-12-07

Native Windows 11 amd64, Intel i7-12700K, original Runtime pin
`657d64f6e30752afa4fbbdc11fabf39401bb1169`.

A joined memory publication previously reacquired write tokens for every cached
writable page. Ordinary canonical private RAM immediately discards those tokens,
so growing a normal ELF heap repeatedly walked unrelated pages.

The executor now refreshes retained provider/code/allocator memberships when the
publication epoch changes, plus pages selected by the original mapping journal.
Metadata-only journal changes still refresh a token even when page geometry is
unchanged. Removed or read-only pages withdraw membership. Original Runtime
publication, hardware dirty tracking, host byte leases and W^X remain authoritative.
No guest memory is copied and no additional access policy or service thread is
introduced.

Validation:

- All 18 native WHPX library tests passed, including original full Runtime
  one/four-CPU ELF sessions, fork/COW, permissions, faults, cancellation, root
  cache and host-byte lease wakeups.
- Added private heap regression: 128 joins retain 129 cached pages with no
  publication memberships and at most 256 write-token queries.
- A further native regression passed: an original SharedFile mapping with an
  external revision continues publishing stores through 16 unrelated private
  mapping changes, then stops publishing after becoming read-only. The test
  uses the typed file capability that retains physical geometry.
- Native `cargo clippy -p trames-whpx --all-targets -- -D warnings` passed.
  Existing dependency warnings are unchanged.
- Apple host stub `cargo check --offline -p trames-whpx` passed. All changed
  execution code is gated to Windows amd64; Runtime source is unchanged.
- Actual Alpine `apk info` completed in 14.72 seconds in this debug build;
  earlier attempts exceeded a 20-second probe deadline. Actual `apk update`
  completed and reported 26,337 packages. These are functional workload checks,
  not controlled performance comparisons.
