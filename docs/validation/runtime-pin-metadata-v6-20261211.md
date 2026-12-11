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
