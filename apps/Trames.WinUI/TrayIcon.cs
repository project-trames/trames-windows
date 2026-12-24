// SPDX-License-Identifier: GPL-3.0-or-later
using System.Runtime.InteropServices;

namespace Trames.WinUI;

internal sealed class TrayMenuModel
{
    public required IReadOnlyList<EnvironmentRow> Environments { get; init; }
    public required Func<EnvironmentRow, string?> ActiveJob { get; init; }
    public required Action OnOpenWindow { get; init; }
    public required Action OnNewEnvironment { get; init; }
    public required Action OnOpenSettings { get; init; }
    public required Action OnQuit { get; init; }
    public required Action<EnvironmentRow> OnKernelSettings { get; init; }
    public required Action<EnvironmentRow> OnRestartEnvironment { get; init; }
    public required Action<EnvironmentRow> OnStartEnvironment { get; init; }
    public required Action<EnvironmentRow> OnStopEnvironment { get; init; }
    public required Action<EnvironmentRow> OnOpenTerminal { get; init; }
    public required Action<EnvironmentRow> OnRunApplication { get; init; }
}

internal sealed class TrayIcon : IDisposable
{
    private const uint WM_USER = 0x0400;
    private const uint WM_TRAY = WM_USER + 0x201;
    private const uint WM_LBUTTONUP = 0x0202;
    private const uint WM_LBUTTONDBLCLK = 0x0203;
    private const uint WM_RBUTTONUP = 0x0205;
    private const uint WM_CONTEXTMENU = 0x007B;
    private const uint WM_NULL = 0x0000;

    private const uint NIM_ADD = 0x00000000;
    private const uint NIM_MODIFY = 0x00000001;
    private const uint NIM_DELETE = 0x00000002;
    private const uint NIF_MESSAGE = 0x00000001;
    private const uint NIF_ICON = 0x00000002;
    private const uint NIF_TIP = 0x00000004;

    private const uint IMAGE_ICON = 1;
    private const uint LR_LOADFROMFILE = 0x0010;
    private const uint LR_DEFAULTSIZE = 0x0040;

    private const uint MF_STRING = 0x00000000;
    private const uint MF_GRAYED = 0x00000001;
    private const uint MF_POPUP = 0x00000010;
    private const uint MF_SEPARATOR = 0x00000800;

    private const uint TPM_RIGHTBUTTON = 0x0002;
    private const uint TPM_NONOTIFY = 0x0080;
    private const uint TPM_RETURNCMD = 0x0100;

    private readonly WndProcDelegate wndProc;
    private readonly string className;
    private readonly uint taskbarCreatedMessage;
    private readonly Func<TrayMenuModel> menuProvider;
    private readonly Action onActivate;
    private IntPtr hwnd;
    private IntPtr hIcon;
    private string tooltip;
    private bool added;
    private bool disposed;

    public TrayIcon(string initialTooltip, Action onActivate, Func<TrayMenuModel> menuProvider)
    {
        tooltip = TruncateTip(initialTooltip);
        this.onActivate = onActivate;
        this.menuProvider = menuProvider;
        wndProc = WindowProc;
        className = $"TramesTrayHost_{AppChannel.Name}_{Environment.ProcessId}_{Guid.NewGuid():N}";
        taskbarCreatedMessage = RegisterWindowMessageW("TaskbarCreated");

        TryEnableDarkMenuTheme();
        CreateHelperWindow();
        LoadTrayIcon();
        AddIcon();
    }

    private static void TryEnableDarkMenuTheme()
    {
        try
        {
            _ = SetPreferredAppMode(1); // AllowDark
            FlushMenuThemes();
        }
        catch { }
    }

    private void CreateHelperWindow()
    {
        var hInstance = GetModuleHandleW(null);
        var wc = new WNDCLASSEXW
        {
            cbSize = (uint)Marshal.SizeOf<WNDCLASSEXW>(),
            lpfnWndProc = wndProc,
            hInstance = hInstance,
            lpszClassName = className,
        };
        if (RegisterClassExW(ref wc) == 0)
            throw new IOException($"RegisterClassExW failed: {Marshal.GetLastWin32Error()}");

        // Top-level hidden window (NOT HWND_MESSAGE) so Explorer's TaskbarCreated broadcast arrives.
        hwnd = CreateWindowExW(
            0, className, AppChannel.Title, 0,
            0, 0, 0, 0,
            IntPtr.Zero, IntPtr.Zero, hInstance, IntPtr.Zero);
        if (hwnd == IntPtr.Zero)
            throw new IOException($"CreateWindowExW failed: {Marshal.GetLastWin32Error()}");
    }

    private void LoadTrayIcon()
    {
        var icoPath = Path.Combine(AppContext.BaseDirectory, "Assets", "Trames.ico");
        if (File.Exists(icoPath))
        {
            hIcon = LoadImageW(IntPtr.Zero, icoPath, IMAGE_ICON, 0, 0, LR_LOADFROMFILE | LR_DEFAULTSIZE);
        }
        if (hIcon == IntPtr.Zero)
        {
            hIcon = LoadIconW(IntPtr.Zero, new IntPtr(32512)); // IDI_APPLICATION
        }
    }

    private void AddIcon()
    {
        if (hwnd == IntPtr.Zero || disposed) return;
        var data = BuildNotifyData();
        added = Shell_NotifyIconW(NIM_ADD, ref data);
    }

    public void UpdateTooltip(string text)
    {
        tooltip = TruncateTip(text);
        if (!added || hwnd == IntPtr.Zero || disposed) return;
        var data = BuildNotifyData();
        Shell_NotifyIconW(NIM_MODIFY, ref data);
    }

    private NOTIFYICONDATAW BuildNotifyData() =>
        new()
        {
            cbSize = (uint)Marshal.SizeOf<NOTIFYICONDATAW>(),
            hWnd = hwnd,
            uID = 1,
            uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage = WM_TRAY,
            hIcon = hIcon,
            szTip = tooltip,
        };

    private static string TruncateTip(string text) =>
        text.Length > 127 ? text[..127] : text;

    private IntPtr WindowProc(IntPtr window, uint msg, IntPtr wParam, IntPtr lParam)
    {
        if (msg == WM_TRAY)
        {
            var mouseEvent = (uint)(lParam.ToInt64() & 0xFFFF);
            if (mouseEvent is WM_LBUTTONUP or WM_LBUTTONDBLCLK)
            {
                onActivate();
                return IntPtr.Zero;
            }
            if (mouseEvent is WM_RBUTTONUP or WM_CONTEXTMENU)
            {
                ShowContextMenu();
                return IntPtr.Zero;
            }
        }
        else if (taskbarCreatedMessage != 0 && msg == taskbarCreatedMessage)
        {
            AddIcon();
            return IntPtr.Zero;
        }
        return DefWindowProcW(window, msg, wParam, lParam);
    }

    private void ShowContextMenu()
    {
        if (disposed || hwnd == IntPtr.Zero) return;
        TrayMenuModel model;
        try { model = menuProvider(); }
        catch (Exception ex) { TramesApplication.Log(ex); return; }

        var menu = CreatePopupMenu();
        if (menu == IntPtr.Zero) return;

        var actions = new Dictionary<uint, Action>();
        uint nextId = 100;
        uint Register(Action action)
        {
            var id = nextId++;
            actions[id] = action;
            return id;
        }

        try
        {
            var openId = Register(model.OnOpenWindow);
            AppendMenuW(menu, MF_STRING, new UIntPtr(openId), S.T("Open Trames"));
            SetMenuDefaultItem(menu, 0, true);
            AppendMenuW(menu, MF_SEPARATOR, UIntPtr.Zero, null);

            if (model.Environments.Count == 0)
            {
                AppendMenuW(menu, MF_STRING | MF_GRAYED, UIntPtr.Zero, S.T("No environments yet"));
            }
            else
            {
                foreach (var env in model.Environments)
                {
                    // The owner exists before the monitor acknowledges exec readiness.
                    if (model.ActiveJob(env) is { } job)
                    {
                        AppendMenuW(menu, MF_STRING | MF_GRAYED, UIntPtr.Zero, $"{env.Name} · {job}");
                        continue;
                    }
                    var captured = env;
                    var sub = CreatePopupMenu();
                    if (sub == IntPtr.Zero) continue;

                    if (env.Running)
                    {
                        AppendMenuW(sub, MF_STRING, new UIntPtr(Register(() => model.OnOpenTerminal(captured))), S.T("Open Terminal"));
                        AppendMenuW(sub, MF_STRING, new UIntPtr(Register(() => model.OnRunApplication(captured))), S.T("Run App…"));
                        AppendMenuW(sub, MF_SEPARATOR, UIntPtr.Zero, null);
                        AppendMenuW(sub, MF_STRING, new UIntPtr(Register(() => model.OnRestartEnvironment(captured))), $"{S.T("Restart")} · {env.NextKernel}");
                        AppendMenuW(sub, MF_STRING, new UIntPtr(Register(() => model.OnStopEnvironment(captured))), S.T("Stop"));
                    }
                    else
                    {
                        AppendMenuW(sub, MF_STRING, new UIntPtr(Register(() => model.OnStartEnvironment(captured))), S.T("Start Environment"));
                    }

                    AppendMenuW(sub, MF_SEPARATOR, UIntPtr.Zero, null);
                    AppendMenuW(sub, MF_STRING, new UIntPtr(Register(() => model.OnKernelSettings(captured))), $"{S.T("Startup kernel")} · {env.NextKernel}…");
                    var dot = env.Running ? "●" : "○";
                    var stateText = env.Running ? S.T("Running") : S.T("Stopped");
                    AppendMenuW(menu, MF_POPUP, new UIntPtr((ulong)sub.ToInt64()), $"{dot}  {env.Name}  ({stateText} · {env.KernelSummary})");
                }
            }

            AppendMenuW(menu, MF_SEPARATOR, UIntPtr.Zero, null);
            AppendMenuW(menu, MF_STRING, new UIntPtr(Register(model.OnNewEnvironment)), S.T("New Environment…"));
            AppendMenuW(menu, MF_STRING, new UIntPtr(Register(model.OnOpenSettings)), S.T("Trames Settings"));
            AppendMenuW(menu, MF_SEPARATOR, UIntPtr.Zero, null);
            AppendMenuW(menu, MF_STRING, new UIntPtr(Register(model.OnQuit)), $"{S.T("Quit")} {AppChannel.Title}");

            GetCursorPos(out var pt);
            SetForegroundWindow(hwnd);
            var selected = TrackPopupMenuEx(menu, TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD, pt.X, pt.Y, hwnd, IntPtr.Zero);
            PostMessageW(hwnd, WM_NULL, IntPtr.Zero, IntPtr.Zero);

            if (selected != 0 && actions.TryGetValue(selected, out var callback))
            {
                callback();
            }
        }
        finally
        {
            DestroyMenu(menu);
        }
    }

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        if (added && hwnd != IntPtr.Zero)
        {
            var data = BuildNotifyData();
            Shell_NotifyIconW(NIM_DELETE, ref data);
            added = false;
        }
        if (hwnd != IntPtr.Zero)
        {
            DestroyWindow(hwnd);
            hwnd = IntPtr.Zero;
        }
        if (hIcon != IntPtr.Zero)
        {
            DestroyIcon(hIcon);
            hIcon = IntPtr.Zero;
        }
        UnregisterClassW(className, GetModuleHandleW(null));
    }

    private delegate IntPtr WndProcDelegate(IntPtr hwnd, uint msg, IntPtr wParam, IntPtr lParam);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct WNDCLASSEXW
    {
        public uint cbSize;
        public uint style;
        public WndProcDelegate lpfnWndProc;
        public int cbClsExtra;
        public int cbWndExtra;
        public IntPtr hInstance;
        public IntPtr hIcon;
        public IntPtr hCursor;
        public IntPtr hbrBackground;
        public string? lpszMenuName;
        public string lpszClassName;
        public IntPtr hIconSm;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct NOTIFYICONDATAW
    {
        public uint cbSize;
        public IntPtr hWnd;
        public uint uID;
        public uint uFlags;
        public uint uCallbackMessage;
        public IntPtr hIcon;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
        public string szTip;
        public uint dwState;
        public uint dwStateMask;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)]
        public string szInfo;
        public uint uTimeoutOrVersion;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)]
        public string szInfoTitle;
        public uint dwInfoFlags;
        public Guid guidItem;
        public IntPtr hBalloonIcon;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct POINT { public int X, Y; }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr GetModuleHandleW(string? lpModuleName);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern ushort RegisterClassExW(ref WNDCLASSEXW lpwcx);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool UnregisterClassW(string lpClassName, IntPtr hInstance);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr CreateWindowExW(
        uint dwExStyle, string lpClassName, string lpWindowName, uint dwStyle,
        int x, int y, int nWidth, int nHeight,
        IntPtr hWndParent, IntPtr hMenu, IntPtr hInstance, IntPtr lpParam);

    [DllImport("user32.dll")]
    private static extern bool DestroyWindow(IntPtr hWnd);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr DefWindowProcW(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern uint RegisterWindowMessageW(string lpString);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr LoadImageW(IntPtr hInst, string lpszName, uint uType, int cxDesired, int cyDesired, uint fuLoad);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr LoadIconW(IntPtr hInstance, IntPtr lpIconName);

    [DllImport("user32.dll")]
    private static extern bool DestroyIcon(IntPtr hIcon);

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern bool Shell_NotifyIconW(uint dwMessage, ref NOTIFYICONDATAW lpData);

    [DllImport("user32.dll")]
    private static extern IntPtr CreatePopupMenu();

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool AppendMenuW(IntPtr hMenu, uint uFlags, UIntPtr uIDNewItem, string? lpNewItem);

    [DllImport("user32.dll")]
    private static extern bool SetMenuDefaultItem(IntPtr hMenu, uint uItem, bool fByPos);

    [DllImport("user32.dll")]
    private static extern uint TrackPopupMenuEx(IntPtr hMenu, uint uFlags, int x, int y, IntPtr hWnd, IntPtr lptpm);

    [DllImport("user32.dll")]
    private static extern bool DestroyMenu(IntPtr hMenu);

    [DllImport("user32.dll")]
    private static extern bool GetCursorPos(out POINT lpPoint);

    [DllImport("user32.dll")]
    private static extern bool SetForegroundWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    private static extern bool PostMessageW(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);

    [DllImport("uxtheme.dll", EntryPoint = "#135")]
    private static extern int SetPreferredAppMode(int preferredAppMode);

    [DllImport("uxtheme.dll", EntryPoint = "#136")]
    private static extern void FlushMenuThemes();
}
