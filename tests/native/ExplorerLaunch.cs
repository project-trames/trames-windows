// SPDX-License-Identifier: GPL-3.0-or-later
// Test transport only: inherit the actual desktop Explorer's job, instead of
// Task Scheduler's restricted test job. No change to the product spawn path.
// https://devblogs.microsoft.com/oldnewthing/20190425-00/?p=102443
using System;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
public static class TramesExplorerLaunch
{
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
    private struct Startup {
        public int cb; public string reserved, desktop, title;
        public int x,y,width,height,xChars,yChars,fill,flags;
        public short show,reservedBytes; public IntPtr bytes,input,output,error;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct Extended { public Startup startup; public IntPtr attributes; }
    [StructLayout(LayoutKind.Sequential)]
    private struct Information { public IntPtr process,thread; public int pid,tid; }
    [DllImport("kernel32.dll",SetLastError=true)] private static extern IntPtr OpenProcess(uint access,bool inherit,int pid);
    [DllImport("kernel32.dll",SetLastError=true)] private static extern bool InitializeProcThreadAttributeList(IntPtr list,int count,int flags,ref IntPtr size);
    [DllImport("kernel32.dll",SetLastError=true)] private static extern bool UpdateProcThreadAttribute(IntPtr list,uint flags,IntPtr attribute,IntPtr value,IntPtr size,IntPtr previous,IntPtr returned);
    [DllImport("kernel32.dll")] private static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr handle);
    [DllImport("kernel32.dll",SetLastError=true,CharSet=CharSet.Unicode)]
    private static extern bool CreateProcess(string application,StringBuilder command,IntPtr processAttributes,IntPtr threadAttributes,bool inherit,uint flags,IntPtr environment,string directory,ref Extended startup,out Information process);
    public static int Start(string application,string arguments,string directory)
    {
        int session=Process.GetCurrentProcess().SessionId; Process explorer=null;
        foreach(Process candidate in Process.GetProcessesByName("explorer")) {
            if(candidate.SessionId==session){explorer=candidate;break;}candidate.Dispose();
        }
        if(explorer==null)throw new InvalidOperationException("No desktop Explorer in this session");
        IntPtr parent=OpenProcess(0x80,false,explorer.Id);explorer.Dispose();
        if(parent==IntPtr.Zero)throw new Win32Exception(Marshal.GetLastWin32Error());
        IntPtr size=IntPtr.Zero,list=IntPtr.Zero,value=IntPtr.Zero; bool initialized=false;
        try {
            InitializeProcThreadAttributeList(IntPtr.Zero,1,0,ref size);list=Marshal.AllocHGlobal(size);
            if(!InitializeProcThreadAttributeList(list,1,0,ref size))throw new Win32Exception(Marshal.GetLastWin32Error());
            initialized=true;value=Marshal.AllocHGlobal(IntPtr.Size);Marshal.WriteIntPtr(value,parent);
            if(!UpdateProcThreadAttribute(list,0,(IntPtr)0x20000,value,(IntPtr)IntPtr.Size,IntPtr.Zero,IntPtr.Zero))throw new Win32Exception(Marshal.GetLastWin32Error());
            Extended startup=new Extended();startup.startup.cb=Marshal.SizeOf(typeof(Extended));startup.attributes=list;
            Information process;
            if(!CreateProcess(application,new StringBuilder("\""+application+"\" "+arguments),IntPtr.Zero,IntPtr.Zero,false,0x80000|0x8000000,IntPtr.Zero,directory,ref startup,out process))throw new Win32Exception(Marshal.GetLastWin32Error());
            CloseHandle(process.thread);CloseHandle(process.process);return process.pid;
        } finally {
            if(initialized)DeleteProcThreadAttributeList(list);
            if(list!=IntPtr.Zero)Marshal.FreeHGlobal(list);if(value!=IntPtr.Zero)Marshal.FreeHGlobal(value);CloseHandle(parent);
        }
    }
}
