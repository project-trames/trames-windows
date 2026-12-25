// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Microsoft.UI.Windowing;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.WindowsRuntime;
using Windows.Graphics;
namespace Trames.WinUI;
internal sealed class GuestWindow : Window
{
    private readonly Image image = new() { Stretch = Stretch.Fill };
    private readonly UserControl input = new() { IsTabStop = true, Background = new SolidColorBrush(Windows.UI.Color.FromArgb(0, 0, 0, 0)) };
    private readonly Action<object> send;
    private readonly ulong id;
    private readonly Dictionary<ulong, EventHandler<object>> presentations = [];
    private NativeIcon? icon;
    private ScenePixels? iconIdentity;
    private GpuRenderer? gpu;
    private WriteableBitmap? bitmap;
    private bool software;
    private SceneFrame? last;
    private bool closed, guestClosing, resizing;
    private ulong request;
    private OverlappedPresenter? previousPresenter;
    private RectInt32? previousBounds;
    private uint buttons;
    private ulong[]? lastOutputs;
    private uint lastScale120;
    private bool xamlRootHooked;
    private readonly bool traceFrames;
    private readonly string? probeTitle;
    [DllImport("kernel32.dll")] private static extern void GetSystemTimePreciseAsFileTime(out long time);
    private static long UnixUs()
    {
        GetSystemTimePreciseAsFileTime(out var time);
        return (time - DateTime.UnixEpoch.ToFileTimeUtc()) / 10;
    }
    internal GuestWindow(ulong id, Action<object> send, bool traceFrames, string? probeTitle)
    {
        this.id = id; this.send = send; this.traceFrames = traceFrames; this.probeTitle = probeTitle;
        var stage = new Grid { Background = new SolidColorBrush(Windows.UI.Color.FromArgb(0, 0, 0, 0)) };
        stage.Children.Add(image); input.Content = stage; Content = input;
        input.PointerMoved += (_, e) => Pointer(e);
        input.PointerPressed += (_, e) => { input.Focus(FocusState.Pointer); input.CapturePointer(e.Pointer); Pointer(e); Buttons(e); e.Handled = true; };
        input.PointerReleased += (_, e) => { Pointer(e); Buttons(e); input.ReleasePointerCapture(e.Pointer); e.Handled = true; };
        input.PointerWheelChanged += (_, e) =>
        {
            var source = traceFrames ? UnixUs() : 0;
            Pointer(e);
            var p = e.GetCurrentPoint(input).Properties;
            var delta = -p.MouseWheelDelta / 120.0 * 15;
            var horizontal = p.IsHorizontalMouseWheel ? delta : 0;
            var vertical = p.IsHorizontalMouseWheel ? 0 : delta;
            if (traceFrames) send(new { kind = "wheel", window = id, horizontal, vertical, source_us = source });
            else send(new { kind = "wheel", window = id, horizontal, vertical });
            e.Handled = true;
        };
        input.KeyDown += (_, e) => { if (!e.KeyStatus.WasKeyDown) Key(e, true); e.Handled = true; };
        input.KeyUp += (_, e) => { Key(e, false); e.Handled = true; };
        Activated += (_, e) => { if (e.WindowActivationState == WindowActivationState.Deactivated) buttons = 0; send(new { kind = "focus", window = e.WindowActivationState == WindowActivationState.Deactivated ? (ulong?)null : id }); if (e.WindowActivationState != WindowActivationState.Deactivated) { input.Focus(FocusState.Programmatic); send(new { kind = "redraw", window = id }); } };
        AppWindow.Changed += (_, change) =>
        {
            if (closed || resizing || last is null) return;
            if (change.DidPositionChange || change.DidSizeChange) ReportOutputs();
            if (change.DidPresenterChange || change.DidSizeChange)
            {
                ConfirmWindow();
                if (Minimized) RetirePresentations();
                else send(new { kind = "redraw", window = id });
            }
        };
        Closed += (_, _) => { closed = true; if (gpu is not null) _ = gpu.CloseAsync(); RetirePresentations(); icon?.Dispose(); icon = null; if (!guestClosing) send(new { kind = "close", window = id }); };
    }
    private double Scale => input.XamlRoot?.RasterizationScale ?? Math.Max(1, GetDpiForWindow(WinRT.Interop.WindowNative.GetWindowHandle(this)) / 96.0);
    private bool Minimized => AppWindow.Presenter is OverlappedPresenter presenter && presenter.State == OverlappedPresenterState.Minimized;
    private void Pointer(PointerRoutedEventArgs e)
    { if (last is null) return; var p = e.GetCurrentPoint(input).Position; send(new { kind = "pointer", window = id, x = p.X * last.Bounds[2] / Math.Max(1, input.ActualWidth) + last.Bounds[0], y = p.Y * last.Bounds[3] / Math.Max(1, input.ActualHeight) + last.Bounds[1] }); }
    private void Buttons(PointerRoutedEventArgs e)
    {
        var p = e.GetCurrentPoint(input).Properties;
        uint next = (p.IsLeftButtonPressed ? 1u : 0) | (p.IsRightButtonPressed ? 2u : 0) | (p.IsMiddleButtonPressed ? 4u : 0);
        for (var bit = 0; bit < 3; bit++) if (((next ^ buttons) & (1u << bit)) != 0) send(new { kind = "button", window = id, button = 0x110u + (uint)bit, pressed = (next & (1u << bit)) != 0 });
        buttons = next;
    }
    private void Key(KeyRoutedEventArgs e, bool pressed)
    {
        uint key = e.KeyStatus.ScanCode;
        if (e.KeyStatus.IsExtendedKey) key = key switch { 28 => 96, 29 => 97, 53 => 98, 55 => 99, 56 => 100, 71 => 102, 72 => 103, 73 => 104, 75 => 105, 77 => 106, 79 => 107, 80 => 108, 81 => 109, 82 => 110, 83 => 111, 91 => 125, 92 => 126, 93 => 127, _ => key };
        uint modifiers = (GetKeyState(0x10) < 0 ? 1u : 0) | ((GetKeyState(0x14) & 1) != 0 ? 2u : 0) | (GetKeyState(0x11) < 0 ? 4u : 0) | (GetKeyState(0x12) < 0 ? 8u : 0) | (GetKeyState(0x5b) < 0 || GetKeyState(0x5c) < 0 ? 64u : 0);
        send(new { kind = "key", window = id, key, pressed, modifiers });
    }
    private void ConfirmWindow()
    {
        if (closed || last is null || resizing) return;
        bool fullscreen = AppWindow.Presenter.Kind == AppWindowPresenterKind.FullScreen;
        var normal = AppWindow.Presenter as OverlappedPresenter ?? previousPresenter;
        bool maximized = normal?.State == OverlappedPresenterState.Maximized;
        var size = AppWindow.ClientSize;
        int width = Minimized ? last.Width : Math.Max(1, (int)Math.Round(size.Width / Scale) - (last.Bounds[2] - last.Width));
        int height = Minimized ? last.Height : Math.Max(1, (int)Math.Round(size.Height / Scale) - (last.Bounds[3] - last.Height));
        send(new { kind = "configure", window = id, request, width, height, fullscreen, maximized, minimized = Minimized });
    }
    private void ApplyWindow(SceneFrame frame)
    {
        if (request == frame.Request) return;
        request = frame.Request;
        resizing = true;
        try
        {
            if (!frame.Fullscreen && AppWindow.Presenter.Kind == AppWindowPresenterKind.FullScreen)
            {
                if (previousPresenter is not null) AppWindow.SetPresenter(previousPresenter);
                else AppWindow.SetPresenter(AppWindowPresenterKind.Overlapped);
                if (previousBounds is { } bounds) AppWindow.MoveAndResize(bounds);
                previousBounds = null;
                previousPresenter = null;
            }
            if (AppWindow.Presenter is OverlappedPresenter normal)
            {
                if (frame.Minimized) normal.Minimize();
                else
                {
                    if (frame.Maximized && normal.State != OverlappedPresenterState.Maximized) normal.Maximize();
                    if (!frame.Maximized && normal.State != OverlappedPresenterState.Restored) normal.Restore();
                    if (frame.Fullscreen)
                    {
                        previousPresenter = normal;
                        if (frame.Output is ulong id && DisplayOutputs.Enumerate().Find(m => m.Id == id) is { } monitor)
                        {
                            var pos = AppWindow.Position;
                            var size = AppWindow.Size;
                            previousBounds = new RectInt32(pos.X, pos.Y, size.Width, size.Height);
                            AppWindow.Move(new PointInt32(monitor.Left, monitor.Top));
                        }
                        AppWindow.SetPresenter(AppWindowPresenterKind.FullScreen);
                    }
                }
            }
        }
        finally { resizing = false; }
        ReportOutputs(force: true);
        ConfirmWindow();
    }
    internal async Task ApplyAsync(SceneFrame frame, GpuHandles gpuHandles)
    {
        if (frame.Window != id || frame.Bounds.Length != 4 || frame.Bounds[2] <= 0 || frame.Bounds[3] <= 0) throw new InvalidDataException("Invalid Wayland window geometry.");
        if (closed) { Ack(frame.Sequence, false); return; }
        var applyUs = traceFrames ? UnixUs() : 0;
        Title = frame.Title;
        var first = last is null; last = frame;
        if (first)
        {
            resizing = true;
            try { var work = DisplayArea.GetFromWindowId(AppWindow.Id, DisplayAreaFallback.Primary).WorkArea; AppWindow.ResizeClient(new SizeInt32(Math.Min(work.Width, Math.Max(1, (int)Math.Ceiling(frame.Bounds[2] * Scale))), Math.Min(work.Height - 60, Math.Max(1, (int)Math.Ceiling(frame.Bounds[3] * Scale))))); }
            finally { resizing = false; }
            Activate();
            HookXamlRoot();
            ReportOutputs(force: true);
        }
        ApplyWindow(frame);
        if (Minimized) { Ack(frame.Sequence, false); return; }
        var scale = Scale;
        var width = Math.Max(1, (int)Math.Ceiling(frame.Bounds[2] * scale));
        var height = Math.Max(1, (int)Math.Ceiling(frame.Bounds[3] * scale));
        var updateIcon = first || frame.Icon?.Id != iconIdentity?.Id || frame.Icon?.Width != iconIdentity?.Width;
        var iconPixels = updateIcon ? await Task.Run(() => SceneRenderer.Icon(frame)) : null;
        if (closed || Minimized) { Ack(frame.Sequence, false); return; }
        if (updateIcon)
        {
            NativeIcon? next = frame.Icon is { } value && iconPixels is not null ? NativeIcon.Create(value.Width, value.Height, iconPixels) : null;
            try
            {
                if (next is null)
                { var handle = WinRT.Interop.WindowNative.GetWindowHandle(this); SendMessage(handle, 0x80, IntPtr.Zero, IntPtr.Zero); SendMessage(handle, 0x80, (IntPtr)1, IntPtr.Zero); }
                else AppWindow.SetIcon(Microsoft.UI.Win32Interop.GetIconIdFromIcon(next.Handle));
            }
            catch { next?.Dispose(); throw; }
            icon?.Dispose(); icon = next; iconIdentity = frame.Icon;
        }
        var presented = true;
        if (!software || frame.Scene.Any(s => s.Gpu is not null))
        {
            try
            {
                gpu ??= new GpuRenderer(WinRT.Interop.WindowNative.GetWindowHandle(this));
                presented = await gpu.PresentAsync(frame, gpuHandles, Math.Max(1, AppWindow.ClientSize.Width), Math.Max(1, AppWindow.ClientSize.Height),
                    !string.IsNullOrEmpty(probeTitle) && frame.Title.StartsWith(probeTitle, StringComparison.Ordinal));
                software = false;
            }
            catch (Exception error) when (frame.Scene.All(s => s.Gpu is null))
            { TramesApplication.Log(error); if (gpu is not null) await gpu.CloseAsync(); gpu = null; software = true; }
            catch (Exception error)
            {
                TramesApplication.Log(error);
                if (gpu is not null) { try { await gpu.CloseAsync(); } catch { } gpu = null; }
                Ack(frame.Sequence, false);
                send(new { kind = "redraw", window = id });
                return;
            }
        }
        if (closed || Minimized) { Ack(frame.Sequence, false); return; }
        if (software)
        {
            var rendered = await Task.Run(() => SceneRenderer.Compose(frame, width, height, scale, false));
            if (closed || Minimized) { Ack(frame.Sequence, false); return; }
            if (bitmap is null || bitmap.PixelWidth != width || bitmap.PixelHeight != height) { bitmap = new WriteableBitmap(width, height); image.Source = bitmap; }
            using (var destination = bitmap.PixelBuffer.AsStream()) await destination.WriteAsync(rendered.Pixels);
            bitmap.Invalidate();
        }
        Capture.Input(input, id);
        if (!software)
        {
            // Native presentation already waited for its source-read fence and
            // submitted the swapchain image. Its Wayland callback must not wait
            // for an unrelated XAML render of the transparent input overlay.
            Ack(frame.Sequence, presented, applyUs, false);
            if (!presented) send(new { kind = "redraw", window = id });
            return;
        }
        EventHandler<object>? handler = null;
        handler = async (_, _) => { CompositionTarget.Rendering -= handler; presentations.Remove(frame.Sequence); Ack(frame.Sequence, presented && !closed && !Minimized, applyUs, true); if (!presented && !closed) send(new { kind = "redraw", window = id }); if (!closed) await Capture.SaveAsync(input, $"window-{id}-stage-{frame.Title.GetHashCode():x8}"); };
        presentations.Add(frame.Sequence, handler); CompositionTarget.Rendering += handler;
    }
    private void HookXamlRoot()
    {
        if (xamlRootHooked || input.XamlRoot is null) return;
        xamlRootHooked = true;
        input.XamlRoot.Changed += (_, _) =>
        {
            if (closed) return;
            ReportOutputs();
            send(new { kind = "redraw", window = id });
        };
    }
    internal void ReportOutputs(bool force = false)
    {
        if (closed) return;
        var hwnd = WinRT.Interop.WindowNative.GetWindowHandle(this);
        var (outputs, scale120) = DisplayOutputs.ForWindow(hwnd, Scale);
        if (!force && lastScale120 == scale120 && lastOutputs is not null && lastOutputs.SequenceEqual(outputs))
            return;
        lastOutputs = outputs;
        lastScale120 = scale120;
        send(new { kind = "window_outputs", window = id, outputs, scale_120 = scale120 });
    }
    private void Ack(ulong sequence, bool presented, long applyUs = 0, bool viaXaml = false)
    {
        if (applyUs == 0) send(new { kind = "ack", sequence, presented });
        else send(new { kind = "ack", sequence, presented,
            timing = new { apply_us = applyUs, ack_us = UnixUs(), software = viaXaml, marker = viaXaml ? null : gpu?.Marker } });
    }
    private void RetirePresentations()
    { foreach (var (sequence, handler) in presentations) { CompositionTarget.Rendering -= handler; Ack(sequence, false); } presentations.Clear(); }
    internal void CloseFromGuest() { if (closed) return; guestClosing = true; Close(); }
    [DllImport("user32.dll")] private static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr wparam, IntPtr lparam);
    [DllImport("user32.dll")] private static extern short GetKeyState(int key);
    [DllImport("user32.dll")] private static extern uint GetDpiForWindow(IntPtr window);
}
internal sealed class NativeIcon : IDisposable
{
    internal IntPtr Handle { get; private set; }
    private NativeIcon(IntPtr handle) { Handle = handle; }
    internal static NativeIcon Create(int width, int height, byte[] pixels)
    {
        if (width <= 0 || width != height || width > 4096 || pixels.Length != checked(width * height * 4)) throw new InvalidDataException("Invalid Wayland icon pixels.");
        var header = new BitmapInfo { Size = 40, Width = width, Height = -height, Planes = 1, BitCount = 32, SizeImage = (uint)pixels.Length };
        var color = CreateDIBSection(IntPtr.Zero, ref header, 0, out var bits, IntPtr.Zero, 0);
        if (color == IntPtr.Zero) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        IntPtr mask = IntPtr.Zero;
        try
        {
            Marshal.Copy(pixels, 0, bits, pixels.Length);
            mask = CreateBitmap(width, height, 1, 1, new byte[((width + 31) / 32) * 4 * height]);
            if (mask == IntPtr.Zero) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
            var info = new IconInfo { IsIcon = true, Color = color, Mask = mask };
            var handle = CreateIconIndirect(ref info);
            if (handle == IntPtr.Zero) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
            return new(handle);
        }
        finally { DeleteObject(color); if (mask != IntPtr.Zero) DeleteObject(mask); }
    }
    public void Dispose() { if (Handle != IntPtr.Zero) { DestroyIcon(Handle); Handle = IntPtr.Zero; } }
    [StructLayout(LayoutKind.Sequential)] private struct BitmapInfo { public uint Size; public int Width, Height; public ushort Planes, BitCount; public uint Compression, SizeImage; public int XPels, YPels; public uint Used, Important; }
    [StructLayout(LayoutKind.Sequential)] private struct IconInfo { [MarshalAs(UnmanagedType.Bool)] public bool IsIcon; public uint XHotspot, YHotspot; public IntPtr Mask, Color; }
    [DllImport("gdi32.dll", SetLastError = true)] private static extern IntPtr CreateDIBSection(IntPtr dc, ref BitmapInfo info, uint usage, out IntPtr bits, IntPtr section, uint offset);
    [DllImport("gdi32.dll", SetLastError = true)] private static extern IntPtr CreateBitmap(int width, int height, uint planes, uint bits, byte[] data);
    [DllImport("gdi32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool DeleteObject(IntPtr value);
    [DllImport("user32.dll", SetLastError = true)] private static extern IntPtr CreateIconIndirect(ref IconInfo info);
    [DllImport("user32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool DestroyIcon(IntPtr icon);
}
