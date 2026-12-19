# Native Windows desktop

The product uses the original amd64 Runtime Session, Linux ABI, distro registry,
VFS store, network, workers, HostSpawn/console transports and Wayland server with
WHPX. No Rust coordinator/service thread or polling bus is added.

`env run` is foreground execution. `env start` runs the original multi-PTY shell
launcher waiting on private fd 3. `env exec` uses original guest process families,
credentials, pipes, cancellation and Linux wait status. Stop verifies native
AF_UNIX peer PID, retained process handle and creation time against the per-run
owner record, then waits on that exact handle. Completion synchronizes VFS.
Resident boot inherits no parent handles and opens its own log. It requests
Windows Job breakaway so the terminal, SSH session or GUI can exit independently.
If Windows denies process creation with ERROR_ACCESS_DENIED, the launcher
retries once without CREATE_BREAKAWAY_FROM_JOB. The resident then remains
subject to the parent job's limits and lifetime. Once Windows has created a
child, a readiness failure never triggers a second launch.

SSH logon default process/token DACLs can exclude the same account's desktop.
The resident merges account-SID grants of only process limited-query/wait and
token-query rights. It grants no Runtime handle-duplication, VM, termination or
token-adjustment rights. Peer authentication still compares token user SID,
native peer PID and process creation time.

The native WinUI 3 manager provides list/detail/create/start/stop/application and
settings flows. Snapshot/preview/save use the original strict manifest model,
validator and TOML encoder. Registered UUID/image provenance are immutable.
Per-UUID drafts carry a revision over instance/explicit/effective profile bytes;
stale writes fail with the draft intact. Saving config does not stop a running
guest. Layout uses actual Windows DPI/work area and semantic theme resources.
There is no refresh timer.

Each environment has its own WinUI presenter process, independent of manager
window lifetime. A manager with running application transports hides on close,
continues draining those original exec clients, and exits after the last one
finishes. Source EOF/failure exits the presenter, reclaiming even unread
capability slots after Runtime failure. Private native AF_UNIX carries bounded,
versioned, little-endian length-prefixed JSON metadata, never pixel payloads.
One presenter is authenticated by retained process handle and same-user SID.
Control-only peers request query/wait rights; only subscribing presenters upgrade
to duplication rights, verified against the exact retained kernel object.
Runtime duplicates only read-access shared files into that exact process and
retains original Wayland buffer/icon leases until ack. The receiver borrows those
slots and makes independent duplicates. It verifies native volume/128-bit file
identity before mapping: a slot retired on disconnect cannot substitute another
file. Mappings are read-only and geometry/ranges checked. Frames/window,
metadata, total pending frames and exported handles are bounded.

The presenter composes original scene order, viewport crop, destination geometry,
all eight Wayland buffer transforms and premultiplied alpha into an owned bitmap.
Focus, physical evdev keys/modifiers, pointer/buttons, wheel, resize and close go
to the original server. HWND titles are verbatim Wayland titles. Direct
xdg_toplevel_icon_v1 SHM icons become owned HICONs and follow icon changes;
no product prefix/logo is imposed. Icon-name/theme lookup is not yet implemented.
Native Vulkan source-read fences and swapchain submission ack GPU presentation;
software XAML frames ack at Rendering. Discarded/closed/minimized frames ack
without presentation. Receiver mappings retire before ack, then Runtime retires
its slots and leases. These callbacks are not display/GPU hardware timestamps.

Initial desktop presentation is software SHM. Native Vulkan/DXGI interop, audio,
host filesystem grants, bridge management and Android product boot are
not yet connected; explicit unsupported requests fail. Shared original Runtime
execution does not imply parity with every Mac product integration.

Windows systemd boot reuses the shared distro container preparation, authenticated
PID 1 notification monitor and systemd console launcher. The existing host wait
retains the notify socket; startup readiness follows READY=1, and host stop sends
the negotiated guest systemd shutdown signal. Native Windows realtime clock-step
events provide timerfd CANCEL_ON_SET without a new resource-service thread.
See [application acceptance](../validation/windows-app-fixes-20261208.md).

Wayland callback timestamps use a monotonic per-server epoch and 32-bit wrapping
milliseconds. Every new image must not reset the producer's clock to timestamp
zero; the real frame-clock fixture covers this independently of vkcube.
