# Windows virtual network Phase 1 / creation wizard (2026-12-12)

Runtime production `5b9b199d`; paired pin `30725227` only adds the already
executed guest fixture and its validation record. Existing installed Dev and its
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
- Actual WinUI opens/closes; network/interop pages inspected. Accessible controls
  navigate source -> configuration -> review and cancel without creating an
  environment. Wide/narrow-window screenshots show all card borders, selection
  glyphs and text; no horizontal clipping. Manager preview/save uses the actual
  backend protocol; network form pointer interaction is not claimed.

Original TOML bytes restored; task networks removed; all Dev guests stopped.
Stable **configuration** bytes also match the initial snapshot. Stable program
hashes differ because a separate installation from `trames-win-stable-stage`
occurred at 2026-12-11 15:29:12 UTC, retaining Runtime `aa993e62`. The seven changed
file hashes and observed installation metadata are explicitly archived; whole-run
Stable program hash invariance is **not** claimed or retroactively fabricated.
This task installed Dev only and preserved that independent Stable installation.

The evidence archive is a whitelist of result JSON, build/test logs and app-only
screenshots; it excludes original TOML backups, registry/private state and browser
content. `evidence.sha256` authenticates it. Shared fixture:
`runtime/tests/fixtures/network-phase1.rs`.

Three-platform golden performance baselines remain outstanding; Phase 2 has not
started. Existing Apple/Linux app build checks are reused for the paired pin:
production API unchanged; shared DNS regression and strict Clippy passed on all
three native hosts.
