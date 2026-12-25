// SPDX-License-Identifier: GPL-3.0-or-later
using System.Runtime.InteropServices;

namespace Trames.WinUI;

internal sealed record MonitorSnapshot(
    ulong Id,
    string Name,
    string Description,
    int[] Position,
    uint[] LogicalSize,
    uint[] PixelSize,
    int[] PhysicalMm,
    uint Scale120,
    int RefreshMillihz,
    uint Transform,
    int Left,
    int Top,
    int Right,
    int Bottom);

internal static class DisplayOutputs
{
    private const uint MDT_EFFECTIVE_DPI = 0;
    private const int ENUM_CURRENT_SETTINGS = -1;
    private const uint MONITOR_DEFAULTTONEAREST = 2;

    public static List<MonitorSnapshot> Enumerate()
    {
        var list = new List<MonitorSnapshot>();
        MonitorEnumProc callback = (hMonitor, _, _, _) =>
        {
            if (list.Count >= 32) return false;
            var info = new MONITORINFOEXW { cbSize = (uint)Marshal.SizeOf<MONITORINFOEXW>() };
            if (!GetMonitorInfoW(hMonitor, ref info)) return true;

            var pixelW = Math.Max(1, info.rcMonitor.Right - info.rcMonitor.Left);
            var pixelH = Math.Max(1, info.rcMonitor.Bottom - info.rcMonitor.Top);

            uint dpiX = 96, dpiY = 96;
            try
            {
                if (GetDpiForMonitor(hMonitor, MDT_EFFECTIVE_DPI, out var dx, out var dy) == 0 && dx >= 96 && dy >= 96)
                {
                    dpiX = dx;
                    dpiY = dy;
                }
            }
            catch { }

            var scale = Math.Clamp(dpiX / 96.0, 1.0, 4.0);
            var scale120 = (uint)Math.Clamp(Math.Round(scale * 120.0), 120, 480);
            var logicalW = (uint)Math.Max(1, Math.Round(pixelW / scale));
            var logicalH = (uint)Math.Max(1, Math.Round(pixelH / scale));
            var posX = (int)Math.Round(info.rcMonitor.Left / scale);
            var posY = (int)Math.Round(info.rcMonitor.Top / scale);
            var physW = Math.Max(1, (int)Math.Round(pixelW * 25.4 / dpiX));
            var physH = Math.Max(1, (int)Math.Round(pixelH * 25.4 / dpiY));

            var refreshMillihz = 60_000;
            uint transform = 0;
            var devMode = new DEVMODEW { dmSize = (ushort)Marshal.SizeOf<DEVMODEW>() };
            if (!string.IsNullOrEmpty(info.szDevice) && EnumDisplaySettingsW(info.szDevice, ENUM_CURRENT_SETTINGS, ref devMode))
            {
                if (devMode.dmDisplayFrequency >= 1 && devMode.dmDisplayFrequency <= 1000)
                    refreshMillihz = (int)devMode.dmDisplayFrequency * 1000;
                transform = devMode.dmDisplayOrientation switch
                {
                    1 => 1, // 90
                    2 => 2, // 180
                    3 => 3, // 270
                    _ => 0,
                };
            }

            var rawId = unchecked((ulong)hMonitor.ToInt64());
            var id = rawId != 0 ? rawId : (ulong)(list.Count + 1);
            var cleanName = (info.szDevice ?? $"DISPLAY{list.Count + 1}").Replace(@"\\.\", "");
            if (string.IsNullOrWhiteSpace(cleanName)) cleanName = $"DISPLAY{list.Count + 1}";
            var desc = $"Windows {cleanName} ({pixelW}x{pixelH} @ {(int)Math.Round(scale * 100)}%)";

            list.Add(new MonitorSnapshot(
                id,
                cleanName,
                desc,
                [posX, posY],
                [logicalW, logicalH],
                [(uint)pixelW, (uint)pixelH],
                [physW, physH],
                scale120,
                refreshMillihz,
                transform,
                info.rcMonitor.Left,
                info.rcMonitor.Top,
                info.rcMonitor.Right,
                info.rcMonitor.Bottom));
            return true;
        };

        EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, callback, IntPtr.Zero);
        GC.KeepAlive(callback);
        return NormalizeLogicalPositions(list);
    }

    // Win32 rcMonitor coordinates are in physical virtual-desktop pixels.
    // On mixed-DPI multi-monitor setups, dividing each monitor's physical origin
    // by its own scale leaves gaps or overlaps in Wayland logical space.
    // Keep the primary monitor at (0, 0) and derive secondary logical origins
    // from touching physical edges when scales differ.
    private static List<MonitorSnapshot> NormalizeLogicalPositions(List<MonitorSnapshot> raw)
    {
        if (raw.Count <= 1 || raw.All(m => m.Scale120 == raw[0].Scale120))
            return raw;

        var primaryIdx = raw.FindIndex(m => m.Left == 0 && m.Top == 0);
        if (primaryIdx < 0) primaryIdx = 0;

        var placed = new bool[raw.Count];
        var pos = new (int X, int Y)[raw.Count];
        placed[primaryIdx] = true;
        pos[primaryIdx] = (0, 0);

        bool progress;
        do
        {
            progress = false;
            for (var i = 0; i < raw.Count; i++)
            {
                if (placed[i]) continue;
                var m = raw[i];
                for (var j = 0; j < raw.Count; j++)
                {
                    if (!placed[j]) continue;
                    var anchor = raw[j];
                    var anchorScale = anchor.Scale120 / 120.0;
                    var aW = (int)anchor.LogicalSize[0];
                    var aH = (int)anchor.LogicalSize[1];
                    var mW = (int)m.LogicalSize[0];
                    var mH = (int)m.LogicalSize[1];
                    if (m.Left == anchor.Right)
                    {
                        pos[i] = (pos[j].X + aW, pos[j].Y + (int)Math.Round((m.Top - anchor.Top) / anchorScale));
                        placed[i] = true; progress = true; break;
                    }
                    if (m.Right == anchor.Left)
                    {
                        pos[i] = (pos[j].X - mW, pos[j].Y + (int)Math.Round((m.Top - anchor.Top) / anchorScale));
                        placed[i] = true; progress = true; break;
                    }
                    if (m.Top == anchor.Bottom)
                    {
                        pos[i] = (pos[j].X + (int)Math.Round((m.Left - anchor.Left) / anchorScale), pos[j].Y + aH);
                        placed[i] = true; progress = true; break;
                    }
                    if (m.Bottom == anchor.Top)
                    {
                        pos[i] = (pos[j].X + (int)Math.Round((m.Left - anchor.Left) / anchorScale), pos[j].Y - mH);
                        placed[i] = true; progress = true; break;
                    }
                }
            }
        } while (progress);

        var primaryScale = raw[primaryIdx].Scale120 / 120.0;
        var result = new List<MonitorSnapshot>(raw.Count);
        for (var i = 0; i < raw.Count; i++)
        {
            var m = raw[i];
            var (x, y) = placed[i]
                ? pos[i]
                : ((int)Math.Round((m.Left - raw[primaryIdx].Left) / primaryScale),
                   (int)Math.Round((m.Top - raw[primaryIdx].Top) / primaryScale));
            result.Add(m with { Position = [x, y] });
        }
        return result;
    }

    public static object BuildDesktopOutputsPacket()
    {
        var outputs = Enumerate().Select(m => new
        {
            id = m.Id,
            name = m.Name,
            description = m.Description,
            position = m.Position,
            logical_size = m.LogicalSize,
            pixel_size = m.PixelSize,
            physical_mm = m.PhysicalMm,
            scale_120 = m.Scale120,
            refresh_millihz = m.RefreshMillihz,
            transform = m.Transform,
        }).ToArray();

        return new { kind = "desktop_outputs", outputs };
    }

    public static (ulong[] Outputs, uint Scale120) ForWindow(IntPtr hwnd, double fallbackScale)
    {
        var dpi = GetDpiForWindow(hwnd);
        var scale = dpi >= 96 ? dpi / 96.0 : Math.Max(1.0, fallbackScale);
        var scale120 = (uint)Math.Clamp(Math.Round(scale * 120.0), 120, 480);

        var matched = new List<ulong>();
        if (GetWindowRect(hwnd, out var rect) && rect.Right > rect.Left && rect.Bottom > rect.Top)
        {
            foreach (var m in Enumerate())
            {
                var overlaps = rect.Left < m.Right && rect.Right > m.Left &&
                               rect.Top < m.Bottom && rect.Bottom > m.Top;
                if (overlaps) matched.Add(m.Id);
            }
        }

        if (matched.Count == 0)
        {
            var nearest = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            var id = unchecked((ulong)nearest.ToInt64());
            if (id != 0) matched.Add(id);
        }

        return (matched.ToArray(), scale120);
    }

    private delegate bool MonitorEnumProc(IntPtr hMonitor, IntPtr hdcMonitor, IntPtr lprcMonitor, IntPtr dwData);

    [StructLayout(LayoutKind.Sequential)]
    private struct RECT { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct MONITORINFOEXW
    {
        public uint cbSize;
        public RECT rcMonitor;
        public RECT rcWork;
        public uint dwFlags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
        public string szDevice;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct DEVMODEW
    {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
        public string dmDeviceName;
        public ushort dmSpecVersion;
        public ushort dmDriverVersion;
        public ushort dmSize;
        public ushort dmDriverExtra;
        public uint dmFields;
        public int dmPositionX;
        public int dmPositionY;
        public uint dmDisplayOrientation;
        public uint dmDisplayFixedOutput;
        public short dmColor;
        public short dmDuplex;
        public short dmYResolution;
        public short dmTTOption;
        public short dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
        public string dmFormName;
        public ushort dmLogPixels;
        public uint dmBitsPerPel;
        public uint dmPelsWidth;
        public uint dmPelsHeight;
        public uint dmDisplayFlags;
        public uint dmDisplayFrequency;
        public uint dmICMMethod;
        public uint dmICMIntent;
        public uint dmMediaType;
        public uint dmDitherType;
        public uint dmReserved1;
        public uint dmReserved2;
        public uint dmPanningWidth;
        public uint dmPanningHeight;
    }

    [DllImport("user32.dll")]
    private static extern bool EnumDisplayMonitors(IntPtr hdc, IntPtr lprcClip, MonitorEnumProc lpfnEnum, IntPtr dwData);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool GetMonitorInfoW(IntPtr hMonitor, ref MONITORINFOEXW lpmi);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool EnumDisplaySettingsW(string lpszDeviceName, int iModeNum, ref DEVMODEW lpDevMode);

    [DllImport("user32.dll")]
    private static extern IntPtr MonitorFromWindow(IntPtr hwnd, uint dwFlags);

    [DllImport("user32.dll")]
    private static extern bool GetWindowRect(IntPtr hwnd, out RECT lpRect);

    [DllImport("user32.dll")]
    private static extern uint GetDpiForWindow(IntPtr hwnd);

    [DllImport("shcore.dll")]
    private static extern int GetDpiForMonitor(IntPtr hMonitor, uint dpiType, out uint dpiX, out uint dpiY);
}
