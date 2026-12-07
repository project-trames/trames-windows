param([switch]$Release, [string]$TargetDirectory = 'target')
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
. (Join-Path $PSScriptRoot 'native-build-env.ps1')
$toolchain = (Select-String -Path rust-toolchain.toml -Pattern 'channel = "([^"]+)"').Matches[0].Groups[1].Value
$arguments = @('run', $toolchain, 'cargo', 'build', '--locked', '--workspace', '--target-dir', $TargetDirectory)
$profile = 'debug'
if ($Release) { $arguments += '--release'; $profile = 'release' }
& rustup @arguments
if ($LASTEXITCODE -ne 0) { throw 'Native backend build failed' }
& dotnet build apps/Trames.WinUI/Trames.WinUI.csproj -c Release -p:Platform=x64
if ($LASTEXITCODE -ne 0) { throw 'WinUI build failed' }
$destination = Join-Path $root 'target\desktop'
New-Item -ItemType Directory -Force $destination | Out-Null
Copy-Item 'apps\Trames.WinUI\bin\x64\Release\net8.0-windows10.0.19041.0\win-x64\*' $destination -Recurse -Force
Copy-Item (Join-Path $TargetDirectory "$profile\trames.exe") (Join-Path $destination 'trames.exe') -Force
Copy-Item (Join-Path $TargetDirectory "$profile\trames_win_gpu.dll") $destination -Force
if (Test-Path 'guest\amd64') { Copy-Item 'guest' $destination -Recurse -Force }
Write-Output "Desktop application: $destination\Trames.WinUI.exe"
