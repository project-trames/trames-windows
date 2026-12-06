param([string]$TargetDirectory='target')
$ErrorActionPreference='Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. (Join-Path $PSScriptRoot 'native-build-env.ps1')
& rustup run nightly-2026-10-16 cargo test --locked -p trames-windows --bin trames --target-dir $TargetDirectory
if ($LASTEXITCODE -ne 0) { throw 'Native console tests failed' }
& rustup run nightly-2026-10-16 cargo build --locked -p trames-windows --target-dir $TargetDirectory
if ($LASTEXITCODE -ne 0) { throw 'CLI build failed' }
& $env:TRAMES_PYTHON tests/cli_binary.py (Resolve-Path "$TargetDirectory/debug/trames.exe").Path (Resolve-Path "$TargetDirectory/debug/build/trames-whpx").Path
if ($LASTEXITCODE -ne 0) { throw 'Native binary CLI acceptance failed' }
