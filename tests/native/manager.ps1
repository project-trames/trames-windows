# SPDX-License-Identifier: GPL-3.0-or-later
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$root=Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
$directory=Join-Path $root 'target\winui-manager-validation'
New-Item -ItemType Directory -Force $directory | Out-Null
Get-ChildItem $directory -File | Remove-Item
$env:TRAMES_CAPTURE_DIR=$directory
$backend=Join-Path $root 'runtime\target\debug\trames.exe'
$guiExe=Join-Path $root 'apps\Trames.WinUI\bin\x64\Release\net8.0-windows10.0.19041.0\win-x64\Trames.WinUI.exe'
function Button([string] $id) { return $element.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$id)) }
function Wait-Enabled([string] $id) {
 for($i=0;$i -lt 300;$i++) { $b=Button $id;if($null -ne $b -and $b.Current.IsEnabled){return $b};if($gui.HasExited){throw 'Native launcher exited'};Start-Sleep -Milliseconds 100 }
 throw "Native control did not become enabled: $id"
}
function Invoke($button) { ([System.Windows.Automation.InvokePattern]$button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)).Invoke() }
try {
 # Exercise the ordinary Explorer launch context. Task Scheduler's own Job
 # explicitly refuses independent child processes and is not the desktop app.
 $beforeIds=@(Get-Process 'Trames.WinUI' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
 $shell=New-Object -ComObject Shell.Application
 $shell.ShellExecute($guiExe,('--backend "'+$backend+'"'),$root,'open',1)
 $gui=$null
 for($i=0;$i -lt 100;$i++) {
  $gui=Get-Process 'Trames.WinUI' -ErrorAction SilentlyContinue | Where-Object {$_.Id -notin $beforeIds -and $_.Path -eq $guiExe -and $_.MainWindowTitle -eq 'Trames'} | Select-Object -First 1
  if($null -ne $gui){break};Start-Sleep -Milliseconds 100
 }
 if($null -eq $gui){throw 'Desktop shell did not launch the native manager'}
 $null=$gui.Handle
 for($i=0;$i -lt 100;$i++){ $gui.Refresh();if($gui.MainWindowHandle -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 100 }
 $element=[System.Windows.Automation.AutomationElement]::FromHandle($gui.MainWindowHandle)
 Invoke (Wait-Enabled 'StartEnvironment')
 $null=Wait-Enabled 'StopEnvironment'
 $before=(& $backend _manager snapshot | ConvertFrom-Json).environments | Where-Object {$_.config.environment.name -eq 'alpine-native'}
 if(-not $before.running){throw 'Native start action did not start the environment'}
 Invoke (Wait-Enabled 'EnvironmentSettings')
 $cpu=$null
 for($i=0;$i -lt 50;$i++) { $cpu=Button 'resources.cpus';if($null -ne $cpu){break};Start-Sleep -Milliseconds 100 }
 if($null -eq $cpu){throw 'Original CPU field was not exposed by native settings'}
 $value=[System.Windows.Automation.ValuePattern]$cpu.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern)
 if($value.Current.Value -ne 'all'){throw "Unexpected CPU setting $($value.Current.Value)"}
 $cancel=$element.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty,'取消'))
 Invoke $cancel
 Invoke (Wait-Enabled 'StopEnvironment')
 $null=Wait-Enabled 'StartEnvironment'
 $after=(& $backend _manager snapshot | ConvertFrom-Json).environments | Where-Object {$_.config.environment.name -eq 'alpine-native'}
 if($after.running){throw 'Native stop action did not stop the environment'}
 $controls=@($element.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition) | ForEach-Object { [PSCustomObject]@{name=$_.Current.Name;id=$_.Current.AutomationId;enabled=$_.Current.IsEnabled;offscreen=$_.Current.IsOffscreen} })
 [PSCustomObject]@{pid=$gui.Id;session=(Get-Process -Id $gui.Id).SessionId;controls=$controls} | ConvertTo-Json -Depth 4 | Set-Content "$directory\native-manager.json" -Encoding UTF8
 Start-Sleep -Milliseconds 1000
 'passed' | Set-Content "$directory\probe.status"
} catch { $state=Button "BackendStatus"; if($null -ne $state){$state.Current.Name | Set-Content "$directory\backend-status.txt"}; $_ | Out-String | Set-Content "$directory\probe.error"; 'failed' | Set-Content "$directory\probe.status" }
finally {if($null -ne $gui -and -not $gui.HasExited){$gui.CloseMainWindow() | Out-Null;if(-not $gui.WaitForExit(3000)){$gui.Kill()}}}
