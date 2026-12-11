param([string]$TargetDirectory='target')
$ErrorActionPreference='Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. (Join-Path $PSScriptRoot 'native-build-env.ps1')
& rustup run nightly-2026-10-16 cargo test --locked -p trames-windows --bin trames --target-dir $TargetDirectory
if ($LASTEXITCODE -ne 0) { throw 'Native console tests failed' }
$dev = Join-Path $env:LOCALAPPDATA 'Programs/Trames/dev'
if ((Get-Content (Join-Path $dev 'trames-channel') -Raw).Trim() -ne 'dev') { throw 'Install Dev before CLI acceptance' }
# Reuse build fixtures, but execute only the installed Dev backend and data policy.
& $env:TRAMES_PYTHON tests/cli_binary.py (Resolve-Path (Join-Path $dev 'trames.exe')).Path (Resolve-Path "$TargetDirectory/debug/build/trames-whpx").Path
if ($LASTEXITCODE -ne 0) { throw 'Native binary CLI acceptance failed' }
