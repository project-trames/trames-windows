# SPDX-License-Identifier: GPL-3.0-or-later
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
Add-Type -Path (Join-Path $PSScriptRoot 'ExplorerLaunch.cs')
Add-Type @'
using System;using System.Runtime.InteropServices;using System.Text;
public static class TramesChannelsProbe {
 public static IntPtr Foot(){return FindWindow(null,"Trames Wayland channel check");}
 public delegate bool Callback(IntPtr h,IntPtr l);
 [DllImport("user32.dll")] private static extern bool EnumWindows(Callback c,IntPtr l);
 [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
 public static object[] Windows() {
  var rows=new System.Collections.Generic.List<object>();
  EnumWindows(delegate(IntPtr h,IntPtr l){uint pid;GetWindowThreadProcessId(h,out pid);try {var p=System.Diagnostics.Process.GetProcessById((int)pid);if(p.ProcessName=="Trames.WinUI"){var t=new StringBuilder(512);GetWindowText(h,t,512);rows.Add(new {hwnd=h.ToInt64(),pid=pid,title=t.ToString(),visible=IsWindowVisible(h)});}}catch{} return true;},IntPtr.Zero);return rows.ToArray();
 }
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string cls,string title);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h,StringBuilder text,int count);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h,uint message,IntPtr w,IntPtr l);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern IntPtr SendMessageTimeout(IntPtr h,uint m,IntPtr w,string text,uint flags,uint ms,out IntPtr result);
}
'@
$root=Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
$output=Join-Path $root 'target\channels-setup\ui'
New-Item -ItemType Directory -Force $output | Out-Null
foreach($name in @('probe.status','probe.error','results.json')) { Remove-Item (Join-Path $output $name) -ErrorAction SilentlyContinue }
$dev=Join-Path $env:LOCALAPPDATA 'Programs\Trames\dev\trames.exe'
$env:TRAMES_HOME=$null
function Ready([string]$id) {
 for($i=0;$i -lt 300;$i++) {
  $button=$element.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$id))
  if($null -ne $button){return $button};Start-Sleep -Milliseconds 100
 }
 throw "UI control unavailable: $id"
}
try {
 # Acceptance resets dev directly, as authorized; no third deployment or registry.
 & $dev env stop alpine-native
 if($LASTEXITCODE -ne 0){throw 'Cannot reset installed dev resident'}
 $devGui=Join-Path $env:LOCALAPPDATA 'Programs\Trames\dev\Trames.WinUI.exe'
 Get-Process 'Trames.WinUI' -ErrorAction SilentlyContinue | Where-Object {$_.Path -eq $devGui} | ForEach-Object { $null=$_.CloseMainWindow();if(-not $_.WaitForExit(3000)){$_.Kill();$_.WaitForExit()} }
 # Retire only the previous build-directory manager; the two installed apps stay open.
 $old=Join-Path $root 'target\desktop\Trames.WinUI.exe'
 Get-Process 'Trames.WinUI' -ErrorAction SilentlyContinue | Where-Object {$_.Path -eq $old -and $_.MainWindowTitle -eq 'Trames'} | ForEach-Object { $null=$_.CloseMainWindow();if(-not $_.WaitForExit(5000)){throw 'Previous launcher did not close'} }
 foreach($channel in @('Stable','Dev')) {
  $existingPath=Join-Path $env:LOCALAPPDATA ('Programs\Trames\'+$channel.ToLowerInvariant()+'\Trames.WinUI.exe')
  if(Get-Process 'Trames.WinUI' -ErrorAction SilentlyContinue | Where-Object {$_.Path -eq $existingPath -and $_.MainWindowHandle -ne [IntPtr]::Zero}){continue}
  $script=Join-Path $root 'tests\native\channels-launch.ps1'
  $powershell=Join-Path $env:WINDIR 'System32\WindowsPowerShell\v1.0\powershell.exe'
  [TramesExplorerLaunch]::Start($powershell,('-NoProfile -ExecutionPolicy Bypass -File "'+$script+'" -Channel '+$channel),$root) | Out-Null
 }
 $records=@()
 foreach($channel in @('Stable','Dev')) {
  $exe=Join-Path $env:LOCALAPPDATA ('Programs\Trames\'+$channel.ToLowerInvariant()+'\Trames.WinUI.exe')
  $title=if($channel -eq 'Dev'){'Trames Dev'}else{'Trames'}
  $gui=$null
  for($i=0;$i -lt 300;$i++) {
   $gui=Get-Process 'Trames.WinUI' -ErrorAction SilentlyContinue | Where-Object {$_.Path -eq $exe -and $_.MainWindowTitle -eq $title} | Select-Object -First 1
   if($null -ne $gui){break};Start-Sleep -Milliseconds 100
  }
  if($null -eq $gui){throw "Installed $channel manager did not launch"}
  $element=[System.Windows.Automation.AutomationElement]::FromHandle($gui.MainWindowHandle)
  $status=Ready 'BackendStatus';$expected=if($channel -eq 'Dev'){'2 个环境'}else{'1 个环境'}
  for($i=0;$i -lt 300;$i++){if($status.Current.Name -eq $expected){break};Start-Sleep -Milliseconds 100}
  if($status.Current.Name -ne $expected){throw "$channel backend status: $($status.Current.Name)"}
  $records+=@{channel=$channel;pid=$gui.Id;session=$gui.SessionId;path=$gui.Path;title=$gui.MainWindowTitle;status=$status.Current.Name}
 }
 $client=Start-Process $dev -ArgumentList @('env','exec','alpine-native','--','/usr/bin/foot','--title','"Trames Wayland channel check"','--hold','/bin/echo','dev-native-window') -RedirectStandardOutput (Join-Path $output 'foot.stdout') -RedirectStandardError (Join-Path $output 'foot.stderr') -WindowStyle Hidden -PassThru
 $null=$client.Handle;$window=[IntPtr]::Zero
 for($i=0;$i -lt 600;$i++) { $window=[TramesChannelsProbe]::Foot();if($window -ne [IntPtr]::Zero){break};if($client.HasExited){throw 'foot exited before presenting'};Start-Sleep -Milliseconds 100 }
 [TramesChannelsProbe]::Windows() | ConvertTo-Json -Depth 3 | Set-Content (Join-Path $output 'native-windows.json') -Encoding UTF8
 if($window -eq [IntPtr]::Zero -or -not [TramesChannelsProbe]::IsWindowVisible($window)){throw 'Installed dev did not present a native Wayland window'}
 $caption=[Text.StringBuilder]::new(512);[TramesChannelsProbe]::GetWindowText($window,$caption,512) | Out-Null
 if($caption.ToString() -ne 'Trames Wayland channel check'){throw 'Guest title was changed by the channel'}
 [TramesChannelsProbe]::SendMessage($window,0x10,[IntPtr]::Zero,[IntPtr]::Zero) | Out-Null
 if(-not $client.WaitForExit(15000) -or $client.ExitCode -ne 0){throw 'Wayland close did not finish the installed dev exec'}
 & $dev env stop alpine-native
 if($LASTEXITCODE -ne 0){throw 'Installed dev stop failed'}
 # Ask Explorer to refresh the user PATH for subsequently opened terminals.
 $result=[IntPtr]::Zero;[TramesChannelsProbe]::SendMessageTimeout([IntPtr]0xffff,0x1a,[IntPtr]::Zero,'Environment',2,5000,[ref]$result) | Out-Null
 @{passed=$true;managers=$records;wayland_title=$caption.ToString();wayland_visible=$true;wayland_close_exit=$client.ExitCode} | ConvertTo-Json -Depth 5 | Set-Content (Join-Path $output 'results.json') -Encoding UTF8
 'passed' | Set-Content (Join-Path $output 'probe.status')
} catch {
 $_ | Out-String | Set-Content (Join-Path $output 'probe.error')
 'failed' | Set-Content (Join-Path $output 'probe.status')
} finally {
 if($null -ne $client -and -not $client.HasExited){$client.Kill()}
}
