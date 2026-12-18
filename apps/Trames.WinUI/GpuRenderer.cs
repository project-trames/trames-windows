// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.Win32.SafeHandles;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
namespace Trames.WinUI;
internal sealed class GpuHandles : IDisposable
{
    internal SafeFileHandle[] Values { get; }
    internal GpuHandles(SceneGpu[] gpus)
    {
        if (gpus.Length > 2048) throw new InvalidDataException("Too many GPU capabilities.");
        Values = new SafeFileHandle[gpus.Length];
        try { for (var i = 0; i < gpus.Length; ++i) { if (!DuplicateHandle(GetCurrentProcess(), unchecked((IntPtr)(nint)(nuint)gpus[i].Handle), GetCurrentProcess(), out var duplicate, 0, false, 2)) throw new Win32Exception(Marshal.GetLastWin32Error()); Values[i] = duplicate; } }
        catch { Dispose(); throw; }
    }
    internal ulong[] Handles => Values.Select(value => unchecked((ulong)value.DangerousGetHandle().ToInt64())).ToArray();
    public void Dispose() { foreach (var value in Values) value?.Dispose(); }
    [DllImport("kernel32.dll")] private static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll", SetLastError = true)] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool DuplicateHandle(IntPtr sourceProcess, IntPtr source, IntPtr targetProcess, out SafeFileHandle target, uint access, [MarshalAs(UnmanagedType.Bool)] bool inherit, uint options);
}
internal sealed class GpuRenderer : IDisposable
{
    private IntPtr child, renderer;
    private Task current = Task.CompletedTask;
    private readonly WindowProcedure procedure;
    internal GpuRenderer(IntPtr parent)
    {
        // Vulkan owns this native child; the WinUI parent keeps all input and
        // window chrome. Transparent hit testing routes input to the XAML root.
        procedure = (window, message, wparam, lparam) => message == 0x84 ? (IntPtr)(-1) : DefWindowProcW(window, message, wparam, lparam);
        child = CreateWindowExW(0x08000020, "STATIC", null, 0x56000000, 0, 0, 1, 1, parent, IntPtr.Zero, GetModuleHandleW(null), IntPtr.Zero);
        if (child == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
        SetWindowLongPtrW(child, -4, Marshal.GetFunctionPointerForDelegate(procedure));
        SetWindowPos(child, IntPtr.Zero, 0, 0, 0, 0, 0x0013);
        try { renderer = trames_gpu_create(child, GetWindowLongPtrW(child, -6)); }
        catch { DestroyWindow(child); child = IntPtr.Zero; throw; }
    }
    internal byte? Marker { get; private set; }
    internal Task<bool> PresentAsync(SceneFrame frame, GpuHandles handles, int width, int height, bool probe)
    {
        // Keep the hit-test-transparent Vulkan child above DesktopChildSiteBridge (HWND_TOP, SWP_NOACTIVATE).
        SetWindowPos(child, IntPtr.Zero, 0, 0, width, height, 0x0010);
        var result = Task.Run(() =>
        {
            using var pixels = new FramePixels(frame);
            var scene = frame.Scene.Select(surface =>
            {
                if (surface.Destination.Length != 2 || surface.Source.Length != 4 || surface.Transform > 7 || surface.Destination.Any(n => n <= 0 || n > 8192) || surface.Source.Any(value => !float.IsFinite(value))) throw new InvalidDataException("Invalid GPU scene geometry.");
                object buffer;
                if (surface.Gpu is { } index)
                {
                    if ((uint)index >= (uint)frame.Gpus.Length || surface.Pixels is not null) throw new InvalidDataException("Invalid GPU capability index.");
                    var g = frame.Gpus[index];
                    buffer = new { kind = "gpu", value = new { handle = unchecked((ulong)handles.Values[index].DangerousGetHandle().ToInt64()), g.Size, memory_type = g.MemoryType, g.Width, g.Height, g.Format, g.Usage, g.Alpha, device_uuid = g.DeviceUuid, driver_uuid = g.DriverUuid, luid = g.Luid } };
                }
                else
                {
                    var p = surface.Pixels ?? throw new InvalidDataException("Missing scene pixels.");
                    buffer = new { kind = "shm", value = new { pointer = unchecked((ulong)pixels.Get(p).Address.ToInt64()), length = p.Length, p.Width, p.Height, p.Stride, p.Alpha } };
                }
                return new { surface.X, surface.Y, surface.Destination, surface.Source, surface.Transform, buffer };
            }).ToArray();
            var bytes = JsonSerializer.SerializeToUtf8Bytes(new { scene, width, height, bounds = frame.Bounds, probe }, new JsonSerializerOptions { PropertyNamingPolicy = JsonNamingPolicy.CamelCase });
            var error = new byte[2048];
            var status = trames_gpu_present(renderer, bytes, (nuint)bytes.Length, error, (nuint)error.Length);
            if (status < 0) throw new IOException(Encoding.UTF8.GetString(error).TrimEnd('\0'));
            Marker = probe && status == 0 ? trames_gpu_marker(renderer) : null;
            return status == 0;
        });
        current = result;
        return result;
    }
    internal async Task CloseAsync() { try { await current; } catch { } Dispose(); }
    public void Dispose()
    { if (!current.IsCompleted) throw new InvalidOperationException("GPU work is still in flight."); if (renderer != IntPtr.Zero) { trames_gpu_destroy(renderer); renderer = IntPtr.Zero; } if (child != IntPtr.Zero) { DestroyWindow(child); child = IntPtr.Zero; } GC.KeepAlive(procedure); }
    [UnmanagedFunctionPointer(CallingConvention.Winapi)] private delegate IntPtr WindowProcedure(IntPtr window, uint message, IntPtr wparam, IntPtr lparam);
    [DllImport("trames_win_gpu", CallingConvention = CallingConvention.Cdecl)] private static extern IntPtr trames_gpu_create(IntPtr window, IntPtr instance);
    [DllImport("trames_win_gpu", CallingConvention = CallingConvention.Cdecl)] private static extern byte trames_gpu_marker(IntPtr renderer);
    [DllImport("trames_win_gpu", CallingConvention = CallingConvention.Cdecl)] private static extern int trames_gpu_present(IntPtr renderer, byte[] json, nuint length, byte[] message, nuint capacity);
    [DllImport("trames_win_gpu", CallingConvention = CallingConvention.Cdecl)] private static extern void trames_gpu_destroy(IntPtr renderer);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] private static extern IntPtr CreateWindowExW(uint extended, string name, string? title, uint style, int x, int y, int width, int height, IntPtr parent, IntPtr menu, IntPtr instance, IntPtr data);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr DefWindowProcW(IntPtr window, uint message, IntPtr wparam, IntPtr lparam);
    [DllImport("user32.dll")] private static extern IntPtr SetWindowLongPtrW(IntPtr window, int index, IntPtr value);
    [DllImport("user32.dll")] private static extern IntPtr GetWindowLongPtrW(IntPtr window, int index);
    [DllImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool DestroyWindow(IntPtr window);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr GetModuleHandleW(string? name);
}
