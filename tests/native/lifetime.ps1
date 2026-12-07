# SPDX-License-Identifier: GPL-3.0-or-later
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
Add-Type @'
using System;using System.Runtime.InteropServices;
public static class TramesLifetime {
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] private static extern IntPtr FindWindow(string cls,string title);
 public static IntPtr Foot(){return FindWindow(null,"foot");}
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h,uint msg,IntPtr w,IntPtr l);
}
'@
$root=Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
$d=Join-Path $root 'target\winui-lifetime-validation'
New-Item -ItemType Directory -Force $d | Out-Null
Get-ChildItem $d -File | Remove-Item
$guiExe=Join-Path $root 'target\desktop\Trames.WinUI.exe'
$backend=Join-Path $root 'target\desktop\trames.exe'
function Find([string]$id){return $element.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$id))}
function Ready([string]$id){for($i=0;$i -lt 300;$i++){$b=Find $id;if($null -ne $b -and $b.Current.IsEnabled){return $b};Start-Sleep -Milliseconds 100};throw "Control unavailable: $id"}
function Invoke($b){([System.Windows.Automation.InvokePattern]$b.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)).Invoke()}
try {
 $previous=@(Get-Process 'Trames.WinUI' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
 (New-Object -ComObject Shell.Application).ShellExecute($guiExe,'',$root,'open',1)
 $gui=$null
 for($i=0;$i -lt 100;$i++){$gui=Get-Process 'Trames.WinUI' -ErrorAction SilentlyContinue | Where-Object {$_.Id -notin $previous -and $_.Path -eq $guiExe -and $_.MainWindowTitle -eq 'Trames'} | Select-Object -First 1;if($null -ne $gui){break};Start-Sleep -Milliseconds 100}
 if($null -eq $gui){throw 'No packaged native launcher'}
 $null=$gui.Handle;$handle=$gui.MainWindowHandle
 $element=[System.Windows.Automation.AutomationElement]::FromHandle($handle)
 Invoke (Ready 'StartEnvironment')
 $null=Ready 'StopEnvironment'
 Invoke (Ready 'OpenTerminal')
 $foot=[IntPtr]::Zero
 for($i=0;$i -lt 300;$i++){$foot=[TramesLifetime]::Foot();if($foot -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 100}
 if($foot -eq [IntPtr]::Zero){throw 'Terminal button did not create a native Wayland window'}
 $gui.CloseMainWindow() | Out-Null
 Start-Sleep -Milliseconds 1500
 if($gui.HasExited -or [TramesLifetime]::IsWindowVisible($handle)){throw 'Manager did not retain its hidden application transport'}
 if(-not [TramesLifetime]::IsWindowVisible($foot)){throw 'Wayland application closed with the manager window'}
 [TramesLifetime]::SendMessage($foot,0x10,[IntPtr]::Zero,[IntPtr]::Zero) | Out-Null
 if(-not $gui.WaitForExit(15000)){throw 'Hidden manager did not exit after the final application'}
 & $backend env stop alpine-native
 if($LASTEXITCODE -ne 0){throw 'Packaged backend stop failed'}
 'passed' | Set-Content "$d\probe.status"
} catch {$_ | Out-String | Set-Content "$d\probe.error";'failed' | Set-Content "$d\probe.status"}
finally {if($null -ne $gui -and -not $gui.HasExited){$gui.Kill()}}
