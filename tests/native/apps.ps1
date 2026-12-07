# SPDX-License-Identifier: GPL-3.0-or-later
$ErrorActionPreference='Stop'
$root=Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
$directory=Join-Path $root 'target\winui-apps-validation'
New-Item -ItemType Directory -Force $directory | Out-Null
Get-ChildItem $directory -File | Remove-Item
$env:TRAMES_CAPTURE_DIR=$directory
$backend=Join-Path $root 'runtime\target\debug\trames.exe'
$guiExe=Join-Path $root 'apps\Trames.WinUI\bin\x64\Release\net8.0-windows10.0.19041.0\win-x64\Trames.WinUI.exe'
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class TramesAppProbe {
 [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr handle);
 [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr handle,uint msg,IntPtr w,IntPtr l);
}
'@
try {
 $snapshot=(& $backend _manager snapshot | ConvertFrom-Json)
 $row=$snapshot.environments | Where-Object {$_.config.environment.name -eq 'alpine-native'}
 if(-not $row.running){throw 'Own test environment is not running'}
 $presenter=Start-Process $guiExe -ArgumentList @('--presenter',$row.control) -PassThru
 $presenter.WaitForInputIdle(30000) | Out-Null
 foreach($app in @('foot','gtk3-demo')) {
  Get-ChildItem $directory -Filter 'window-*.json' | Remove-Item
  $arguments=@('env','exec','alpine-native','--',"/usr/bin/$app")
  if($app -eq 'foot'){$arguments+=@('--hold','/bin/echo','TRAMES_NATIVE_TERMINAL')}
  $client=Start-Process $backend -ArgumentList $arguments -RedirectStandardOutput "$directory\$app.log" -RedirectStandardError "$directory\$app.error" -WindowStyle Hidden -PassThru
  $null=$client.Handle
  $window=$null
  for($i=0;$i -lt 600;$i++) {
   $files=@(Get-ChildItem $directory -Filter 'window-*.json')
   if($files.Count -gt 0) { try { $window=Get-Content $files[0].FullName -Raw | ConvertFrom-Json } catch {}; if($null -ne $window){break} }
   if($client.HasExited){throw "$app exited before presenting: $(Get-Content $directory\$app.error -Raw)"}
   if($presenter.HasExited){throw 'Native presenter exited before application window'}
   Start-Sleep -Milliseconds 100
  }
  if($null -eq $window){throw "$app did not create a native window in 60 seconds"}
  if(-not [TramesAppProbe]::IsWindow([IntPtr]$window.hwnd)){throw "$app has no actual HWND"}
  Copy-Item "$directory\composed-window-$($window.window).png" "$directory\$app-composed.png" -Force
  Copy-Item "$directory\window-$($window.window).json" "$directory\$app-window.json" -Force
  Start-Sleep -Milliseconds 2000
  $native=@(Get-ChildItem $directory -Filter "window-$($window.window)-stage-*.png")
  if($native.Count -gt 0){Copy-Item $native[0].FullName "$directory\$app-native.png" -Force}
  [TramesAppProbe]::SendMessage([IntPtr]$window.hwnd,0x10,[IntPtr]::Zero,[IntPtr]::Zero) | Out-Null
  if(-not $client.WaitForExit(20000)){throw "$app did not exit after native close"}
  $client.Refresh()
  if($client.ExitCode -ne 0){throw "$app exited with status $($client.ExitCode): $(Get-Content $directory\$app.error -Raw)"}
 }
 $presenter.Kill(); $presenter.WaitForExit(); Start-Sleep -Milliseconds 200
 $launcher=Start-Process $guiExe -ArgumentList @('--backend',$backend) -PassThru
 $launcher.WaitForInputIdle(30000) | Out-Null
 Start-Sleep -Milliseconds 1500
 'passed' | Set-Content "$directory\probe.status"
} catch { $_ | Out-String | Set-Content "$directory\probe.error"; 'failed' | Set-Content "$directory\probe.status" }
finally {
 if($null -ne $client -and -not $client.HasExited){$client.Kill()}
 if($null -ne $presenter -and -not $presenter.HasExited){$presenter.Kill()}
 if($null -ne $launcher -and -not $launcher.HasExited){$launcher.CloseMainWindow() | Out-Null; if(-not $launcher.WaitForExit(3000)){$launcher.Kill()}}
}
