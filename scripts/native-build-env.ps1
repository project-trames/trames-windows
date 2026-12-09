# Native Rust/C build prerequisites; changes only this PowerShell process.
$ErrorActionPreference = 'Stop'
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$developer = if (Test-Path $vswhere) {
    & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find Common7\Tools\VsDevCmd.bat | Select-Object -First 1
}
if (-not $developer) { throw 'Visual Studio C++ x64 build tools and Windows SDK are required.' }
# build-gui can be called by an already initialized native validation shell.
# VsDevCmd appends INCLUDE/LIB on each call, changing CFLAGS and forcing all C
# dependencies to rebuild. Reuse its existing x64-host/x64-target environment.
if (-not $env:VSCMD_VER -or $env:VSCMD_ARG_TGT_ARCH -ne 'x64' -or $env:VSCMD_ARG_HOST_ARCH -ne 'x64') {
    $environment = & cmd.exe /d /s /c "`"$developer`" -arch=x64 -host_arch=x64 >nul && set"
    if ($LASTEXITCODE -ne 0) { throw 'Visual Studio environment setup failed.' }
    foreach ($line in $environment) {
        if ($line -match '^([^=]+)=(.*)$') {
            [Environment]::SetEnvironmentVariable($matches[1], $matches[2], 'Process')
        }
    }
}
if (-not $env:TRAMES_X86_CLANG) {
    $command = Get-Command clang.exe -ErrorAction SilentlyContinue
    if ($command) { $env:TRAMES_X86_CLANG = $command.Source }
    else {
        $candidates = @(
            "$env:ProgramFiles\LLVM\bin\clang.exe",
            "$env:ProgramFiles\Microsoft Visual Studio\2022\*\VC\Tools\Llvm\x64\bin\clang.exe",
            "$env:LOCALAPPDATA\Android\Sdk\ndk\*\toolchains\llvm\prebuilt\windows-x86_64\bin\clang.exe"
        )
        $compiler = Get-Item $candidates -ErrorAction SilentlyContinue | Sort-Object FullName -Descending | Select-Object -First 1
        if (-not $compiler) { throw 'LLVM clang is required; set TRAMES_X86_CLANG to clang.exe.' }
        $env:TRAMES_X86_CLANG = $compiler.FullName
    }
}
$compilerDirectory = Split-Path $env:TRAMES_X86_CLANG -Parent
$env:CC_x86_64_pc_windows_msvc = $env:TRAMES_X86_CLANG
$env:AR_x86_64_pc_windows_msvc = Join-Path $compilerDirectory 'llvm-ar.exe'
$env:CC_SHELL_ESCAPED_FLAGS = '1'
# Keep Clang intrinsic headers ahead of MSVC declarations. Forward slashes and
# quoted arguments preserve SDK paths containing spaces in cc/OpenSSL builds.
$env:CFLAGS_x86_64_pc_windows_msvc = ($env:INCLUDE.Split(';') | Where-Object { $_ } | ForEach-Object { '-idirafter "' + $_.Replace('\', '/') + '"' }) -join ' '
$portable = Join-Path $HOME 'source\tools'
$portablePerl = Join-Path $portable 'perl\perl\bin'
if ((Test-Path (Join-Path $portablePerl 'perl.exe')) -and $env:PATH.Split(';') -notcontains $portablePerl) {
    $env:PATH = $portablePerl + ';' + $env:PATH
}
$perl = Get-Command perl.exe -ErrorAction SilentlyContinue
if (-not $perl) { throw 'Native Perl with core modules is required to build vendored OpenSSL.' }
& $perl.Source -MFile::Copy -MFindBin -e 'exit 0'
if ($LASTEXITCODE -ne 0) { throw 'Perl core modules are missing; use native Strawberry Perl.' }
if (-not $env:TRAMES_PYTHON) {
    $portablePython = Join-Path $portable 'python\python.exe'
    if (Test-Path $portablePython) { $env:TRAMES_PYTHON = $portablePython }
    else {
        $python = Get-Command python.exe -ErrorAction SilentlyContinue
        if (-not $python) { throw 'Python 3 is required; set TRAMES_PYTHON to python.exe.' }
        $env:TRAMES_PYTHON = $python.Source
    }
}
& $env:TRAMES_PYTHON -c 'import sys; assert sys.version_info.major == 3'
if ($LASTEXITCODE -ne 0) { throw 'TRAMES_PYTHON must run Python 3.' }
