param([int]$Repetitions = 3, [int]$TimeoutSeconds = 30, [switch]$Release)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$profile = if ($Release) { 'release' } else { 'debug' }
$exe = (Resolve-Path "target\$profile\trames.exe").Path
$results = @()
New-Item -ItemType Directory -Force target\whpx-validation | Out-Null
function Invoke-Bounded([string]$Argument, [int]$Index) {
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $exe
    $start.Arguments = $Argument
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = $start
    $timer = [Diagnostics.Stopwatch]::StartNew()
    if (-not $process.Start()) { throw 'Cannot start Trames' }
    $out = $process.StandardOutput.ReadToEndAsync()
    $err = $process.StandardError.ReadToEndAsync()
    if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
        $process.Kill()
        $process.WaitForExit()
        throw "$Argument timed out after $TimeoutSeconds seconds"
    }
    $stdout = $out.GetAwaiter().GetResult()
    $stderr = $err.GetAwaiter().GetResult()
    $code = $process.ExitCode
    $timer.Stop()
    $process.Dispose()
    $stdout | Set-Content "target\whpx-validation\$Argument-$Index.stdout.log"
    $stderr | Set-Content "target\whpx-validation\$Argument-$Index.stderr.log"
    Write-Host $stdout
    if ($stderr) { Write-Host $stderr }
    if ($code -ne 0) { throw "$Argument exited with code $code" }
    [PSCustomObject]@{ command=$Argument; repetition=$Index; exit_code=$code; elapsed_ms=$timer.ElapsedMilliseconds; stdout=$stdout; stderr=$stderr }
}
$results += Invoke-Bounded 'doctor' 0
for ($i = 1; $i -le $Repetitions; $i++) { $results += Invoke-Bounded 'smoke' $i }
[PSCustomObject]@{
    utc=[DateTime]::UtcNow.ToString('o')
    os=(Get-CimInstance Win32_OperatingSystem).Version
    cpu=(Get-CimInstance Win32_Processor).Name
    hypervisor_present=(Get-CimInstance Win32_ComputerSystem).HypervisorPresent
    executable_sha256=(Get-FileHash $exe -Algorithm SHA256).Hash
    results=$results
} | ConvertTo-Json -Depth 6 | Set-Content target\whpx-validation\results.json
