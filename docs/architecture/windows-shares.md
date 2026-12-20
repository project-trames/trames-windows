# Windows directory shares

Use PowerShell 7 and the installed executable. Grant a specific local directory
to one environment, then declare the target by alias. The second command
replaces the entire mount list. Inspect existing entries first and preserve any
you need. Restart the environment to apply changes.

```powershell
$cli = "$env:LOCALAPPDATA\Programs\Trames\dev\trames.exe"
& $cli env config get alpine-native mounts
& $cli env grant alpine-native share work 'G:\work' rw
& $cli env config set alpine-native mounts '[{"share":"work","target":"/mnt/work"}]'
& $cli env start alpine-native
& $cli env exec alpine-native -- ls /mnt/work
```

Use `ro` for a read-only grant or set `"readonly":true` on a mount.
Either restriction wins. To remove the only mount, stop the guest,
set `mounts` to `'[]'`, then run `env grant alpine-native unshare work`.
A missing grant prevents startup. A guest manifest cannot grant a new
Windows path. Keep host grants separate from portable guest data.

The hosted kernel dispatches filesystem operations synchronously to Windows
using its existing FUSE ABI. No guest daemon, SSH client, TCP port or staging
copy is involved. Each lookup opens one component relative to an existing
directory handle. Regular files and directories use Windows access checks
under the host user. Treat the whole granted tree as accessible to the guest.
Reparse points, alternate data streams and multiply linked files are excluded.
Directory enumeration takes a snapshot per open. Reopen to pick up changes
in directory membership. Windows naming and sharing rules still apply.

Use shares for workspaces and configuration. POSIX ownership, modes, symlink
creation and host-driven inotify events are not emulated. Keep database
storage and Docker layers on the guest filesystem. A container bind should
use the Linux target, for example `--mount type=bind,src=/mnt/work,dst=/work`.

Run `scripts/test-native-shares.ps1` in an installed Dev environment to check
live file updates, read-only enforcement and directory operations.
