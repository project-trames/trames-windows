# SPDX-License-Identifier: GPL-3.0-or-later
param([ValidateSet('Stable','Dev')][string]$Channel)
$ErrorActionPreference='Stop'
$root=Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
$env:TRAMES_HOME=$null
$env:TRAMES_CAPTURE_DIR=Join-Path $root ('target\channels-setup\ui\'+$Channel.ToLowerInvariant())
New-Item -ItemType Directory -Force $env:TRAMES_CAPTURE_DIR | Out-Null
$gui=Join-Path $env:LOCALAPPDATA ('Programs\Trames\'+$Channel.ToLowerInvariant()+'\Trames.WinUI.exe')
try {
    if($Channel -eq 'Dev') {
        # This helper is launched by Explorer outside Task Scheduler's job.
        $start=[Diagnostics.ProcessStartInfo]::new((Join-Path (Split-Path $gui -Parent) 'trames.exe'),'env start alpine-native')
        $start.UseShellExecute=$false;$start.CreateNoWindow=$true;$start.RedirectStandardOutput=$true;$start.RedirectStandardError=$true
        $process=[Diagnostics.Process]::Start($start)
        $stdout=$process.StandardOutput.ReadToEnd();$stderr=$process.StandardError.ReadToEnd();$process.WaitForExit()
        [IO.File]::WriteAllText((Join-Path $env:TRAMES_CAPTURE_DIR 'resident.stdout'),$stdout)
        [IO.File]::WriteAllText((Join-Path $env:TRAMES_CAPTURE_DIR 'resident.stderr'),$stderr)
        if($process.ExitCode -ne 0){throw ('Installed dev resident startup failed: '+$stderr)}
    }
    Start-Process $gui -WorkingDirectory (Split-Path $gui -Parent) | Out-Null
} catch {
    $_ | Out-String | Set-Content (Join-Path $env:TRAMES_CAPTURE_DIR 'launch.error')
    throw
}
