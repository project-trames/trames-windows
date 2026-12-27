<p align="center">
  <img src="https://raw.githubusercontent.com/project-trames/.github/main/assets/trames-icon.png" alt="Trames icon" width="112">
</p>

<h1 align="center">Trames Windows</h1>

<p align="center">
  <strong>A native amd64 Linux workspace for Windows, powered by Windows Hypervisor Platform (WHPX) and the shared Trames userspace kernel.</strong>
</p>

<p align="center">
  Run unmodified <code>amd64</code> Linux binaries directly on Windows with hardware-accelerated CPU execution, native WinUI 3 management, Wayland/Vulkan GPU windows, and a unified CLI.<br>
  No guest Linux kernel—ELF loading, Linux ABI, scheduling, fork/COW, signals, networking, and VFS are served directly by <code>trames-runtime</code>.
</p>

<p align="center">
  <a href="#requirements"><img src="https://img.shields.io/badge/Windows-amd64-30303d?style=flat-square&amp;logo=windows&amp;logoColor=white" alt="Windows amd64"></a>
  <a href="#architecture"><img src="https://img.shields.io/badge/execution-WHPX-7c5269?style=flat-square" alt="Windows Hypervisor Platform"></a>
  <a href="#features"><img src="https://img.shields.io/badge/GUI-WinUI%203%20%2B%20Vulkan-f0ad43?style=flat-square" alt="WinUI 3 and Vulkan"></a>
  <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/Rust-nightly-b65437?style=flat-square&amp;logo=rust&amp;logoColor=white" alt="Rust nightly"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-7c5269?style=flat-square" alt="GPL-3.0-or-later"></a>
</p>

<p align="center">
  <a href="#features">Features</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#building-and-validation">Building</a> ·
  <a href="#cli-terminal-and-configuration">CLI</a> ·
  <a href="#documentation">Documentation</a> ·
  <a href="#license">License</a>
</p>

---

## Features

Trames Windows runs unmodified Linux `amd64` environments on Windows hosts through `trames-whpx::Cpu` wired into the shared `trames-runtime` Session and native Win32 file, network, IPC, shared-memory, and wait primitives:

* **Native WHPX Execution (`amd64`)**: Hardware-accelerated execution via Windows Hypervisor Platform (`WinHvPlatform.dll`, loaded on demand—`help`/`version` do not initialize the hypervisor), supporting multi-vCPU partitions, full FP/TLS (`FS`/`GS`, x87/SSE, AVX/AVX2, FSGSBASE), and standard `amd64` vDSO (`clock_gettime`, `clock_getres`, `gettimeofday`, `time`, `getcpu`, `getrandom`).
* **WinUI 3 Launcher & Native Desktop Windows**: Native WinUI 3 environment manager (list, create, start/stop, settings, terminal, app launcher) with per-environment presentation processes, Wayland window titles, direct SHM icon to `HICON` conversion, and HiDPI/scaling support.
* **Native Vulkan Compute & GPU Compositing**: Hardware Vulkan compute and Wayland GPU surface compositing inside WinUI windows (validated on NVIDIA RTX 4070 SUPER and Intel UHD 770), mixing GPU and SHM planes with discrete-GPU preference and cross-process device-identity matching.
* **Distros & Systemd**: Hardware-validated Alpine `amd64` and Debian `amd64` (including unmodified Debian `systemd` PID 1 boot, D-Bus, services, and graceful shutdown), persistent state, package management, and desktop apps (`foot`, GTK 3 Demo, Firefox).
* **Private Networks**: Named bridge networks with NAT or internal isolation, scoped DNS names, and TCP/UDP host publication gated by the environment request and independent host grant. The CLI and WinUI edit the same atomic configuration.
* **Unified CLI & Native Console**: Foreground ELF execution, distro creation, background sessions, interactive PTY shells in Windows Terminal / system console, binary-safe redirected pipes, and atomic TOML configuration (`env config get`/`set --preview`).

### Private networks

```powershell
trames-dev network create work
trames-dev env config set alpine-native network.mode bridge network.bridge work
trames-dev env grant alpine-native ports on
trames-dev env config set alpine-native interop.ports.enabled true
trames-dev env publish alpine-native 127.0.0.1:8080 80 tcp
trames-dev env start alpine-native
```

Use `network create work --internal` for bridge-local traffic and DNS without
outbound NAT or external DNS forwarding. Members resolve by name and `.trames`
aliases. `network ls --json`, `inspect`, and `remove` use the shared registry.
Port rules and grants apply on the next start; stopping releases their host
listeners. WinUI exposes the same network selection, rules and authorization.

### Current Scope & Parity Notes

[Windows directory shares](docs/architecture/windows-shares.md) use local file handles and start with the environment. Audio and Android guest boot are not yet wired on Windows; full feature parity with [Trames Mac](https://github.com/project-trames/trames-mac) is in progress. See [Native Desktop Architecture](docs/architecture/native-desktop.md) and [Windows GPU Architecture](docs/architecture/windows-gpu.md).

---

### Optional Guest sessions

Choose **Trames Settings → Startup kernel**, **Environment settings → Startup kernel**, or the environment's tray submenu. Each environment starts with Hosted until you save a different choice. The manager shows the running kernel and the next selection separately. Saving keeps the current session alive. Use **More → Restart** to apply the change after saving your work. Manual starts, tray auto-start, and `env start NAME` or `env restart NAME` share the same saved profile.

Guest settings include CPU count, memory in MiB, network access, authorized folders and one port rule per line. For example, `tcp,127.0.0.1:18080,8080` publishes a local TCP endpoint. Use host access for forwarding and grant ports separately. Check any service-specific proxy overrides before switching back to Hosted. Kernel selection does not rewrite systemd units, change Windows login startup, or grant access to devices.

The host saves this profile in `deployment.json` alongside the environment's grants. To edit it from PowerShell, read the current revision first.

```powershell
$launch = trames env kernel work | ConvertFrom-Json
$launch.profile.kernel = 'guest'
$launch.profile | ConvertTo-Json -Depth 8 -Compress | trames env kernel work set $launch.revision
```

An explicit `env start NAME --kernel hosted` or a fully specified Guest command overrides only that launch. Foreground `env run` keeps its explicit deployment options.

On Windows x64 with an NVIDIA GPU, follow the [CUDA setup and checks](tests/gpu/README.md#cuda-on-windows-dev) to stage the matching Linux driver files. Then use `trames-dev env run NAME --cuda -- /usr/bin/env nvidia-smi` in a trusted Dev environment. Hosted and WHPX Guest support this experimental launch grant. It is off by default and never saved to the environment.

To bundle a Guest profile, set `TRAMES_SESSION_IMAGES` to a directory of matching amd64 WHPX session images before building. Run `scripts/build-gui.ps1 -Channel Stable -Release -PromoteStable` for a stable package. The images must come from the same Runtime revision as the monitor.

With `session-4-4096.ram` installed, try `trames env run NAME --kernel guest --offline --cpus 4 --memory-mib 4096 -- /bin/true` on a stopped test environment. Use `--outbound` in place of `--offline` for outbound networking. Current product images also accept smaller CPU and memory requests within the environment limits.

Use `--host` for host loopback access, add `--publish tcp,127.0.0.1:18080,8080` for a local listener, and use `--shares` to mount configured directories. These options require the corresponding owner grants. See [Guest resources and example launches](runtime/docs/architecture/environment-boot.md#desktop-guest-resources) for configuration, listener scope and filesystem limits.

## Architecture

* **`crates/trames-whpx`**: Single-process WHP partition, per-thread vCPU ownership, `HardwareStorage` GPA mapping, full context & checkpoint convergence, and native cancellation.
* **`runtime/crates/trames-x86_64`**: Shared `amd64` Ring 0 monitor, page-table management, vDSO, and checkpoint contracts.
* **`runtime`** ([`trames-runtime`](https://github.com/project-trames/trames-runtime)): Shared userspace Linux kernel, memory, VFS, networking, Wayland, and Session—also shared by [Trames Mac](https://github.com/project-trames/trames-mac), [Trames Linux](https://github.com/project-trames/trames-linux), [Trames iPad](https://github.com/project-trames/trames-ipad), [Trames Android](https://github.com/project-trames/trames-android), and [trames-run](https://github.com/project-trames/trames-run).
* **`crates/trames-windows`**: Native Windows product lifecycle, console bridge, memory pressure handling, configuration, and presentation transport.
* **`apps/Trames.WinUI`**: Native WinUI 3 environment manager, per-environment presenter process, and Wayland scene/input integration.

### Execution & Memory Notes

* Guest pages retain canonical ownership in `trames-runtime`; host borrows revoke only the corresponding physical page's hardware alias without adding coordinator threads or polling buses.
* The Ring 0 monitor mailbox preserves complete FP/TLS state so normal syscalls avoid WHP register/XSAVE reads and use batched register transfers, while cold exits read full native state. See [Shared x86 Monitor](runtime/docs/architecture/x86-monitor.md).
* WHPX private RAM reserves 2 MiB host regions while committing, accounting, and tracking byte borrows at 4 KiB granularity; up to 63 unreferenced private pages may batch adjacent GPA unmaps before freeing host memory, while file/GPU imported mappings unmap immediately.
* Standard `amd64` vDSO reads calibrated guest TSC for monotonic clocks (re-sampled on Windows power resume notifications), current runtime slot for `getcpu`, and host CSPRNG cache for small `getrandom` calls; wall/boottime clocks retain syscall fallback. See [Standard vDSO Record](docs/validation/windows-vdso-20261208.md).

---

## Building and Validation

### Requirements

* Windows `amd64` with firmware virtualization and **Windows Hypervisor Platform** enabled (requires reboot after enabling).
* Visual Studio C++ x64 tools, Windows SDK, Rust nightly (`nightly-2026-10-16`), LLVM `clang`, Python 3, and native Perl (e.g., Strawberry Perl with core modules).
* .NET 8 SDK for building `Trames.WinUI`.

Build scripts auto-discover `clang` from `PATH`, LLVM, Visual Studio, or Android NDK (or set `TRAMES_X86_CLANG` / `TRAMES_PYTHON`).

```powershell
git clone --recurse-submodules https://github.com/project-trames/trames-windows.git
cd trames-windows
rustup toolchain install nightly-2026-10-16 --profile minimal --component rustfmt --component clippy

./scripts/build.ps1 -Release
./target/release/trames.exe doctor
./target/release/trames.exe smoke
./scripts/validate-whpx.ps1 -Release
./scripts/build.ps1 -Test
./scripts/build.ps1 -Check
./scripts/validate-cli.ps1
```

Build and install the self-contained WinUI 3 desktop bundle (defaults to the `Dev` channel):

```powershell
./scripts/build-gui.ps1 -Release -Install
& "$env:LOCALAPPDATA\Programs\Trames\dev\Trames.WinUI.exe"
```

### Installation Channels

| Channel | Application Directory | Data Directory | Entry Points |
| :--- | :--- | :--- | :--- |
| **Stable** | `%LOCALAPPDATA%\Programs\Trames\stable` | `%LOCALAPPDATA%\Trames` | Trames Stable / `trames` |
| **Dev** | `%LOCALAPPDATA%\Programs\Trames\dev` | `%LOCALAPPDATA%\TramesDev` | Trames Dev / `trames-dev` |

Normal desktop builds install to `Dev` (used directly for CLI/GUI/GPU validation); promote validated builds explicitly via `-Channel Stable -PromoteStable`. `TRAMES_HOME` overrides the data directory when set.

GPU SDK build instructions are in [guest/README.md](guest/README.md). Vulkan mode supports `auto`, `enabled`, and `disabled`.

---

## New Environment

Choose Alpine, Debian, a custom amd64 rootfs, a TOML profile, a Trames backup, or a stopped private store. A profile creates a fresh filesystem using the specified image. Relative image paths resolve from the profile directory. To retain installed files, use a backup or a store copy instead. Both receive a new UUID and independent host grants.

Debian downloads the standard daily tools by default. Choose `development` for additional C/C++ and Python tools, or `minimal` to skip the daily tools. All three presets install `whiptail` and require network access. Choose shell or systemd independently. CPU and memory choices apply during setup.

```powershell
trames env create work --distro debian --packages development --init systemd --cpus 4 --memory 4GiB
trames env create from-profile --config .\env.toml
trames env backup work .\work.tar.gz
trames env restore restored .\work.tar.gz
trames env import-store imported C:\archives\work\store
```

Use **More → Back up environment** while stopped to save a new archive. Restore verifies the archive inventory and checksums. The clipboard grant records authorization for guest integrations. It does not change Windows Terminal copy and paste or enable a Windows clipboard bridge on its own.

## CLI Terminal and Configuration

Persistent environments work directly inside Windows Terminal or the system console with full interactive PTY input, `Ctrl+C`, and resize forwarding; redirected I/O defaults to separate binary `stdin`/`stdout`/`stderr` pipes.

```powershell
# Create, start, and run GUI or CLI applications
trames env create alpine --distro alpine
trames env start alpine
trames env shell alpine
trames env exec alpine --pty -- /bin/sh
trames env exec alpine --no-pty --cwd /tmp --env MESSAGE=hello -- /bin/sh -c 'printf "%s\n" "$MESSAGE"'
trames env exec alpine -- /bin/sh -c 'apk update && apk add foot font-dejavu gtk+3.0-demo'
trames env exec alpine -- /usr/bin/gtk3-demo
trames env stop alpine

# Inspect and update per-environment configuration atomically (shared with WinUI)
trames env config fields
trames env config get alpine
trames env config get alpine resources.cpus
trames env config set alpine resources.cpus 4 --preview
trames env config set alpine resources.cpus 4
```

`env put NAME HOST GUEST [--executable]` imports new files into a stopped environment (refusing to overwrite existing files). `env config set` accepts `--revision HASH` to prevent lost updates.

### Diagnostics & WHPX Profiling

To capture per-worker WHPX timing and raw syscall counts, set `TRAMES_WHPX_PROFILE` to an absolute JSONL path inside an existing directory **before starting a stopped environment** (disabled by default; appends on existing worker threads with no background sampling thread; keep disabled for cold-start measurements).

---

## Documentation

| Domain | Architecture & Validation Records |
| :--- | :--- |
| **Desktop & GPU Architecture** | [Native Desktop](docs/architecture/native-desktop.md) · [Windows GPU](docs/architecture/windows-gpu.md) · [Guest GPU SDK](guest/README.md) |
| **Core WHPX Validation** | [Initial WHPX amd64](docs/validation/whpx-amd64-20261206.md) · [Shared Partition](docs/validation/whpx-shared-partition-20261207.md) · [Runtime Session](docs/validation/whpx-runtime-session-20261207.md) · [Standard vDSO](docs/validation/windows-vdso-20261208.md) |
| **Desktop, GPU & Apps** | [Native Desktop Validation](docs/validation/win32-desktop-20261207.md) · [Windows GPU (RTX 4070 SUPER / UHD 770)](docs/validation/win32-gpu-20261207.md) · [App & Systemd Fixes](docs/validation/windows-app-fixes-20261208.md) · [CLI Completion](docs/validation/win32-cli-completion-20261207.md) |
| **Compatibility & CTS** | [gVisor & Dual-GPU Vulkan CTS](docs/validation/win32-gvisor-vulkan-cts-20261207.md) · [Compatibility Repairs & Driver Comparison](docs/validation/win32-compatibility-repairs-20261207.md) |

---

## Community and Contributing

Bug reports, reproduction cases, benchmarks, and pull requests are welcome. Please read our [Contribution Guidelines](https://github.com/project-trames/.github/blob/main/CONTRIBUTING.md) and [`AGENTS.md`](AGENTS.md) before submitting patches.

* **Issues**: [GitHub Issue Tracker](https://github.com/project-trames/trames-windows/issues)
* **Security**: Report vulnerabilities privately per [SECURITY.md](https://github.com/project-trames/.github/blob/main/SECURITY.md)
* **Conduct**: We adhere to the [Project Code of Conduct](https://github.com/project-trames/.github/blob/main/CODE_OF_CONDUCT.md)
* **AI Agent Consent**: AI agents interacting with this repository are requested to follow [`AGENT-CONSENT.md`](AGENT-CONSENT.md) (ARCP)

---

## License

Trames Windows is licensed under the **GNU General Public License v3.0 or later** ([GPL-3.0-or-later](LICENSE)).
Native WHP API contracts reference Microsoft's [Windows Hypervisor Platform documentation](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/hypervisor-platform).

---

<p align="center">
  Part of <a href="https://github.com/project-trames">Project Trames</a> · A portable userspace Linux runtime with pluggable execution engines.
</p>
