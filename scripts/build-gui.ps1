param(
    [switch]$Release,
    [string]$TargetDirectory = 'runtime\target',
    [ValidateSet('Dev','Stable')][string]$Channel = 'Dev',
    [switch]$Install,
    [switch]$ReadProbe,
    [switch]$PromoteStable
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
if ($Channel -eq 'Stable' -and -not $PromoteStable) { throw 'Use -PromoteStable for an intentional stable build. Default builds use Dev.' }
. (Join-Path $PSScriptRoot 'native-build-env.ps1')
$toolchain = (Select-String -Path rust-toolchain.toml -Pattern 'channel = "([^"]+)"').Matches[0].Groups[1].Value
$arguments = @('run', $toolchain, 'cargo', 'build', '--locked', '--workspace', '--target-dir', $TargetDirectory)
if ($ReadProbe) {
    if ($Channel -ne 'Dev') { throw 'Read diagnostics require Dev.' }
    $arguments += @('--features', 'trames-vfs/read-probe')
}
$profile = 'debug'
if ($Release) { $arguments += '--release'; $profile = 'release' }
# Build all Release targets together so the monitor and product share the
# same dependency graph, feature selection and optimized artifacts.
if ($env:TRAMES_SESSION_IMAGES -and $Release) { $arguments += @('--lib','--bins','--example','session_desktop') }
& rustup @arguments
if ($LASTEXITCODE -ne 0) { throw 'Native backend build failed' }
& dotnet build apps/Trames.WinUI/Trames.WinUI.csproj -c Release -p:Platform=x64
if ($LASTEXITCODE -ne 0) { throw 'WinUI build failed' }
$destination = Join-Path $root ('target\' + $Channel.ToLowerInvariant())
New-Item -ItemType Directory -Force $destination | Out-Null
Copy-Item 'apps\Trames.WinUI\bin\x64\Release\net8.0-windows10.0.19041.0\win-x64\*' $destination -Recurse -Force
Copy-Item (Join-Path $TargetDirectory "$profile\trames.exe") (Join-Path $destination 'trames.exe') -Force
Copy-Item (Join-Path $TargetDirectory "$profile\trames_win_gpu.dll") $destination -Force
if (Test-Path 'LICENSE') { Copy-Item 'LICENSE' (Join-Path $destination 'LICENSE.txt') -Force }
if (Test-Path 'runtime\THIRD_PARTY_NOTICES.txt') { Copy-Item 'runtime\THIRD_PARTY_NOTICES.txt' (Join-Path $destination 'THIRD_PARTY_NOTICES.txt') -Force }
$kernelDir = Join-Path $destination 'kernel'
if (Test-Path -LiteralPath $kernelDir) {
    Get-ChildItem -LiteralPath $kernelDir -File | Where-Object {
        $_.Name -eq 'trames-monitor.exe' -or $_.Name -match '^session-[0-9]+-[0-9]+\.ram$'
    } | Remove-Item -Force
}
if ($env:TRAMES_SESSION_IMAGES) {
    if (!$Release) {
        & rustup run $toolchain cargo build --locked --release --target-dir $TargetDirectory --workspace --example session_desktop
        if ($LASTEXITCODE -ne 0) { throw 'Session desktop adapter build failed' }
    }
    $library = Join-Path $TargetDirectory 'release\examples\session_desktop.lib'
    & '.\runtime\scripts\build-session-whpx.ps1' -DesktopLibrary $library -Images $env:TRAMES_SESSION_IMAGES -Destination $kernelDir -TargetDirectory $TargetDirectory
}
if (Test-Path 'guest\amd64') { Copy-Item 'guest' $destination -Recurse -Force }
[IO.File]::WriteAllText((Join-Path $destination 'trames-channel'), $Channel.ToLowerInvariant() + "`n", [Text.UTF8Encoding]::new($false))
if ($env:TRAMES_GUEST_AUDIO_DIR) {
    python.exe runtime/scripts/stage-audio-guest.py amd64 $env:TRAMES_GUEST_AUDIO_DIR (Join-Path $destination 'guest')
    if ($LASTEXITCODE) { throw 'Guest audio packaging failed' }
}
$metadata = [ordered]@{ version=1; channel_protocol=1; channel=$Channel.ToLowerInvariant(); product_revision=(& git rev-parse HEAD); runtime_revision=(& git -C runtime rev-parse HEAD); dirty=[bool](& git status --porcelain); built_utc=[DateTime]::UtcNow.ToString('o') }
$metadata | ConvertTo-Json | Set-Content (Join-Path $destination 'trames-build.json') -Encoding UTF8
if ($Install) { & (Join-Path $PSScriptRoot 'install.ps1') -Channel $Channel -SourceDirectory $destination -PromoteStable:$PromoteStable }
Write-Output "Desktop build ($Channel): $destination\Trames.WinUI.exe"
