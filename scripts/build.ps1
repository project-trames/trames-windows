param([switch]$Release, [switch]$Check, [switch]$Test)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. (Join-Path $PSScriptRoot 'native-build-env.ps1')
$toolchain = (Select-String -Path rust-toolchain.toml -Pattern 'channel = "([^"]+)"').Matches[0].Groups[1].Value
$arguments = @('run', $toolchain, 'cargo')
if ($Test) { $arguments += @('test', '--locked', '-p', 'trames-whpx', '--lib') }
elseif ($Check) { $arguments += @('clippy', '--workspace', '--all-targets', '--', '-D', 'warnings') }
else {
    $arguments += @('build', '--workspace', '--locked')
    if ($Release) { $arguments += '--release' }
}
& rustup @arguments
if ($LASTEXITCODE -ne 0) { throw "Cargo failed with exit code $LASTEXITCODE" }
