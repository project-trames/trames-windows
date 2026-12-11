param(
    [ValidateSet('Dev','Stable')][string]$Channel = 'Dev',
    [string]$SourceDirectory = '',
    [switch]$PromoteStable
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
if ($Channel -eq 'Stable' -and -not $PromoteStable) { throw 'Stable is updated only with -PromoteStable. Ordinary installs use Dev.' }
if (-not $SourceDirectory) { $SourceDirectory = Join-Path $root ('target\' + $Channel.ToLowerInvariant()) }
$source = (Resolve-Path $SourceDirectory).Path.TrimEnd('\')
$destination = Join-Path $env:LOCALAPPDATA ('Programs\Trames\' + $Channel.ToLowerInvariant())
if ($source -eq $destination -or $source.StartsWith($destination + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Source must be a separate build directory.' }
foreach ($file in @('trames.exe','Trames.WinUI.exe','Trames.WinUI.dll','trames_win_gpu.dll')) {
    if (-not (Test-Path (Join-Path $source $file))) { throw "Incomplete application bundle: $file" }
}
if ($Channel -eq 'Dev' -and ((Get-Content (Join-Path $source 'trames-channel') -Raw).Trim() -ne 'dev')) { throw 'Dev requires a channel-aware dev build.' }
# Stop the selected installation's guests and windows before replacing its files.
$cli = Join-Path $destination 'trames.exe'
if (Test-Path $cli) {
    $savedHome = $env:TRAMES_HOME
    try {
        $env:TRAMES_HOME = Join-Path $env:LOCALAPPDATA $(if ($Channel -eq 'Dev') { 'TramesDev' } else { 'Trames' })
        $snapshot = & $cli env list | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect the selected installation.' }
        foreach ($row in $snapshot.environments) {
            if ($row.running) { & $cli env stop $row.config.environment.uuid; if ($LASTEXITCODE -ne 0) { throw 'Cannot stop an environment before update.' } }
        }
    } finally { $env:TRAMES_HOME = $savedHome }
    Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($destination + '\', [StringComparison]::OrdinalIgnoreCase) } | ForEach-Object {
        $process = Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue
        if ($process) { $null = $process.CloseMainWindow(); if (-not $process.WaitForExit(3000)) { $process.Kill(); $process.WaitForExit() } }
    }
}
New-Item -ItemType Directory -Force $destination | Out-Null
& robocopy $source $destination /MIR /R:2 /W:1 /NFL /NDL /NJH /NJS /NP | Out-Null
if ($LASTEXITCODE -gt 7) { throw "Application copy failed: $LASTEXITCODE" }
# Robocopy success codes 1..7 must not escape as PowerShell script failures.
$global:LASTEXITCODE = 0
[IO.File]::WriteAllText((Join-Path $destination 'trames-channel'), $Channel.ToLowerInvariant() + "`n", [Text.UTF8Encoding]::new($false))
$metadata = $null
if (Test-Path (Join-Path $source 'trames-build.json')) { $metadata = Get-Content (Join-Path $source 'trames-build.json') -Raw | ConvertFrom-Json }
$hashes = [ordered]@{}
foreach ($file in @('trames.exe','Trames.WinUI.exe','Trames.WinUI.dll','trames_win_gpu.dll')) { $hashes[$file] = (Get-FileHash (Join-Path $destination $file) -Algorithm SHA256).Hash.ToLowerInvariant() }
$record = [ordered]@{ version=1; channel=$Channel.ToLowerInvariant(); installed_utc=[DateTime]::UtcNow.ToString('o'); source=$source; build=$metadata; sha256=$hashes }
$record | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $destination 'installation.json') -Encoding UTF8
$bin = Join-Path $env:LOCALAPPDATA 'Programs\Trames\bin'
New-Item -ItemType Directory -Force $bin | Out-Null
$alias = if ($Channel -eq 'Dev') { 'trames-dev.cmd' } else { 'trames.cmd' }
$data = if ($Channel -eq 'Dev') { 'TramesDev' } else { 'Trames' }
$command = "@echo off`r`nsetlocal`r`nset `"TRAMES_HOME=%LOCALAPPDATA%\$data`"`r`n`"%~dp0..\$($Channel.ToLowerInvariant())\trames.exe`" %*`r`nexit /b %ERRORLEVEL%`r`n"
[IO.File]::WriteAllText((Join-Path $bin $alias), $command, [Text.Encoding]::ASCII)
$userPath = [string][Environment]::GetEnvironmentVariable('Path','User')
if ($bin -notin @($userPath -split ';' | Where-Object { $_ })) {
    [Environment]::SetEnvironmentVariable('Path', (($userPath.TrimEnd(';') + ';' + $bin).TrimStart(';')), 'User')
}
$shell = New-Object -ComObject WScript.Shell
$programs = Join-Path ([Environment]::GetFolderPath('Programs')) 'Trames'
New-Item -ItemType Directory -Force $programs | Out-Null
foreach ($folder in @([Environment]::GetFolderPath('Desktop'),$programs)) {
    $shortcut = $shell.CreateShortcut((Join-Path $folder "Trames $Channel.lnk"))
    $shortcut.TargetPath = Join-Path $destination 'Trames.WinUI.exe'
    $shortcut.WorkingDirectory = $destination
    $shortcut.Description = if ($Channel -eq 'Dev') { 'Trames development build' } else { 'Trames stable build' }
    $shortcut.IconLocation = (Join-Path $destination 'Trames.WinUI.exe') + ',0'
    $shortcut.Save()
}
Write-Output "Installed $Channel`: $destination"
Write-Output "Data: $(Join-Path $env:LOCALAPPDATA $data)"
Write-Output "CLI: $(Join-Path $bin $alias)"
