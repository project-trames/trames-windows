param([switch]$Release, [switch]$Check)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
if (-not $env:TRAMES_X86_CLANG) {
    $clang = Get-Command clang.exe -ErrorAction SilentlyContinue
    if ($clang) { $env:TRAMES_X86_CLANG = $clang.Source }
    else {
        $candidates = @(
            "$env:ProgramFiles\LLVM\bin\clang.exe",
            "$env:ProgramFiles\Microsoft Visual Studio\2022\*\VC\Tools\Llvm\x64\bin\clang.exe",
            "$env:LOCALAPPDATA\Android\Sdk\ndk\*\toolchains\llvm\prebuilt\windows-x86_64\bin\clang.exe"
        )
        $clang = Get-Item $candidates -ErrorAction SilentlyContinue | Sort-Object FullName -Descending | Select-Object -First 1
        if (-not $clang) { throw 'LLVM clang is required; set TRAMES_X86_CLANG to clang.exe.' }
        $env:TRAMES_X86_CLANG = $clang.FullName
    }
}
$toolchain = (Select-String -Path rust-toolchain.toml -Pattern 'channel = "([^"]+)"').Matches[0].Groups[1].Value
$arguments = @('run', $toolchain, 'cargo')
if ($Check) { $arguments += @('clippy', '--workspace', '--all-targets', '--', '-D', 'warnings') }
else {
    $arguments += @('build', '--workspace', '--locked')
    if ($Release) { $arguments += '--release' }
}
& rustup @arguments
if ($LASTEXITCODE -ne 0) { throw "Cargo failed with exit code $LASTEXITCODE" }
