# Linux-isolated KVM promotion Runtime pin

2026-12-11. Windows pairs published Runtime `01248276`. KVM and its ioctls/
bindings are isolated to Linux and are absent from the Windows product closure.
On the physical Windows node, KVM's unsupported-host all-target check passes;
the final complete Windows workspace check and actual dependency guards pass
using the original native-build-env.ps1, with the Runtime checkout clean.
The final workspace check completes in 1m31s. Existing Vulkan unused-parameter
and vendored dependency warnings are retained; there is no new KVM warning.

This is a source ownership/pin update, not a Windows backend algorithm change.
No Dev/Stable bundle is installed and no prior Geekbench score is relabelled as
this pin. The installed Dev executable remains the accepted
`4122f443cd2011b400dc42eef82410c0774ba20c05fff20ab25351f39a56219d`.
The actual Linux coverage, source preservation, strict cross-platform checks and
missing ARM KVM hardware are detailed in Runtime's Stage 0/1 validation records.
