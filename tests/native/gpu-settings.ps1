$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$root=Join-Path $HOME 'source/repos/trames-windows'
$directory=Join-Path $root 'target/gpu-settings-validation';New-Item -ItemType Directory -Force $directory|Out-Null
$gui=$null
function Find-Id([string]$id){$element.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$id))}
function Invoke($item){([System.Windows.Automation.InvokePattern]$item.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)).Invoke()}
try {
 $gui=Start-Process (Join-Path $root 'target/desktop/Trames.WinUI.exe') -PassThru;$null=$gui.Handle
 for($i=0;$i -lt 100;$i++){$gui.Refresh();if($gui.MainWindowHandle -ne [IntPtr]::Zero){break};Start-Sleep -Milliseconds 100}
 $element=[System.Windows.Automation.AutomationElement]::FromHandle($gui.MainWindowHandle)
 for($i=0;$i -lt 100;$i++){$settings=Find-Id 'EnvironmentSettings';if($settings -and $settings.Current.IsEnabled){break};Start-Sleep -Milliseconds 100}
 Invoke $settings
 for($i=0;$i -lt 50;$i++){$gpu=Find-Id 'components.vulkan';if($gpu){break};Start-Sleep -Milliseconds 100}
 if(-not $gpu){throw 'No native GPU selector'}
 $selection=([System.Windows.Automation.SelectionPattern]$gpu.GetCurrentPattern([System.Windows.Automation.SelectionPattern]::Pattern)).Current.GetSelection()
 [PSCustomObject]@{pid=$gui.Id;id=$gpu.Current.AutomationId;name=$gpu.Current.Name;type=$gpu.Current.ControlType.ProgrammaticName;selected=@($selection|ForEach-Object{$_.Current.Name})} | ConvertTo-Json -Depth 4 | Set-Content "$directory/result.json" -Encoding UTF8
 if($selection[0].Current.Name -ne '自动'){throw 'GPU selector did not retain the auto setting'}
 'passed'|Set-Content "$directory/probe.status"
} catch {$_|Out-String|Set-Content "$directory/probe.error";'failed'|Set-Content "$directory/probe.status"}
finally {if($gui -and -not $gui.HasExited){$gui.CloseMainWindow()|Out-Null;if(-not $gui.WaitForExit(3000)){Stop-Process -Id $gui.Id -Force}}}
