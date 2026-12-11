# v6 Runtime pin metadata closure

2026-12-11. The Git submodule pin had advanced through the validated v6 work,
but `runtime-version.json` still declared the early `af703e1d` revision. The
version metadata now matches the actual submodule at
`a9f6bafb830c6fdb23fd2f76cb6df30324213d5c`.

The paired Runtime commits update execution-boundary checks and the complete
locked dependency notices.
Its complete `crates` tree is identical to validated `72a1a46d`
(`31a3b688a88128facb158496431bca2c8bdc2ef9`). The accepted WHPX native tests,
profiling ON/OFF, and 20-core register/TLB stress are reused; there is no new
production Rust or dependency version in this pin update.

The Runtime check passes against the real Windows Cargo graph and original
source-only completion/host-wait checks. See
`runtime/docs/validation/v6-boundary-checks-20261211.md` for hashed logs.
Ordinary builds install only Dev. Stable promotion and a new performance claim
are outside this metadata update. The earlier formal Geekbench scores remain
bound to their recorded Stage4B executable; they are not relabelled as a score
for a subsequent rebuild.

## Installed Dev verification after reboot

The official `scripts/build-gui.ps1 -Release -Install` completed successfully
from clean Windows `84118394a5545c87e1bc662f326a3a420f708ae4` and Runtime
`a9f6bafb830c6fdb23fd2f76cb6df30324213d5c`. WinUI Release reported zero errors.
The installed Dev metadata reports those exact revisions, `dirty: false`, and
build UTC `2026-12-11T01:38:56.8926278Z`. Installed `trames.exe` SHA-256:

`4122f443cd2011b400dc42eef82410c0774ba20c05fff20ab25351f39a56219d`.

The installed CLI passes version and WHPX doctor checks. The existing CTS boots
normally with PID1 **systemd**, `cpus = all`, **20 visible CPUs**, `memory = auto`.
A pipe-based `/bin/sh` executes `/bin/true`, `getconf _NPROCESSORS_ONLN`, and
`cat /proc/1/comm`, then the original normal stop path succeeds. Startup was
2.474 s, command 0.076 s, stop 3.088 s; these are one cold smoke observation,
not a Firefox/Geekbench performance result. This smoke did not enable profiling
or ETW. Formal earlier profiling-ON/ETW-OFF performance evidence is reused only
for its original executable, as stated above.

All existing environment configurations are byte-equivalent after the smoke;
all Dev environments finish stopped. Every Stable installation file hash is
unchanged across the build, install and smoke. No third installation, registry
or environment was created. This follow-up records evidence only and does not
require another release rebuild.

[Hashed installation evidence](runtime-pin-metadata-v6-20261211/evidence.sha256)
contains the full official build log, installed source metadata, before/after
configuration, Stable hashes and command outputs.
