# SPDX-License-Identifier: GPL-3.0-or-later
# Run against an installed, stopped Dev shell guest with no existing mounts.
param([string]$Guest = 'alpine-native')
$ErrorActionPreference='Stop'
$cli=Join-Path $env:LOCALAPPDATA 'Programs\Trames\dev\trames.exe'
function Invoke-ShareTestCli {
    & $cli @args
    if ($LASTEXITCODE) { throw "trames-dev failed with exit $LASTEXITCODE" }
}
$snapshot=Invoke-ShareTestCli env list | ConvertFrom-Json
$envRow=$snapshot.environments | Where-Object { $_.config.environment.name -eq $Guest }
if ($snapshot.channel -ne 'dev' -or !$envRow -or $envRow.running -or
    $envRow.config.boot.mode -ne 'shell' -or $envRow.config.mounts.Count -or
    $envRow.grants.shares.probe_rw -or $envRow.grants.shares.probe_ro) {
    throw 'Need a stopped Dev shell environment with no mounts and unused probe aliases'
}
$dir=New-Item -ItemType Directory -Path (Join-Path $env:TEMP ("trames-share-" + [guid]::NewGuid()))
$mounted=$false
$started=$false
$granted=@()
try {
    Set-Content -LiteralPath "$dir\from-host" -Value first -NoNewline
    foreach ($mode in 'rw','ro') {
        Invoke-ShareTestCli env grant $Guest share "probe_$mode" $dir.FullName $mode
        $granted+="probe_$mode"
    }
    $mounts='[{"share":"probe_rw","target":"/mnt/probe"},{"share":"probe_ro","target":"/mnt/view","readonly":false}]'
    Invoke-ShareTestCli env config set $Guest mounts $mounts | Out-Null
    $mounted=$true
    Invoke-ShareTestCli env start $Guest
    $started=$true
    Invoke-ShareTestCli env exec $Guest '--' /bin/sh -ec 'cd /mnt/probe; test "$(cat from-host)" = first; ls -a; mkdir sub; printf guest >sub/new; mv sub/new 你好; rmdir sub; test "$(cat /mnt/view/你好)" = guest; if touch /mnt/view/no 2>/dev/null; then exit 1; fi'
    if ((Get-Content -LiteralPath "$dir\你好" -Raw) -ne 'guest') {throw 'Guest write not visible'}
    Set-Content -LiteralPath "$dir\from-host" -Value other -NoNewline
    Invoke-ShareTestCli env exec $Guest '--' /bin/sh -ec 'cd /mnt/probe; test "$(cat from-host)" = other; rm 你好; printf second >from-host'
    if ((Test-Path "$dir\你好") -or (Test-Path "$dir\no") -or (Get-Content "$dir\from-host" -Raw) -ne 'second') {throw 'Unexpected final directory state'}
    Write-Output 'Native share round trip passed'
} finally {
    if ($started) {Invoke-ShareTestCli env stop $Guest}
    if ($mounted) {Invoke-ShareTestCli env config set $Guest mounts '[]' | Out-Null}
    foreach ($alias in $granted) {Invoke-ShareTestCli env grant $Guest unshare $alias}
    Remove-Item -LiteralPath "$dir\from-host" -ErrorAction SilentlyContinue
    if (!(Get-ChildItem -LiteralPath $dir.FullName -Force)) {[IO.Directory]::Delete($dir.FullName)}
}
