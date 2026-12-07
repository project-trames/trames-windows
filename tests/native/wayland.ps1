# SPDX-License-Identifier: GPL-3.0-or-later
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class TramesNativeProbe {
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] private static extern IntPtr FindWindow(string cls,string title);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] private static extern bool GetUserObjectInformation(IntPtr handle,int index,System.Text.StringBuilder text,uint length,out uint needed);
 public static string DesktopName(IntPtr desktop) {var text=new System.Text.StringBuilder(256);uint n;GetUserObjectInformation(desktop,2,text,512,out n);return text.ToString();}
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] private static extern int GetWindowText(IntPtr handle,System.Text.StringBuilder text,int length);
 public static string Title(IntPtr handle) {var text=new System.Text.StringBuilder(512);GetWindowText(handle,text,512);return text.ToString();}
 [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window,out uint pid);
 [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
 [DllImport("user32.dll")] private static extern bool AttachThreadInput(uint first,uint second,bool attach);
 public static uint Pid(IntPtr window) {uint pid;GetWindowThreadProcessId(window,out pid);return pid;}
 public static bool Activate(IntPtr window) {uint pid;var foreground=GetForegroundWindow();var thread=GetWindowThreadProcessId(foreground,out pid);var own=GetCurrentThreadId();var attached=AttachThreadInput(own,thread,true);try{return SetForegroundWindow(window);}finally{if(attached)AttachThreadInput(own,thread,false);}}
 public static IntPtr FindTitle(string title) { return FindWindow(null,title); }
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll",SetLastError=true)] public static extern IntPtr OpenInputDesktop(uint flags,bool inherit,uint access);
 [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr desktop);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h,ref Point p);
 [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
 [DllImport("user32.dll")] public static extern void mouse_event(uint flags,uint x,uint y,uint data,UIntPtr extra);
 [DllImport("user32.dll")] public static extern void keybd_event(byte key,byte scan,uint flags,UIntPtr extra);
 [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h,uint msg,IntPtr w,IntPtr l);
 [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h,IntPtr after,int x,int y,int width,int height,uint flags);
 [StructLayout(LayoutKind.Sequential)] public struct Point {public int X,Y;}
}
'@
$root=Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
$directory=Join-Path $root 'target\winui-wayland-validation'
New-Item -ItemType Directory -Force $directory | Out-Null
Remove-Item (Join-Path $directory 'probe.error'),(Join-Path $directory 'probe.status') -ErrorAction SilentlyContinue
$env:TRAMES_CAPTURE_DIR=$directory
$guiExe=Join-Path $root 'apps\Trames.WinUI\bin\x64\Release\net8.0-windows10.0.19041.0\win-x64\Trames.WinUI.exe'
$backend=Join-Path $root 'runtime\target\debug\trames.exe'
function Wait-Window([string] $title) {
 for($i=0;$i -lt 100;$i++) { $h=[TramesNativeProbe]::FindTitle($title); if($h -ne [IntPtr]::Zero){return $h}; Start-Sleep -Milliseconds 100 }
 throw "No native window: $title"
}
try {
 $gui=Start-Process $guiExe -ArgumentList @('--backend',$backend) -PassThru
 $gui.WaitForInputIdle(30000) | Out-Null
 Start-Sleep -Milliseconds 800
 $client=Start-Process $backend -ArgumentList @('env','exec','alpine-native','--','/usr/local/bin/trames-wayland-acceptance') -RedirectStandardOutput (Join-Path $directory 'client.log') -RedirectStandardError (Join-Path $directory 'client.error') -PassThru -WindowStyle Hidden
 $null=$client.Handle
 $h=Wait-Window 'Wayland 原生窗口 🚀'
 $presenter=[Diagnostics.Process]::GetProcessById([TramesNativeProbe]::Pid($h)); $null=$presenter.Handle
 Start-Sleep -Milliseconds 400
 $firstIcon=[TramesNativeProbe]::SendMessage($h,0x7f,[IntPtr]1,[IntPtr]::Zero)
 if($firstIcon -eq [IntPtr]::Zero){throw 'Wayland icon was not assigned to the native window'}
 $iconBitmap=[Drawing.Icon]::FromHandle($firstIcon).ToBitmap()
 $iconColor=$iconBitmap.GetPixel([int]($iconBitmap.Width/2),[int]($iconBitmap.Height/2));$iconBitmap.Dispose()
 if($iconColor.R -ne 32 -or $iconColor.G -ne 208 -or $iconColor.B -ne 96){throw "Native icon pixels differ from Wayland buffer: $iconColor"}
 [PSCustomObject]@{title='Wayland 原生窗口 🚀';icon_red=$iconColor.R;icon_green=$iconColor.G;icon_blue=$iconColor.B;gui_pid=$presenter.Id;hwnd=$h.ToInt64()} | ConvertTo-Json | Set-Content (Join-Path $directory 'native-inheritance.json')
 $foreground=[TramesNativeProbe]::Activate($h)
 $desktop=[TramesNativeProbe]::OpenInputDesktop(0,$false,1)
 [PSCustomObject]@{window=$h.ToInt64(); foreground_request=$foreground; foreground=[TramesNativeProbe]::GetForegroundWindow().ToInt64(); input_desktop=$desktop.ToInt64(); input_desktop_name=[TramesNativeProbe]::DesktopName($desktop); foreground_title=[TramesNativeProbe]::Title([TramesNativeProbe]::GetForegroundWindow()); desktop_error=[Runtime.InteropServices.Marshal]::GetLastWin32Error()} | ConvertTo-Json | Set-Content (Join-Path $directory 'input-desktop.json')
 if($desktop -ne [IntPtr]::Zero){[TramesNativeProbe]::CloseDesktop($desktop) | Out-Null}
 $point=[TramesNativeProbe+Point]::new();$point.X=140;$point.Y=120
 [TramesNativeProbe]::ClientToScreen($h,[ref]$point) | Out-Null
 if([TramesNativeProbe]::GetForegroundWindow() -ne $h){throw "Native test window could not become foreground; no input injected"}
 [TramesNativeProbe]::SetCursorPos($point.X,$point.Y) | Out-Null
 [TramesNativeProbe]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
 [TramesNativeProbe]::mouse_event(4,0,0,0,[UIntPtr]::Zero)
 $h=Wait-Window 'Wayland 点击通过 ✓'
 Start-Sleep -Milliseconds 400
 $nextIcon=[TramesNativeProbe]::SendMessage($h,0x7f,[IntPtr]1,[IntPtr]::Zero)
 if($nextIcon -eq [IntPtr]::Zero -or $nextIcon -eq $firstIcon){throw 'Native icon did not follow the new Wayland icon'}
 $iconBitmap=[Drawing.Icon]::FromHandle($nextIcon).ToBitmap();$iconColor=$iconBitmap.GetPixel([int]($iconBitmap.Width/2),[int]($iconBitmap.Height/2));$iconBitmap.Dispose()
 if($iconColor.R -ne 240 -or $iconColor.G -ne 128 -or $iconColor.B -ne 32){throw 'Updated native icon pixels differ from Wayland buffer'}
 [TramesNativeProbe]::keybd_event(65,30,0,[UIntPtr]::Zero)
 [TramesNativeProbe]::keybd_event(65,30,2,[UIntPtr]::Zero)
 $h=Wait-Window 'Wayland 键盘通过 A'
 [TramesNativeProbe]::SetWindowPos($h,[IntPtr]::Zero,0,0,500,400,6) | Out-Null
 Start-Sleep -Milliseconds 700
 $native=[System.Windows.Automation.AutomationElement]::FromHandle($h)
 [PSCustomObject]@{title=$native.Current.Name; class=$native.Current.ClassName; gui_pid=$presenter.Id; launcher_pid=$gui.Id; session=(Get-Process -Id $gui.Id).SessionId; original_icon=$firstIcon.ToInt64(); updated_icon=$nextIcon.ToInt64()} | ConvertTo-Json | Set-Content (Join-Path $directory 'native-window.json') -Encoding UTF8
 [TramesNativeProbe]::SendMessage($h,0x10,[IntPtr]::Zero,[IntPtr]::Zero) | Out-Null
 if(-not $client.WaitForExit(15000)){throw 'Guest did not exit after native close'}
 $client.Refresh()
 if($client.ExitCode -ne 0){throw "Guest command exited $($client.ExitCode)"}
 $log=Get-Content (Join-Path $directory 'client.log') -Raw
 foreach($message in @('PRESENTED','PASS POINTER_BUTTON','PASS EVDEV_KEY_A','PASS CLOSE_FROM_NATIVE')) {if(-not $log.Contains($message)){throw "Missing real guest event: $message"}}
 'passed' | Set-Content (Join-Path $directory 'probe.status')
} catch { $_ | Out-String | Set-Content (Join-Path $directory 'probe.error'); 'failed' | Set-Content (Join-Path $directory 'probe.status') }
finally { if($null -ne $presenter -and -not $presenter.HasExited){$presenter.Kill()}; if($null -ne $gui -and -not $gui.HasExited){ $gui.CloseMainWindow() | Out-Null; if(-not $gui.WaitForExit(3000)){$gui.Kill()} }; if($null -ne $client -and -not $client.HasExited){$client.Kill()} }
