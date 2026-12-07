$ErrorActionPreference='Stop'
$root=Join-Path $HOME 'source/repos/trames-windows'
Set-Location $root
$case=Get-Content target/gpu-ui-case.json -Raw | ConvertFrom-Json
$directory=Join-Path $root ('target/gpu-matrix/'+$case.name)
New-Item -ItemType Directory -Force $directory | Out-Null
$env:TRAMES_GPU_CAPTURE_DIR=$directory
$env:TRAMES_GUEST_ASSETS=Join-Path $root 'guest'
if($case.mode -eq 'fallback'){$env:TRAMES_VULKAN_LIBRARY=Join-Path $root 'target/no-such-vulkan.dll';$env:TRAMES_CAPTURE_DIR=$directory}
$guiExe=Join-Path $root 'target/desktop/Trames.WinUI.exe'
$backend=Join-Path $root 'runtime/target/debug/trames.exe'
Add-Type @'
using System;using System.Runtime.InteropServices;public static class GPUWindow {
 [DllImport("user32.dll",CharSet=CharSet.Unicode)]private static extern IntPtr FindWindow(string cls,string title);
 public static IntPtr Find(string title){return FindWindow(null,title);}
 [DllImport("user32.dll")]public static extern bool SetWindowPos(IntPtr h,IntPtr after,int x,int y,int width,int height,uint flags);
 [DllImport("user32.dll")]public static extern IntPtr SendMessage(IntPtr h,uint msg,IntPtr w,IntPtr l);
}
'@
$gui=$null;$client=$null
try {
 $rows=(& $backend env list|ConvertFrom-Json).environments
 $control=($rows|Where-Object {$_.config.environment.name -eq 'alpine-native'}).control
 $gui=Start-Process $guiExe -ArgumentList @('--presenter',$control) -PassThru;$null=$gui.Handle
 Start-Sleep -Milliseconds 500
 $command=if($case.mode -eq 'mixed'){@('/tmp/trames-gpu-mixed')}elseif($case.mode -in @('shm','fallback')){@('/usr/local/bin/trames-wayland-acceptance')}else{@('/usr/bin/vkcube','--wsi','wayland','--width','320','--height','240','--c','160')}
 $client=Start-Process $backend -ArgumentList (@('env','exec','alpine-native','--')+$command) -RedirectStandardOutput (Join-Path $directory 'client.stdout') -RedirectStandardError (Join-Path $directory 'client.stderr') -PassThru -WindowStyle Hidden;$null=$client.Handle
 [PSCustomObject]@{presenter=$gui.Id;client=$client.Id;session=$gui.SessionId} | ConvertTo-Json | Set-Content (Join-Path $directory 'processes.json')
 if($case.mode -in @('shm','fallback')) {
  $h=[IntPtr]::Zero
  for($i=0;$i -lt 100;$i++) {$h=[GPUWindow]::Find('Wayland 原生窗口 🚀');if($h -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 100}
  if($h -eq [IntPtr]::Zero){throw 'No SHM test window'}
  Start-Sleep -Milliseconds 600
  $icon=[GPUWindow]::SendMessage($h,0x7f,[IntPtr]1,[IntPtr]::Zero)
  if($icon -eq [IntPtr]::Zero){throw 'Wayland HICON was lost during GPU composition'}
  [GPUWindow]::SetWindowPos($h,[IntPtr]::Zero,0,0,500,400,6) | Out-Null
  Start-Sleep -Milliseconds 500
  [GPUWindow]::SendMessage($h,0x10,[IntPtr]::Zero,[IntPtr]::Zero) | Out-Null
 }
 if(-not $client.WaitForExit(90000)){throw 'GPU workload did not finish in 90 seconds'};$client.Refresh()
 if($client.ExitCode -ne 0){throw "GPU workload exited $($client.ExitCode)"}
 [PSCustomObject]@{exit=$client.ExitCode;presenter_exited=$gui.HasExited;captures=@(Get-ChildItem $directory -Filter 'gpu-*.json'|ForEach-Object {Get-Content $_.FullName -Raw|ConvertFrom-Json})} | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $directory 'result.json')
 'passed'|Set-Content (Join-Path $directory 'probe.status')
} catch {$_|Out-String|Set-Content (Join-Path $directory 'probe.error');'failed'|Set-Content (Join-Path $directory 'probe.status')}
finally {if($gui -and -not $gui.HasExited){Stop-Process -Id $gui.Id -Force}}
