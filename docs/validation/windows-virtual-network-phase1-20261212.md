# Windows virtual network Phase 1 / creation wizard (2026-12-12)

Final paired Runtime `d67ea637`. Initial guest acceptance used production
`5b9b199d`; later pins add the executed fixtures, golden baselines, and test-only
WAN controls. Default production network behavior is unchanged by those controls. Existing installed Dev and its
Alpine/CTS images were used; no extra deployment or registry.

## Product behavior

CLI delegates named network management to the shared `Networks` implementation.
Bridge sessions retain the Fabric through Runtime teardown, share existing member
identity/DNS, and enforce both the environment's ports request and its host grant.
Cold edits, CLI multi-field edits, UI preview/save, and publication edits use one
manifest codec/validator and atomic registry save. Grant revisions cover the same
configuration plus `grants.toml`. Internal bridges retain peer traffic while their
shared NAT gate refuses external TCP/UDP/DNS forwarding.

WinUI exposes host/bridge/none, named NAT/internal networks, publication rules,
and independent ports grants. The creation wizard no longer imposes a 520-DIP
minimum on content narrower than that after dialog padding; cards now wrap inside
the available content width. Maximum dialog/content widths remain bounded.

## Evidence

- Strict backend Clippy passed. Native CLI: 10 passed, one existing console helper
  intentionally ignored; the parent native-console test passed. WinUI Release:
  zero warnings, zero errors. OpenSSL's existing missing-PDB linker warnings are
  retained in native CLI test logs; they are not new WinUI warnings.
- Installed Dev `validate-cli.ps1`: full Linux ELF stdio, binary stdin/EAGAIN/
  epoll/EOF, 1 MiB backpressure/final drain, and guest exit cancellation all pass.
- Eight cold configuration/network cases pass: listing/create/remove, atomic
  preview/save, TCP/UDP publication edits, independent grants, stale revisions,
  zero/duplicate host endpoint rejection, offline help and doctor.
- Real Bridge NAT: exact IPv4/IPv6/default route; DNS, ICMP 3/3; pinned HTTPS
  artifact 29,842,182 bytes, SHA-256
  `40748add9f4f6f944f334cbfc286590d6e93f60fb06f6ee7ffa1b894080ad861`.
- NAT and internal: independent backends, DNS short/qualified A+AAAA both ways,
  full-byte 8 MiB TCP and 64 x 60,000-byte UDP pass. Internal host/public TCP and
  external DNS are refused. TCP round-trip fixture: 0.156519 / 0.152173 s,
  respectively; these are acceptance measurements, not steady-state baselines.
- All 256 NAT TCP connections live simultaneously; host independently observes
  peak 256; 65,536 bytes/flow checked end to end. No failed connections.
- Unauthorized publication refuses startup without opening listeners. Authorized
  actual host HTTP (65,536 bytes) and UDP (60,000 bytes) match completely; stopping
  the guest releases both host ports immediately.
- Deliberately terminate only the owned Dev backend, retaining a native handle
  after verifying executable + creation time. Genuine NTFS `p2` AF_UNIX reparse
  remains; restart cleans it and full TCP/UDP to its still-running peer recovers.
- Host direct DNS/HTTPS and none-mode denial pass.
- Actual WinUI accessible controls create an internal network, select bridge,
  edit a port rule, preview TOML, validate/save, and delete the network. The saved
  manifest is independently checked through the installed CLI. Original bytes
  are restored after UI acceptance. No new environment is created.
- Creation wizard source/configuration/review navigation, wide/narrow windows,
  and long rootfs-path review all pass. Screenshots show complete card borders,
  selection glyphs and wrapped text. Long save-confirmation values now occupy a
  wrapping row beneath the field name, avoiding squeezed/invisible field labels.
  Both the network-save and wizard workflows were rerun after this final fix.

Original TOML bytes restored; task networks removed; all Dev guests stopped.
Stable **configuration text** also matches the initial snapshot. Stable program
hashes differ because a separate installation from `trames-win-stable-stage`
occurred at 2026-12-11 15:29:12 UTC, retaining Runtime `aa993e62`. The seven changed
file hashes and observed installation metadata are explicitly archived; whole-run
Stable program hash invariance is **not** claimed or retroactively fabricated.
This task installed Dev only and preserved that independent Stable installation.

The evidence archive is a whitelist of result JSON, build/test logs and app-only
screenshots; it excludes original TOML backups, registry/private state and browser
content. `evidence.sha256` authenticates it. Shared fixture:
`runtime/tests/fixtures/network-phase1.rs`.

Three-platform golden baselines are complete in the shared report
`runtime/docs/validation/virtual-network-phase1-20261211.md` (Runtime main also
contains a later documentation-only clarification of UDP saturation loss).
405 records complete, all TCP bytes match. The real 50 ms IP delay comparison
shows median 256 KiB / 64 KiB ratios of Mac 3.08x, Linux 1.79x, Windows 2.32x.
Saturation UDP loss remains explicitly measured; completed rows do not imply
zero UDP loss. Real guest paced UDP round trips deliver every record.

Additional isolation acceptance uses actual listening host TCP **and UDP**
oracles: both succeed from NAT, then receive zero traffic from internal. These
positive controls distinguish denied egress from an ordinary closed host port.

The completion archive contains final UI screenshots, source SHA, zero-warning
WinUI build log, oracle logs and restoration assertions; original TOML/private
backups and TOML-preview screenshots are excluded. Its SHA-256 is recorded in
`completion-evidence.sha256`. The existing Dev was rebuilt from the committed
main source, with no Stable promotion. Reusable cold/live guest acceptance is in
`scripts/validation/network_phase1/`; formatting is checked for exact AST equality
with the programs executed on the physical Windows host.

Apple/Linux app checks and unchanged integration suites are reused. The test-only
WAN facilities were followed by all-target strict Clippy and network unit tests
on all three targets (Apple 228 / Linux 229 / Windows 232 passed; the WAN benchmark
is explicitly invoked and otherwise ignored). No Phase 2 engine/repository was
started. Four product main lines now pin the validated network implementation.


Final installed receipt: clean Dev product `e1890e0a3e430af94969d548ba485b90223afe29`,
Runtime `d67ea63780486100fc5216b5b211f9071ac5ecaf`, `dirty=false`. Core executable/
GUI/GPU hashes and the exact dialog source SHA are in `final-install-evidence.zip`.
Installed doctor/offline help pass; every original Dev TOML byte is restored, all
Dev guests are stopped and task network profiles are absent. Stable program hashes
match the separately observed installation, and its configuration text matches the
initial snapshot. The receipt commit is documentation-only; installed source
identity remains the tested code commit above, without another rebuild.
