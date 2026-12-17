param(
    [switch]$Release,
    [string]$TargetDirectory = 'runtime\target',
    [ValidateSet('Dev','Stable')][string]$Channel = 'Dev',
    [switch]$Install,
    [switch]$PromoteStable
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
if ($Channel -eq 'Stable' -and -not $PromoteStable) { throw 'Use -PromoteStable for an intentional stable build. Default builds use Dev.' }
. (Join-Path $PSScriptRoot 'native-build-env.ps1')
$toolchain = (Select-String -Path rust-toolchain.toml -Pattern 'channel = "([^"]+)"').Matches[0].Groups[1].Value
$arguments = @('run', $toolchain, 'cargo', 'build', '--locked', '--workspace', '--target-dir', $TargetDirectory)
$profile = 'debug'
if ($Release) { $arguments += '--release'; $profile = 'release' }
& rustup @arguments
if ($LASTEXITCODE -ne 0) { throw 'Native backend build failed' }
& dotnet build apps/Trames.WinUI/Trames.WinUI.csproj -c Release -p:Platform=x64
if ($LASTEXITCODE -ne 0) { throw 'WinUI build failed' }
$destination = Join-Path $root ('target\' + $Channel.ToLowerInvariant())
New-Item -ItemType Directory -Force $destination | Out-Null
Copy-Item 'apps\Trames.WinUI\bin\x64\Release\net8.0-windows10.0.19041.0\win-x64\*' $destination -Recurse -Force
Copy-Item (Join-Path $TargetDirectory "$profile\trames.exe") (Join-Path $destination 'trames.exe') -Force
Copy-Item (Join-Path $TargetDirectory "$profile\trames_win_gpu.dll") $destination -Force
$kernelDir = Join-Path $destination 'kernel'
if ($env:TRAMES_SESSION_IMAGES -and $Channel -ne 'Dev') { throw 'Guest command images are currently for Dev builds only' }
if (Test-Path -LiteralPath $kernelDir) {
    Get-ChildItem -LiteralPath $kernelDir -File | Where-Object {
        $_.Name -eq 'trames-monitor.exe' -or $_.Name -match '^session-[0-9]+-[0-9]+\.ram$'
    } | Remove-Item -Force
}
if ($env:TRAMES_SESSION_IMAGES) {
    & '.\runtime\scripts\build-session-whpx.ps1' -Images $env:TRAMES_SESSION_IMAGES -Destination $kernelDir -TargetDirectory $TargetDirectory
}
if (Test-Path 'guest\amd64') { Copy-Item 'guest' $destination -Recurse -Force }
[IO.File]::WriteAllText((Join-Path $destination 'trames-channel'), $Channel.ToLowerInvariant() + "`n", [Text.UTF8Encoding]::new($false))
$metadata = [ordered]@{ version=1; channel_protocol=1; channel=$Channel.ToLowerInvariant(); product_revision=(& git rev-parse HEAD); runtime_revision=(& git -C runtime rev-parse HEAD); dirty=[bool](& git status --porcelain); built_utc=[DateTime]::UtcNow.ToString('o') }
$metadata | ConvertTo-Json | Set-Content (Join-Path $destination 'trames-build.json') -Encoding UTF8
if ($Install) { & (Join-Path $PSScriptRoot 'install.ps1') -Channel $Channel -SourceDirectory $destination -PromoteStable:$PromoteStable }
Write-Output "Desktop build ($Channel): $destination\Trames.WinUI.exe"
