# Windows systemd and Firefox status — 2026-12-08

> Historical baseline. The subsequent fixes and successful identified dev acceptance
> are recorded in [Windows application fixes](windows-app-fixes-20261208.md).

This is an assessment of the **existing installed dev**, not acceptance of the
latest Runtime source. No CUDA work, backend/frontend rebuild or installation,
third deployment, private registry or TRAMES_HOME override was performed. Tests
used the existing TramesDev `cts` and `alpine-native` guests. Stable was untouched.

## Build identity

The CLI SHA-256 remained
`a4fe786ebd6c9b82f74bb2926fa059532b826d4c2af905e1adbfd441a35b0bb6`.
Its installation record identifies product `819fe3c9`, Runtime `94ac007c` and
`dirty: true`; the hash is the reliable executable identity. Source main at this
assessment was Windows `a09f1c6`, pinned to Runtime `b201bf3e`. Those later source
commits were not deployed by this test.

At the end, the actual WinUI executable/DLL and GPU DLL hashes differed from the
installation manifest. Actual GUI hashes were **not measured at the start**, so
this does not establish when they changed or who changed them. Another task owns
UI development; this assessment neither changed its files nor created an isolated
installation. Current native-window attempts cannot establish acceptance of a
coherent, identified product bundle.

## Observed results

| Area | Result and limit |
| --- | --- |
| systemd product boot | Not integrated: current Windows `product::validate` requires Linux + shell mode. Both existing guests actually had `sh` as PID 1. Neither original image contained systemd. |
| Shared systemd implementation | Runtime has the container setup, readiness monitor and terminal integration in `trames-distro::systemd`; this is source evidence, not an amd64 WHPX boot result. No systemd PID 1 boot was performed. |
| Package management / HTTPS | Passed: existing Alpine repositories, real `apk add`, HTTPS wget and curl. curl downloaded 577 bytes from example.com. |
| Firefox package and loader | Official Alpine `firefox 142.0-r0` installed; `firefox --version` returned Mozilla Firefox 142.0. |
| Firefox page rendering | Not passed: ordinary headless invocation with a local JavaScript/Canvas page did not produce its PNG. It was terminated by the test's 120-second guest timeout; CLI returned 143 after 124.35 s. This is a timeout, not evidence of a spontaneous SIGSEGV. No content-sandbox bypass was used. |
| D-Bus session bus | Failed: D-Bus 1.16.2 could not obtain root's supplementary groups; musl returned EIO. It subsequently reported a misleading memory-allocation failure. |
| Basic pipe poll | Passed in a small static amd64 musl fixture: timeout returned 0; a readable pipe returned 1/POLLIN. Firefox's glxtest error does not demonstrate that all poll operations fail. |
| Native GUI recheck | Inconclusive: the installed presenter exited and the native control connection reset with Winsock 10054. Both ping and subscribe probes connected then reset. GTK/foot/Firefox windows received no new acceptance from this run. Historical GTK/foot results remain in the earlier report. |

Firefox emitted `ManageChildProcess(glxtest): poll failed: No error information`,
`No GPUs detected via PCI` and `RenderCompositorSWGL failed mapping default
framebuffer, no dt`. These logs alone do not identify a hardware fault, a Vulkan
regression, a JavaScript failure or the exact rendering defect. Visible Wayland
Firefox must be retested after the control/presenter prerequisites are working.

The first combined D-Bus/browser script stopped at its D-Bus failure. A separate
browser-only script performed the actual Firefox page attempt above; these are
not two independent browser failures.

## D-Bus failure narrowed to a socket/path boundary

A native Runtime syscall trace shows the attempted NSCD Unix socket connection
returning `-5`. A small independent guest C fixture, using original musl APIs,
observed:

```text
getgrouplist("root", 0): -1, errno=5
connect("/definitely-missing.sock"): errno=2
connect("/run/nscd/socket"): errno=5
connect("/var/run/nscd/socket"): errno=5
poll(empty pipe, timeout): 0
poll(readable pipe): 1, revents=POLLIN
```

The socket and its intermediate `nscd` directory were absent. musl's NSCD query
normally falls back on ENOENT/ECONNREFUSED/EACCES, but propagates EIO. Thus this
runtime pathname behavior blocks supplementary-group lookup and D-Bus startup.
The exact function producing the incorrect error has not been located, and no
Linux-host native comparison was run. No workaround directory, fabricated NSCD
response or edited D-Bus binary was used to turn this into a pass.

## State and follow-up

Firefox, D-Bus, curl and their official dependencies remain in the existing dev
Alpine: 165 packages / 710 MiB total after installation. Test profiles and the
small diagnostic fixture are in that guest's `/tmp`; they are not a deployment or
registry. Both guests were returned to stopped, with their original configuration
revisions unchanged. The one-time desktop test task was removed and trace mode
was cleared. No frontend or stable installation was written by this assessment.

The next compatibility work is to correct the missing-path socket error, verify
D-Bus, connect the existing systemd boot/monitor/shutdown flow to Windows, and
repeat Firefox page/window acceptance with an identified dev backend/presenter
pair. Audio, host directory mounts and bridge configuration are also still
rejected by the Windows product's current validation gate; they were not tested
as functioning capabilities here. No full gVisor or Vulkan CTS suite was rerun.

[Structured summary](windows-systemd-firefox-20261208/summary.json) and
[evidence/scripts](windows-systemd-firefox-20261208/evidence.zip) preserve the
actual initial inventory, failed attempts, trace, package logs and final state.
Evidence SHA-256:
`02dfe518f69296c18ffadb5db3d9d58bbc1f79c9a971f740e4cae3f3ad779cc6`.
