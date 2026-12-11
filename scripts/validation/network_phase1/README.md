# Installed-Dev network acceptance

Use only the existing Windows Dev installation and its `alpine-native` / `cts`
environments. These scripts reject `TRAMES_HOME`, require the installed Dev
marker and preserve the original TOML bytes in a **private artifact directory**.
They do not create another registry or deployment. All environments must be
stopped before the cold stage. The crash stage deliberately terminates the
backend it started, after verifying a retained native handle's executable and
creation time; it never selects processes by name alone.

Build `runtime/tests/fixtures/network-phase1.rs` as a static
`x86_64-unknown-linux-musl` ELF and copy it into a new artifact directory as
`network-phase1-amd64`. The fixture SHA is part of its unique imported guest path.
Use an ordinary new logs directory for each full run, for example
`target/network-acceptance-YYYYMMDD`; it contains private backups, not a new guest.

From the Windows product repository, run with a Python 3 interpreter:

```powershell
python scripts/validation/network_phase1/cold.py --output target/network-acceptance-YYYYMMDD
# Check every exit status; stop the sequence on failure.
python scripts/validation/network_phase1/live.py --output target/network-acceptance-YYYYMMDD setup
python scripts/validation/network_phase1/live.py --output target/network-acceptance-YYYYMMDD nat
python scripts/validation/network_phase1/live.py --output target/network-acceptance-YYYYMMDD concurrent
python scripts/validation/network_phase1/live.py --output target/network-acceptance-YYYYMMDD pair
python scripts/validation/network_phase1/live.py --output target/network-acceptance-YYYYMMDD internal
python scripts/validation/network_phase1/live.py --output target/network-acceptance-YYYYMMDD internal-host-denial
python scripts/validation/network_phase1/live.py --output target/network-acceptance-YYYYMMDD ports
python scripts/validation/network_phase1/live.py --output target/network-acceptance-YYYYMMDD crash
python scripts/validation/network_phase1/live.py --output target/network-acceptance-YYYYMMDD regression
```

Always run `cleanup` and then `restore` in a `finally` block, including on failure.
`cleanup` removes only the SHA-named imported fixture; `restore` stops the guests,
checks for external configuration edits, restores original TOML bytes and removes
only this run's named network profiles. A failed cleanup must not skip restore.
Do not overwrite or reinitialize a pending `state-private.json`; resume/restore
it first. Keep private state and raw TOML backups out of published artifacts.

The native host oracle independently counts all 256 simultaneously active NAT
connections and checks every byte. Internal isolation uses positive NAT controls
against the **same listening** TCP and UDP host sockets. Peer transfers verify
8 MiB TCP and 64 x 60,000-byte UDP on both NAT and internal bridges.

The same programs were executed on the real Windows host for the Phase 1 report;
repository formatting expands statements without changing the parsed program.
WinUI control automation and build/CLI evidence are recorded in the report.
