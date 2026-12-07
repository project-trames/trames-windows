// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.Win32.SafeHandles;
using System.ComponentModel;
using System.Runtime.InteropServices;
namespace Trames.WinUI;
internal sealed class SharedPixels : IDisposable
{
    private readonly SafeFileHandle file;
    private readonly SafeFileHandle section;
    private IntPtr view;
    internal IntPtr Address { get; }
    private static readonly uint granule = AllocationGranule();
    internal SharedPixels(SceneFile capability, ScenePixels pixels)
    {
        if (pixels.Width <= 0 || pixels.Height <= 0 || pixels.Width > 8192 || pixels.Height > 8192 ||
            pixels.Stride < checked(pixels.Width * 4) || pixels.Length != checked((ulong)pixels.Stride * (ulong)(pixels.Height - 1) + (ulong)pixels.Width * 4) || pixels.Length > 256UL * 1024 * 1024)
            throw new InvalidDataException("Invalid Wayland buffer geometry.");
        // Runtime owns the transferred slot. Only this independent duplicate is
        // closed here; frame ack lets Runtime retire its slot without reuse races.
        if (!DuplicateHandle(GetCurrentProcess(), unchecked((IntPtr)(nint)(nuint)capability.Handle), GetCurrentProcess(), out file, 0, false, 2)) throw new Win32Exception(Marshal.GetLastWin32Error());
        try
        {
            // Disconnect may retire the sender-owned slot while this frame is
            // queued. Validate the independent duplicate before using any bytes;
            // a recycled numeric slot can never substitute another native file.
            if (!GetFileInformationByHandleEx(file, 18, out var identity, 24) || identity.Volume != capability.Volume ||
                !Convert.ToHexString(identity.Id).Equals(capability.Id, StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException("Wayland file capability has retired.");
            if (GetFileType(file) != 1 || !GetFileSizeEx(file, out var size) || size < 0 || checked(pixels.Offset + pixels.Length) > (ulong)size) throw new InvalidDataException("Wayland file range exceeds its retained native file.");
            section = CreateFileMappingW(file, IntPtr.Zero, 2, 0, 0, null);
            if (section.IsInvalid) throw new Win32Exception(Marshal.GetLastWin32Error());
            var start = pixels.Offset / granule * granule;
            var delta = pixels.Offset - start;
            view = MapViewOfFile(section, 4, (uint)(start >> 32), (uint)start, checked((nuint)(delta + pixels.Length)));
            if (view == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
            Address = checked(view + (nint)delta);
        }
        catch { Dispose(); throw; }
    }
    public void Dispose()
    {
        if (view != IntPtr.Zero) { UnmapViewOfFile(view); view = IntPtr.Zero; }
        section?.Dispose(); file?.Dispose();
    }
    private static uint AllocationGranule() { GetSystemInfo(out var info); if (info.Granularity == 0) throw new InvalidDataException("Invalid native allocation granularity."); return info.Granularity; }
    [StructLayout(LayoutKind.Sequential)] private struct SystemInfo { public ushort Architecture, Reserved; public uint PageSize; public IntPtr Minimum, Maximum; public nuint Mask; public uint Count, Type, Granularity; public ushort Level, Revision; }
    [StructLayout(LayoutKind.Sequential)] private struct FileIdentity { public ulong Volume; [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)] public byte[] Id; }
    [DllImport("kernel32.dll", SetLastError = true)] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool GetFileInformationByHandleEx(SafeFileHandle file, int type, out FileIdentity identity, uint size);
    [DllImport("kernel32.dll")] private static extern void GetSystemInfo(out SystemInfo info);
    [DllImport("kernel32.dll")] private static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll", SetLastError = true)] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool DuplicateHandle(IntPtr sourceProcess, IntPtr source, IntPtr targetProcess, out SafeFileHandle target, uint access, [MarshalAs(UnmanagedType.Bool)] bool inherit, uint options);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern uint GetFileType(SafeFileHandle file);
    [DllImport("kernel32.dll", SetLastError = true)] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool GetFileSizeEx(SafeFileHandle file, out long length);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] private static extern SafeFileHandle CreateFileMappingW(SafeFileHandle file, IntPtr security, uint protect, uint maximumHigh, uint maximumLow, string? name);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern IntPtr MapViewOfFile(SafeFileHandle section, uint access, uint high, uint low, nuint length);
    [DllImport("kernel32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool UnmapViewOfFile(IntPtr address);
}
internal sealed class FramePixels : IDisposable
{
    private readonly SceneFrame frame;
    private readonly Dictionary<ScenePixels, SharedPixels> views = [];
    internal FramePixels(SceneFrame frame) { this.frame = frame; if (frame.Files.Length > 4096) throw new InvalidDataException("Too many scene capabilities."); }
    internal SharedPixels Get(ScenePixels pixels)
    {
        if ((uint)pixels.File >= (uint)frame.Files.Length) throw new InvalidDataException("Unknown scene file capability.");
        if (!views.TryGetValue(pixels, out var value)) views.Add(pixels, value = new SharedPixels(frame.Files[pixels.File], pixels));
        return value;
    }
    public void Dispose() { foreach (var view in views.Values) view.Dispose(); views.Clear(); }
}
