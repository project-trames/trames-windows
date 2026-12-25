// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI;
using Microsoft.UI.Composition.SystemBackdrops;
using Microsoft.UI.Text;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Microsoft.UI.Xaml.Shapes;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text.Json.Nodes;
using Windows.Graphics;
using Windows.System;
using Windows.UI;
using Path = System.IO.Path;

namespace Trames.WinUI;

internal sealed class LauncherWindow : Window
{
    private readonly BackendClient backend;
    private readonly ManagerPreferences preferences;
    private readonly SingleInstance? singleInstance;
    private readonly bool noTray;
    private readonly TrayIcon? trayIcon;
    private readonly CancellationTokenSource lifetime = new();
    private readonly IntPtr hwnd;

    // Shell layout elements
    private readonly Grid windowRoot = new();
    private readonly Grid titleBarRegion = new() { Height = 36 };
    private readonly Grid mainGrid = new();
    private readonly Border contentSurface = new();
    private readonly StackPanel brandRow = new();
    private readonly TextBlock sidebarEnvHeading = new();
    private readonly ListView environmentList = new() { SelectionMode = ListViewSelectionMode.Single };
    private readonly Button newEnvButton = new();
    private readonly Button networksNavButton = new();
    private readonly Button settingsNavButton = new();
    private readonly Button refreshButton = new();
    private readonly TextBlock backendStatusLabel = new();

    // Right pane elements
    private readonly Grid headerHost = new();
    private readonly Border tabBarHost = new();
    private readonly SelectorBar tabBar = new();
    private readonly SelectorBarItem tabOverview = new();
    private readonly SelectorBarItem tabConfig = new();
    private readonly SelectorBarItem tabFiles = new();
    private readonly SelectorBarItem tabInterop = new();
    private readonly SelectorBarItem tabActivity = new();
    private readonly ScrollViewer contentScroll = new()
    {
        HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
        VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
    };
    private readonly StackPanel contentCanvas = new()
    {
        Spacing = 18,
        MaxWidth = 860,
        HorizontalAlignment = HorizontalAlignment.Stretch,
    };
    private readonly Border footerBar = new();
    private readonly TextBlock footerStatusLabel = new();
    private readonly Button discardButton = new();
    private readonly Button saveButton = new();

    // Live state
    private ManagerSnapshot snapshot = new();
    private List<EnvironmentRow> rows = [];
    private readonly Dictionary<string, DraftState> drafts = new(StringComparer.Ordinal);
    private readonly HashSet<string> pendingRestart = new(StringComparer.Ordinal);
    private readonly Dictionary<string, ManagerJob> jobs = new(StringComparer.Ordinal);
    private readonly Dictionary<string, Process> presenters = new(StringComparer.Ordinal);
    private readonly Dictionary<string, FileSystemWatcher> watchers = new(StringComparer.OrdinalIgnoreCase);

    private string page = "env"; // "env" | "networks" | "settings"
    private int selectedTab;     // 0..4
    private string? selectedKey;
    private string? pendingSelectionName;
    private string? errorMessage;
    private bool rendering;
    private bool refreshing;
    private bool refreshAgain;
    private bool initialLoaded;
    private bool autoStartDone;
    private bool closingConfirmed;
    private bool isClosed;
    private int applications;
    private bool managerHidden;
    private TextBlock? activeActivityLog;
    private ScrollViewer? activeActivityScroll;
    private int watchRefreshPending;

    public LauncherWindow(
        BackendClient backend,
        SingleInstance? singleInstance = null,
        bool startInTray = false,
        bool noTray = false)
    {
        this.backend = backend;
        this.singleInstance = singleInstance;
        this.noTray = noTray;
        preferences = ManagerPreferences.Load();
        S.Chinese = preferences.IsChinese;
        selectedKey = preferences.SelectedEnvironment;
        hwnd = WinRT.Interop.WindowNative.GetWindowHandle(this);

        Title = AppChannel.Title;
        ConfigureWindowChrome();
        BuildShellLayout();
        ApplyTheme();

        if (!noTray)
        {
            try
            {
                trayIcon = new TrayIcon(AppChannel.Title, () => DispatcherQueue.TryEnqueue(ShowAndActivate), BuildTrayMenuModel);
            }
            catch (Exception ex)
            {
                TramesApplication.Log(ex);
            }
        }
        singleInstance?.ListenForWakeup(() => DispatcherQueue.TryEnqueue(ShowAndActivate));

        Content = windowRoot;

        windowRoot.ActualThemeChanged += (_, _) =>
        {
            if (isClosed) return;
            UpdateTitleBarColors();
            Render();
        };
        windowRoot.Loaded += async (_, _) =>
        {
            if (!initialLoaded)
            {
                initialLoaded = true;
                await RefreshAsync();
                await RunAutoStartEnvironmentsAsync();
                await CaptureIfRequestedAsync();
            }
        };
        if (startInTray)
        {
            // When launched hidden in tray (--tray), Loaded does not fire until first shown.
            // Kick off initial refresh & configured autostart right away on the UI dispatcher.
            DispatcherQueue.TryEnqueue(async () =>
            {
                if (!initialLoaded)
                {
                    initialLoaded = true;
                    await RefreshAsync();
                    await RunAutoStartEnvironmentsAsync();
                }
            });
        }
        Activated += (_, e) =>
        {
            if (e.WindowActivationState != WindowActivationState.Deactivated && initialLoaded && !refreshing && !HasTextInputFocus())
                _ = RefreshAsync();
        };
        AppWindow.Closing += OnWindowClosing;
        Closed += (_, _) =>
        {
            isClosed = true;
            trayIcon?.Dispose();
            DisposeWatchers();
            lifetime.Cancel();
        };

        // Ctrl+S shortcut for Check and Save
        var saveAccel = new KeyboardAccelerator { Key = VirtualKey.S, Modifiers = VirtualKeyModifiers.Control };
        saveAccel.Invoked += async (_, e) =>
        {
            e.Handled = true;
            if (page == "env" && CurrentDraft()?.HasChanges == true && !HasActiveWork(selectedKey))
                await SaveConfigurationAsync();
        };
        windowRoot.KeyboardAccelerators.Add(saveAccel);

        var newAccel = new KeyboardAccelerator { Key = VirtualKey.N, Modifiers = VirtualKeyModifiers.Control };
        newAccel.Invoked += async (_, e) => { e.Handled = true; await CreateEnvironmentAsync(); };
        windowRoot.KeyboardAccelerators.Add(newAccel);

        var refreshAccel = new KeyboardAccelerator { Key = VirtualKey.F5 };
        refreshAccel.Invoked += async (_, e) => { e.Handled = true; await RefreshAsync(); };
        windowRoot.KeyboardAccelerators.Add(refreshAccel);

        var refreshCtrlAccel = new KeyboardAccelerator { Key = VirtualKey.R, Modifiers = VirtualKeyModifiers.Control };
        refreshCtrlAccel.Invoked += async (_, e) => { e.Handled = true; await RefreshAsync(); };
        windowRoot.KeyboardAccelerators.Add(refreshCtrlAccel);

        var settingsAccel = new KeyboardAccelerator { Key = (VirtualKey)188, Modifiers = VirtualKeyModifiers.Control };
        settingsAccel.Invoked += (_, e) => { e.Handled = true; page = "settings"; Render(); };
        windowRoot.KeyboardAccelerators.Add(settingsAccel);

        Render();
    }

    private void ConfigureWindowChrome()
    {
        var scale = Math.Max(1.0, GetDpiForWindow(hwnd) / 96.0);
        var work = DisplayArea.GetFromWindowId(AppWindow.Id, DisplayAreaFallback.Primary).WorkArea;
        var width = Math.Min(work.Width, (int)Math.Round(1140 * scale));
        var height = Math.Min(work.Height, (int)Math.Round(770 * scale));
        AppWindow.Resize(new SizeInt32(width, height));

        if (AppWindow.Presenter is OverlappedPresenter presenter)
        {
            presenter.PreferredMinimumWidth = (int)Math.Round(900 * scale);
            presenter.PreferredMinimumHeight = (int)Math.Round(580 * scale);
        }

        var icoPath = Path.Combine(AppContext.BaseDirectory, "Assets", "Trames.ico");
        if (File.Exists(icoPath))
        {
            try { AppWindow.SetIcon(icoPath); }
            catch (Exception ex) { TramesApplication.Log(ex); }
        }

        try
        {
            SystemBackdrop = new MicaBackdrop { Kind = MicaKind.BaseAlt };
        }
        catch
        {
            // Fallback gracefully on systems without Mica support
        }

        ExtendsContentIntoTitleBar = true;
        SetTitleBar(titleBarRegion);
    }

    private void BuildShellLayout()
    {
        windowRoot.RowDefinitions.Add(new RowDefinition { Height = new GridLength(36) });
        windowRoot.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });

        // Draggable top titlebar strip (keeps caption buttons clean)
        titleBarRegion.Background = new SolidColorBrush(Colors.Transparent);
        Grid.SetRow(titleBarRegion, 0);
        windowRoot.Children.Add(titleBarRegion);

        mainGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(276) });
        mainGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        Grid.SetRow(mainGrid, 1);
        windowRoot.Children.Add(mainGrid);

        // Sidebar
        var sidebar = new Grid
        {
            Padding = new Thickness(14, 2, 14, 14),
            RowSpacing = 10,
        };
        sidebar.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto }); // Brand
        sidebar.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto }); // Environments label
        sidebar.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) }); // List
        sidebar.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto }); // New Environment
        sidebar.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto }); // Divider + Global Nav
        sidebar.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto }); // Refresh + Status

        brandRow.Orientation = Orientation.Horizontal;
        brandRow.Spacing = 10;
        brandRow.VerticalAlignment = VerticalAlignment.Center;
        brandRow.Margin = new Thickness(4, 0, 4, 8);
        Grid.SetRow(brandRow, 0);
        sidebar.Children.Add(brandRow);

        sidebarEnvHeading.FontSize = 11.5;
        sidebarEnvHeading.FontWeight = FontWeights.SemiBold;
        sidebarEnvHeading.Margin = new Thickness(6, 2, 6, 0);
        Grid.SetRow(sidebarEnvHeading, 1);
        sidebar.Children.Add(sidebarEnvHeading);

        environmentList.HorizontalAlignment = HorizontalAlignment.Stretch;
        environmentList.Padding = new Thickness(0);
        environmentList.Background = new SolidColorBrush(Colors.Transparent);
        AutomationProperties.SetAutomationId(environmentList, "EnvironmentList");
        environmentList.SelectionChanged += (_, _) =>
        {
            if (rendering) return;
            if (environmentList.SelectedItem is ListViewItem item && item.Tag is string key)
            {
                selectedKey = key;
                page = "env";
                preferences.SelectedEnvironment = key;
                preferences.Save();
                WatchRegistry();
                Render();
            }
        };
        Grid.SetRow(environmentList, 2);
        sidebar.Children.Add(environmentList);

        newEnvButton.HorizontalAlignment = HorizontalAlignment.Stretch;
        newEnvButton.HorizontalContentAlignment = HorizontalAlignment.Left;
        newEnvButton.Padding = new Thickness(12, 8, 12, 8);
        newEnvButton.CornerRadius = new CornerRadius(6);
        AutomationProperties.SetAutomationId(newEnvButton, "environment.new");
        newEnvButton.Click += async (_, _) => await CreateEnvironmentAsync();
        Grid.SetRow(newEnvButton, 3);
        sidebar.Children.Add(newEnvButton);

        var navGroup = new StackPanel { Spacing = 4, Margin = new Thickness(0, 4, 0, 4) };
        networksNavButton.HorizontalAlignment = HorizontalAlignment.Stretch;
        networksNavButton.HorizontalContentAlignment = HorizontalAlignment.Left;
        networksNavButton.Padding = new Thickness(12, 8, 12, 8);
        networksNavButton.CornerRadius = new CornerRadius(6);
        networksNavButton.BorderThickness = new Thickness(0);
        networksNavButton.Click += (_, _) => { page = "networks"; Render(); };

        AutomationProperties.SetAutomationId(settingsNavButton, "TramesSettings");
        settingsNavButton.HorizontalAlignment = HorizontalAlignment.Stretch;
        settingsNavButton.HorizontalContentAlignment = HorizontalAlignment.Left;
        settingsNavButton.Padding = new Thickness(12, 8, 12, 8);
        settingsNavButton.CornerRadius = new CornerRadius(6);
        settingsNavButton.BorderThickness = new Thickness(0);
        settingsNavButton.Click += (_, _) => { page = "settings"; Render(); };

        navGroup.Children.Add(networksNavButton);
        navGroup.Children.Add(settingsNavButton);
        Grid.SetRow(navGroup, 4);
        sidebar.Children.Add(navGroup);

        var sidebarBottom = new Grid { ColumnSpacing = 8, Margin = new Thickness(2, 4, 2, 0) };
        sidebarBottom.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        sidebarBottom.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

        backendStatusLabel.FontSize = 12;
        backendStatusLabel.VerticalAlignment = VerticalAlignment.Center;
        backendStatusLabel.TextTrimming = TextTrimming.CharacterEllipsis;
        backendStatusLabel.Margin = new Thickness(4, 0, 0, 0);
        AutomationProperties.SetAutomationId(backendStatusLabel, "BackendStatus");
        Grid.SetColumn(backendStatusLabel, 0);

        refreshButton.Padding = new Thickness(10, 5, 10, 6);
        refreshButton.CornerRadius = new CornerRadius(6);
        refreshButton.Click += async (_, _) => { errorMessage = null; await RefreshAsync(); };
        Grid.SetColumn(refreshButton, 1);

        sidebarBottom.Children.Add(backendStatusLabel);
        sidebarBottom.Children.Add(refreshButton);
        Grid.SetRow(sidebarBottom, 5);
        sidebar.Children.Add(sidebarBottom);

        Grid.SetColumn(sidebar, 0);
        mainGrid.Children.Add(sidebar);

        // Right layered content surface (Windows 11 Settings style)
        contentSurface.CornerRadius = new CornerRadius(8, 0, 0, 0);
        contentSurface.BorderThickness = new Thickness(1, 1, 0, 0);

        var rightGrid = new Grid();
        rightGrid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto }); // Header
        rightGrid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto }); // Tabs
        rightGrid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) }); // Scrollable body
        rightGrid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto }); // Sticky footer

        headerHost.Padding = new Thickness(28, 22, 28, 12);
        Grid.SetRow(headerHost, 0);
        rightGrid.Children.Add(headerHost);

        // 5-Tab SelectorBar
        tabOverview.Tag = 0;
        tabConfig.Tag = 1;
        tabFiles.Tag = 2;
        tabInterop.Tag = 3;
        tabActivity.Tag = 4;
        AutomationProperties.SetAutomationId(tabOverview, "TabOverview");
        AutomationProperties.SetAutomationId(tabConfig, "EnvironmentSettings");
        AutomationProperties.SetAutomationId(tabFiles, "TabFiles");
        AutomationProperties.SetAutomationId(tabInterop, "TabInterop");
        AutomationProperties.SetAutomationId(tabActivity, "TabActivity");

        tabBar.Items.Add(tabOverview);
        tabBar.Items.Add(tabConfig);
        tabBar.Items.Add(tabFiles);
        tabBar.Items.Add(tabInterop);
        tabBar.Items.Add(tabActivity);
        tabBar.SelectedItem = tabOverview;
        tabBar.SelectionChanged += (_, _) =>
        {
            if (rendering) return;
            if (tabBar.SelectedItem?.Tag is int idx)
            {
                selectedTab = idx;
                page = "env";
                Render();
            }
        };

        tabBarHost.Padding = new Thickness(22, 0, 22, 4);
        tabBarHost.BorderThickness = new Thickness(0, 0, 0, 1);
        tabBarHost.Child = tabBar;
        Grid.SetRow(tabBarHost, 1);
        rightGrid.Children.Add(tabBarHost);

        var scrollPadding = new Grid { Padding = new Thickness(28, 20, 28, 28) };
        scrollPadding.Children.Add(contentCanvas);
        contentScroll.Content = scrollPadding;
        Grid.SetRow(contentScroll, 2);
        rightGrid.Children.Add(contentScroll);

        // Sticky draft footer
        footerBar.Padding = new Thickness(24, 11, 24, 11);
        footerBar.BorderThickness = new Thickness(0, 1, 0, 0);
        var footerGrid = new Grid { ColumnSpacing = 12 };
        footerGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        footerGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        footerGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

        footerStatusLabel.FontSize = 12.5;
        footerStatusLabel.VerticalAlignment = VerticalAlignment.Center;
        footerStatusLabel.TextWrapping = TextWrapping.Wrap;
        Grid.SetColumn(footerStatusLabel, 0);

        discardButton.CornerRadius = new CornerRadius(6);
        discardButton.Padding = new Thickness(14, 6, 14, 7);
        discardButton.Click += (_, _) => DiscardConfiguration();
        Grid.SetColumn(discardButton, 1);

        saveButton.CornerRadius = new CornerRadius(6);
        saveButton.Padding = new Thickness(16, 6, 16, 7);
        if (Application.Current.Resources.TryGetValue("AccentButtonStyle", out var style) && style is Style s)
            saveButton.Style = s;
        saveButton.Click += async (_, _) => await SaveConfigurationAsync();
        Grid.SetColumn(saveButton, 2);

        footerGrid.Children.Add(footerStatusLabel);
        footerGrid.Children.Add(discardButton);
        footerGrid.Children.Add(saveButton);
        footerBar.Child = footerGrid;
        Grid.SetRow(footerBar, 3);
        rightGrid.Children.Add(footerBar);

        contentSurface.Child = rightGrid;
        Grid.SetColumn(contentSurface, 1);
        mainGrid.Children.Add(contentSurface);

        windowRoot.SizeChanged += (_, e) =>
        {
            var sideWidth = Math.Clamp(e.NewSize.Width * 0.24, 224, 300);
            mainGrid.ColumnDefinitions[0].Width = new GridLength(sideWidth);
        };
    }

    private void ApplyTheme()
    {
        windowRoot.RequestedTheme = preferences.Theme switch
        {
            "light" => ElementTheme.Light,
            "dark" => ElementTheme.Dark,
            _ => ElementTheme.Default,
        };
        UpdateTitleBarColors();
    }

    private void UpdateTitleBarColors()
    {
        if (isClosed || AppWindow?.TitleBar is null) return;
        var dark = Ui.IsDark(windowRoot);
        var darkMode = dark ? 1 : 0;
        _ = DwmSetWindowAttribute(hwnd, 20, ref darkMode, sizeof(int));

        var tb = AppWindow.TitleBar;
        tb.ButtonBackgroundColor = Colors.Transparent;
        tb.ButtonInactiveBackgroundColor = Colors.Transparent;
        tb.ButtonForegroundColor = dark ? Colors.White : Color.FromArgb(255, 24, 25, 28);
        tb.ButtonInactiveForegroundColor = dark ? Color.FromArgb(255, 140, 144, 152) : Color.FromArgb(255, 130, 135, 145);
        tb.ButtonHoverForegroundColor = dark ? Colors.White : Colors.Black;
        tb.ButtonHoverBackgroundColor = dark ? Color.FromArgb(24, 255, 255, 255) : Color.FromArgb(16, 0, 0, 0);
        tb.ButtonPressedBackgroundColor = dark ? Color.FromArgb(36, 255, 255, 255) : Color.FromArgb(28, 0, 0, 0);
    }

    // -------------------------------------------------------------------------
    // State helpers
    // -------------------------------------------------------------------------

    private EnvironmentRow? SelectedRow() =>
        rows.FirstOrDefault(r => r.Key == selectedKey);

    private DraftState? CurrentDraft() =>
        selectedKey is not null && drafts.TryGetValue(selectedKey, out var d) ? d : null;

    private DraftState EnsureDraft(EnvironmentRow row)
    {
        if (!drafts.TryGetValue(row.Key, out var d))
        {
            d = new DraftState { Revision = row.Revision };
            drafts[row.Key] = d;
        }
        return d;
    }

    private object? EffectiveValue(EnvironmentRow row, string path)
    {
        if (drafts.TryGetValue(row.Key, out var draft) && draft.Changes.TryGetValue(path, out var changed))
            return changed;
        return ManagerModelHelpers.UnwrapNode(ManagerModelHelpers.GetConfigNode(row.Config, path));
    }

    private void RecordChange(EnvironmentRow row, string path, object? value)
    {
        var draft = EnsureDraft(row);
        var original = ManagerModelHelpers.UnwrapNode(ManagerModelHelpers.GetConfigNode(row.Config, path));
        if (Equals(ManagerModelHelpers.FormatValue(original), ManagerModelHelpers.FormatValue(value)) &&
            (original is null) == (value is null))
        {
            draft.Changes.Remove(path);
        }
        else
        {
            draft.Changes[path] = value;
        }
        UpdateFooter();
    }

    private bool HasActiveWork(string? key) =>
        key is not null && jobs.TryGetValue(key, out var job) && !job.IsComplete;

    private ManagerJob? LatestJobFor(EnvironmentRow row)
    {
        if (jobs.TryGetValue(row.Key, out var direct) && !direct.IsQuiet) return direct;
        if (jobs.TryGetValue("create:" + row.Name, out var createJob)) return createJob;
        return jobs.Values
            .Where(j => !j.IsQuiet && j.EnvironmentName == row.Name)
            .OrderByDescending(j => j.StartedAt)
            .FirstOrDefault();
    }

    private void MergeCreationTasks()
    {
        foreach (var job in jobs.Values.Where(j => j.IsCreateTask && (!j.IsComplete || j.ExitCode != 0)))
        {
            if (rows.Any(r => r.Name == job.EnvironmentName)) continue;
            rows.Add(new EnvironmentRow
            {
                Uuid = "",
                Name = job.EnvironmentName,
                Distribution = "linux",
                RawPath = job.Key,
                Running = false,
                IsCreatingPlaceholder = !job.IsComplete,
                Error = job.IsComplete ? job.Output : null,
            });
        }
    }

    // -------------------------------------------------------------------------
    // Registry FileSystemWatcher
    // -------------------------------------------------------------------------

    private void WatchRegistry()
    {
        var paths = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var reg = snapshot.RegistryDisplay;
        if (Directory.Exists(reg)) paths[reg] = "*";
        var envDir = Path.Combine(reg, "environments");
        if (Directory.Exists(envDir)) paths[envDir] = "*";
        var selected = SelectedRow();
        if (selected is not null && Directory.Exists(selected.DisplayPath))
            paths[selected.DisplayPath] = "*";

        // The CLI can start an unselected environment. Watch the actual
        // scene sockets, including those bound by a Guest monitor after boot.
        foreach (var row in rows)
        {
            if (string.IsNullOrEmpty(row.Control)) continue;
            var dir = Path.GetDirectoryName(BackendClient.StripExtendedPrefix(row.Control));
            if (!string.IsNullOrEmpty(dir) && Directory.Exists(dir)) paths.TryAdd(dir, "*.gui");
        }
        foreach (var dir in watchers.Keys.Where(d => !paths.ContainsKey(d)).ToArray())
        {
            watchers[dir].Dispose();
            watchers.Remove(dir);
        }
        foreach (var (dir, filter) in paths)
        {
            if (watchers.ContainsKey(dir)) continue;
            try
            {
                var watcher = new FileSystemWatcher(dir, filter)
                {
                    NotifyFilter = NotifyFilters.FileName | NotifyFilters.DirectoryName | NotifyFilters.LastWrite,
                    IncludeSubdirectories = false,
                };
                FileSystemEventHandler onFs = (_, _) => ScheduleWatchRefresh();
                RenamedEventHandler onRename = (_, _) => ScheduleWatchRefresh();
                watcher.Changed += onFs;
                watcher.Created += onFs;
                watcher.Deleted += onFs;
                watcher.Renamed += onRename;
                watcher.Error += (_, _) => ScheduleWatchRefresh();
                watcher.EnableRaisingEvents = true;
                watchers.Add(dir, watcher);
            }
            catch (Exception ex)
            {
                TramesApplication.Log(ex);
            }
        }
    }

    private void ScheduleWatchRefresh()
    {
        // Coalesce bursts with a trailing refresh. A dropped final event
        // used to leave the tray without a presenter until the next click.
        if (Interlocked.Exchange(ref watchRefreshPending, 1) != 0) return;
        DispatcherQueue.TryEnqueue(async () =>
        {
            try { await Task.Delay(350, lifetime.Token); }
            catch (OperationCanceledException) { return; }
            Interlocked.Exchange(ref watchRefreshPending, 0);
            if (isClosed) return;
            if (windowRoot.XamlRoot is { } root && FocusManager.GetFocusedElement(root) is TextBox)
            {
                // Keep a configuration draft intact while attaching windows.
                try { UpdatePresenters((await backend.SnapshotAsync(lifetime.Token)).Environments); }
                catch (OperationCanceledException) { }
                catch (Exception ex) { TramesApplication.Log(ex); }
                return;
            }
            await RefreshAsync();
        });
    }

    private void DisposeWatchers()
    {
        foreach (var w in watchers.Values)
        {
            try { w.EnableRaisingEvents = false; w.Dispose(); }
            catch { }
        }
        watchers.Clear();
    }

    // -------------------------------------------------------------------------
    // Backend orchestration
    // -------------------------------------------------------------------------

    private bool HasTextInputFocus()
    {
        if (windowRoot.XamlRoot is null) return false;
        var focused = FocusManager.GetFocusedElement(windowRoot.XamlRoot);
        return focused is TextBox or NumberBox;
    }

    private void UpdatePresenters(IEnumerable<EnvironmentRow> environments)
    {
        if (isClosed) return;
        foreach (var row in environments.Where(r =>
            r.Running && !string.IsNullOrEmpty(r.Control) &&
            ManagerModelHelpers.UnwrapNode(ManagerModelHelpers.GetConfigNode(r.Config, "display.windows")) is not false))
        {
            if (!presenters.TryGetValue(row.Uuid, out var existing) || existing.HasExited)
            {
                existing?.Dispose();
                presenters[row.Uuid] = Program.StartPresenter(row.Control!);
            }
        }
        foreach (var stopped in presenters.Keys.Where(id => !environments.Any(r =>
            r.Uuid == id && r.Running &&
            ManagerModelHelpers.UnwrapNode(ManagerModelHelpers.GetConfigNode(r.Config, "display.windows")) is not false)).ToArray())
        {
            presenters[stopped].Dispose();
            presenters.Remove(stopped);
        }
    }

    private async Task RefreshAsync()
    {
        if (refreshing) { refreshAgain = true; return; }
        refreshing = true;
        refreshButton.IsEnabled = false;
        try
        {
            snapshot = await backend.SnapshotAsync(lifetime.Token);
            rows = [.. snapshot.Environments];
            MergeCreationTasks();

            UpdatePresenters(rows);

            if (!string.IsNullOrEmpty(pendingSelectionName))
            {
                var created = rows.FirstOrDefault(r => r.Name == pendingSelectionName && r.HasConfig);
                if (created is not null)
                {
                    selectedKey = created.Key;
                    pendingSelectionName = null;
                    preferences.SelectedEnvironment = selectedKey;
                    preferences.Save();
                }
            }

            if (SelectedRow() is null && rows.Count > 0)
            {
                var preferred = rows.FirstOrDefault(r => r.Name == snapshot.DefaultEnvironment) ?? rows[0];
                selectedKey = preferred.Key;
            }

            WatchRegistry();
            if (!HasTextInputFocus())
            {
                var scrollOffset = contentScroll.VerticalOffset;
                Render();
                if (scrollOffset > 0)
                    DispatcherQueue.TryEnqueue(() => contentScroll.ChangeView(null, scrollOffset, null, disableAnimation: true));
            }
            await Capture.SaveAsync(windowRoot, "launcher");
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            errorMessage = ex.Message;
            TramesApplication.Log(ex);
            Render();
        }
        finally
        {
            refreshing = false;
            refreshButton.IsEnabled = true;
            if (refreshAgain)
            {
                refreshAgain = false;
                _ = RefreshAsync();
            }
        }
    }

    private async Task<bool> RunJobAsync(
        string ownerKey,
        string envName,
        string title,
        IReadOnlyList<string> args,
        bool switchToActivity = true,
        bool isCreate = false,
        string? input = null)
    {
        if (HasActiveWork(ownerKey))
        {
            await ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Operation failed"), S.T("Another operation is running for this environment."));
            return false;
        }

        var job = new ManagerJob
        {
            Key = ownerKey,
            EnvironmentName = envName,
            Title = title,
            IsQuiet = false,
            IsCreateTask = isCreate,
        };
        jobs[ownerKey] = job;

        if (isCreate)
        {
            selectedKey = ownerKey;
            MergeCreationTasks();
        }
        if (switchToActivity && selectedKey == ownerKey)
        {
            page = "env";
            selectedTab = 4;
        }
        Render();

        try
        {
            await backend.RunAsync(args, line =>
            {
                job.AppendLine(line);
                DispatcherQueue.TryEnqueue(() =>
                {
                    if (activeActivityLog is not null && selectedKey == ownerKey && selectedTab == 4)
                    {
                        activeActivityLog.Foreground = Ui.ThemeBrush("TextPrimary", windowRoot);
                        activeActivityLog.Text = job.Output;
                        activeActivityScroll?.ChangeView(null, activeActivityScroll.ScrollableHeight, null);
                    }
                });
            }, lifetime.Token, input: input, streamStderr: true);

            job.ExitCode = 0;
            job.IsComplete = true;
            errorMessage = null;
            return true;
        }
        catch (OperationCanceledException)
        {
            job.ExitCode = -1;
            job.IsComplete = true;
            return false;
        }
        catch (Exception ex)
        {
            job.AppendLine(ex.Message);
            job.ExitCode = 1;
            job.IsComplete = true;
            errorMessage = ex.Message;
            TramesApplication.Log(ex);
            await RefreshAsync();
            if (windowRoot.XamlRoot is null)
            {
                ShowAndActivate();
                for (var attempt = 0; attempt < 20 && windowRoot.XamlRoot is null; attempt++)
                    await Task.Delay(50);
            }
            if (windowRoot.XamlRoot is not null)
                await ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Operation failed"), ex.Message);
            return false;
        }
        finally
        {
            if (job.ExitCode == 0 || job.ExitCode == -1)
                await RefreshAsync();
        }
    }

    // -------------------------------------------------------------------------
    // Render pipeline
    // -------------------------------------------------------------------------

    private void Render()
    {
        rendering = true;
        activeActivityLog = null;
        activeActivityScroll = null;
        try
        {
            RenderSidebar();

            contentSurface.Background = Ui.ThemeBrush("ContentSurface", windowRoot);
            contentSurface.BorderBrush = Ui.ThemeBrush("CardBorder", windowRoot);
            tabBarHost.BorderBrush = Ui.ThemeBrush("Divider", windowRoot);
            footerBar.Background = Ui.ThemeBrush("FooterSurface", windowRoot);
            footerBar.BorderBrush = Ui.ThemeBrush("Divider", windowRoot);

            headerHost.Children.Clear();
            contentCanvas.Children.Clear();

            tabOverview.Text = S.T("Overview");
            tabConfig.Text = S.T("Configuration");
            tabFiles.Text = S.T("Files and Sharing");
            tabInterop.Text = S.T("Host Interop");
            tabActivity.Text = S.T("Activity");

            tabBarHost.Visibility = page == "env" && SelectedRow()?.HasConfig == true
                ? Visibility.Visible
                : Visibility.Collapsed;

            if (page == "networks")
            {
                RenderNetworksPage();
            }
            else if (page == "settings")
            {
                RenderSettingsPage();
            }
            else
            {
                RenderEnvironmentPage();
            }

            UpdateFooter();
        }
        finally
        {
            rendering = false;
        }
    }

    private void RenderSidebar()
    {
        // Brand header
        brandRow.Children.Clear();
        var pngPath = Path.Combine(AppContext.BaseDirectory, "Assets", "Trames.png");
        if (File.Exists(pngPath))
        {
            brandRow.Children.Add(new Image
            {
                Source = new BitmapImage(new Uri(pngPath)),
                Width = 28,
                Height = 28,
                Stretch = Stretch.UniformToFill,
                VerticalAlignment = VerticalAlignment.Center,
            });
        }
        brandRow.Children.Add(Ui.Label("Trames", 17, semiBold: true, scope: windowRoot, wrap: false));
        if (AppChannel.Name == "dev")
        {
            brandRow.Children.Add(Ui.Badge("Dev", highlight: true, scope: windowRoot));
        }

        sidebarEnvHeading.Text = S.T("Environments").ToUpperInvariant();
        sidebarEnvHeading.Foreground = Ui.ThemeBrush("TextTertiary", windowRoot);

        // Environment list items
        environmentList.Items.Clear();
        ListViewItem? itemToSelect = null;
        foreach (var row in rows)
        {
            var isDefault = !string.IsNullOrEmpty(snapshot.DefaultEnvironment) && row.Name == snapshot.DefaultEnvironment;
            var subtitle = isDefault ? $"{S.T("Default")} · {row.SystemSummary}" : row.SystemSummary;

            var grid = new Grid
            {
                ColumnSpacing = 10,
                Padding = new Thickness(4, 7, 6, 7),
            };
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            var iconWell = new Border
            {
                Width = 28,
                Height = 28,
                CornerRadius = new CornerRadius(6),
                Background = Ui.ThemeBrush("IconWell", windowRoot),
                VerticalAlignment = VerticalAlignment.Center,
                Child = Ui.Glyph(row.Type == "android" ? "\uE8EA" : "\uE756", 13.5, Ui.ThemeBrush("TextSecondary", windowRoot)),
            };
            Grid.SetColumn(iconWell, 0);
            grid.Children.Add(iconWell);

            var textStack = new StackPanel { Spacing = 1, VerticalAlignment = VerticalAlignment.Center };
            textStack.Children.Add(Ui.Label(row.Name, 13.5, semiBold: true, scope: windowRoot, wrap: false));
            textStack.Children.Add(Ui.Label(subtitle, 11.5, secondary: true, scope: windowRoot, wrap: false));
            Grid.SetColumn(textStack, 1);
            grid.Children.Add(textStack);

            var dotColor = row.Running
                ? new SolidColorBrush(Ui.RunningGreen)
                : (row.IsCreatingPlaceholder || !row.HasConfig)
                    ? new SolidColorBrush(Ui.WarningAmber)
                    : Ui.ThemeBrush("StoppedDot", windowRoot);

            var dot = new Ellipse
            {
                Width = 8,
                Height = 8,
                Fill = dotColor,
                VerticalAlignment = VerticalAlignment.Center,
            };
            Grid.SetColumn(dot, 2);
            grid.Children.Add(dot);

            var item = new ListViewItem
            {
                Content = grid,
                Tag = row.Key,
                HorizontalContentAlignment = HorizontalAlignment.Stretch,
                Padding = new Thickness(4, 1, 4, 1),
                MinHeight = 52,
            };
            AutomationProperties.SetName(item, row.Name);
            environmentList.Items.Add(item);
            if (page == "env" && row.Key == selectedKey) itemToSelect = item;
        }
        environmentList.SelectedItem = itemToSelect;

        // New Environment button
        var newContent = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 9 };
        newContent.Children.Add(Ui.Glyph("\uE710", 13.5, Ui.ThemeBrush("TextPrimary", windowRoot)));
        newContent.Children.Add(Ui.Label(S.T("New Environment…"), 13.5, scope: windowRoot, wrap: false));
        AutomationProperties.SetName(newEnvButton, S.T("New Environment…"));
        newEnvButton.Content = newContent;
        newEnvButton.Background = Ui.ThemeBrush("CardBackground", windowRoot);
        newEnvButton.BorderBrush = Ui.ThemeBrush("CardBorder", windowRoot);
        newEnvButton.BorderThickness = new Thickness(1);

        // Global nav buttons
        StyleNavButton(networksNavButton, "\uE968", S.T("Networks"), page == "networks");
        StyleNavButton(settingsNavButton, "\uE713", S.T("Trames Settings"), page == "settings");

        // Refresh button & status
        var refreshContent = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6 };
        refreshContent.Children.Add(Ui.Glyph("\uE72C", 12.5, Ui.ThemeBrush("TextSecondary", windowRoot)));
        refreshContent.Children.Add(Ui.Label(S.T("Refresh"), 12, secondary: true, scope: windowRoot, wrap: false));
        refreshButton.Content = refreshContent;

        var runningCount = rows.Count(r => r.Running);
        var countText = S.EnvCountStatus(rows.Count, runningCount);
        backendStatusLabel.Text = errorMessage is not null ? errorMessage : countText;
        backendStatusLabel.Foreground = errorMessage is not null
            ? new SolidColorBrush(Ui.ErrorRed)
            : Ui.ThemeBrush("TextSecondary", windowRoot);
        trayIcon?.UpdateTooltip($"{AppChannel.Title} — {countText}");
    }

    private void StyleNavButton(Button button, string glyph, string label, bool active)
    {
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 9 };
        row.Children.Add(Ui.Glyph(glyph, 14, Ui.ThemeBrush(active ? "TextPrimary" : "TextSecondary", windowRoot)));
        row.Children.Add(Ui.Label(label, 13.5, secondary: !active, semiBold: active, scope: windowRoot, wrap: false));
        AutomationProperties.SetName(button, label);
        button.Content = row;
        button.Background = active ? Ui.ThemeBrush("NavActive", windowRoot) : new SolidColorBrush(Colors.Transparent);
    }

    // -------------------------------------------------------------------------
    // Page Header helper
    // -------------------------------------------------------------------------

    private void RenderHeader(string title, string subtitle, UIElement? statusBadge, IEnumerable<UIElement> actions)
    {
        var grid = new Grid { ColumnSpacing = 16 };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

        var left = new StackPanel { Spacing = 4, VerticalAlignment = VerticalAlignment.Center };
        var titleLine = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10 };
        titleLine.Children.Add(Ui.Label(title, 24, semiBold: true, scope: windowRoot, wrap: false));
        if (statusBadge is not null) titleLine.Children.Add(statusBadge);
        left.Children.Add(titleLine);
        left.Children.Add(Ui.Label(subtitle, 12.5, secondary: true, scope: windowRoot));
        Grid.SetColumn(left, 0);
        grid.Children.Add(left);

        var right = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 8,
            VerticalAlignment = VerticalAlignment.Center,
        };
        foreach (var action in actions) right.Children.Add(action);
        Grid.SetColumn(right, 1);
        grid.Children.Add(right);

        headerHost.Children.Add(grid);
    }

    // -------------------------------------------------------------------------
    // Environment Page + 5 Tabs
    // -------------------------------------------------------------------------

    private void RenderEnvironmentPage()
    {
        var row = SelectedRow();
        if (row is null)
        {
            RenderHeader(
                S.T("Your environments"),
                S.T("Create an environment from Linux or a custom amd64 rootfs."),
                null,
                []);

            var emptyCard = Ui.CardGroup([
                Ui.SettingRow(
                    S.T("New Environment"),
                    S.T("Create an environment from Linux or a custom amd64 rootfs."),
                    MakeCreateCta(),
                    windowRoot,
                    "\uE756"),
            ], windowRoot);
            contentCanvas.Children.Add(emptyCard);
            RenderActiveTasksSection();
            return;
        }

        var busy = HasActiveWork(row.Key);
        var actions = new List<UIElement>();

        if (row.Running)
        {
            var openTerm = Ui.IconTextButton("\uE756", S.T("Open Terminal"), accent: true, automationId: "OpenTerminal");
            openTerm.IsEnabled = !busy && row.HasConfig;
            openTerm.Click += (_, _) => OpenPreferredTerminal(row);
            actions.Add(openTerm);

            var stopBtn = Ui.IconTextButton("\uE71A", S.T("Stop"), accent: false, automationId: "StopEnvironment");
            stopBtn.IsEnabled = !busy;
            stopBtn.Click += async (_, _) => await StopEnvironmentAsync(row);
            actions.Add(stopBtn);
        }
        else
        {
            var startBtn = Ui.IconTextButton("\uE768", S.T("Start Environment"), accent: true, automationId: "StartEnvironment");
            startBtn.IsEnabled = !busy && row.HasConfig;
            startBtn.Click += async (_, _) => await StartEnvironmentAsync(row);
            actions.Add(startBtn);
        }

        actions.Add(BuildMoreDropdown(row, busy));

        var pill = Ui.StatusPill(row.Running, row.IsCreatingPlaceholder || !row.HasConfig, row.StateLabel, windowRoot);
        var headerSubtitle = row.HasConfig ? $"{row.SystemSummary} · amd64" : row.SystemSummary;
        RenderHeader(row.Name, headerSubtitle, pill, actions);

        if (row.IsCreatingPlaceholder || (!row.HasConfig && LatestJobFor(row) is not null))
        {
            RenderActivityTab(row);
            return;
        }
        if (!row.HasConfig)
        {
            var openEditorBtn = new Button { Content = S.T("Open Configuration in Editor") };
            openEditorBtn.Click += async (_, _) => await OpenInEditorAsync(row);
            contentCanvas.Children.Add(Ui.CardGroup([
                Ui.SettingRow(S.T("Configuration needs attention."), row.Error ?? "", openEditorBtn, windowRoot, "\uE7BA", selectableHelp: true),
            ], windowRoot));
            return;
        }

        // Sync tabBar selection
        var desiredItem = selectedTab switch
        {
            1 => tabConfig,
            2 => tabFiles,
            3 => tabInterop,
            4 => tabActivity,
            _ => tabOverview,
        };
        if (tabBar.SelectedItem != desiredItem) tabBar.SelectedItem = desiredItem;

        switch (selectedTab)
        {
            case 0: RenderOverviewTab(row); break;
            case 1: RenderConfigurationTab(row); break;
            case 2: RenderFilesTab(row); break;
            case 3: RenderInteropTab(row); break;
            default: RenderActivityTab(row); break;
        }
    }

    private Button MakeCreateCta()
    {
        var btn = Ui.IconTextButton("\uE710", S.T("New Environment…"), accent: true);
        btn.Click += async (_, _) => await CreateEnvironmentAsync();
        return btn;
    }

    private DropDownButton BuildMoreDropdown(EnvironmentRow row, bool busy)
    {
        var flyout = new MenuFlyout();

        if (row.Running && row.HasConfig)
        {
            var restart = new MenuFlyoutItem { Text = $"{S.T("Restart")} · {row.NextKernel}", Icon = Ui.Glyph("\uE777", 14), IsEnabled = !busy };
            AutomationProperties.SetAutomationId(restart, "RestartEnvironment");
            restart.Click += async (_, _) => await RestartEnvironmentAsync(row);
            flyout.Items.Add(restart);

            var wtItem = new MenuFlyoutItem { Text = S.T("Open Windows Terminal"), Icon = Ui.Glyph("\uE756", 14) };
            wtItem.Click += (_, _) => LaunchConsoleTerminal(row, preferWt: true);
            flyout.Items.Add(wtItem);

            var footItem = new MenuFlyoutItem { Text = S.T("Open Wayland Terminal (foot)"), Icon = Ui.Glyph("\uE737", 14) };
            footItem.Click += (_, _) => LaunchWaylandApp(row, "/usr/bin/foot");
            flyout.Items.Add(footItem);

            var runAppItem = new MenuFlyoutItem { Text = S.T("Run App…"), Icon = Ui.Glyph("\uE768", 14) };
            runAppItem.Click += async (_, _) => await PromptAndRunAppAsync(row);
            flyout.Items.Add(runAppItem);

            flyout.Items.Add(new MenuFlyoutSeparator());
        }

        if (!row.Running && row.HasConfig)
        {
            var importItem = new MenuFlyoutItem { Text = S.T("Import File…"), Icon = Ui.Glyph("\uE896", 14), IsEnabled = !busy };
            importItem.Click += async (_, _) => await ImportFileAsync(row);
            flyout.Items.Add(importItem);
            var backup = new MenuFlyoutItem { Text = S.T("Back up environment…"), Icon = Ui.Glyph("\uE74E", 14), IsEnabled = !busy };
            backup.Click += async (_, _) =>
            {
                var folder = await ManagerDialogs.PickFolderAsync(hwnd);
                if (string.IsNullOrEmpty(folder)) return;
                var destination = Path.Combine(folder, $"{row.Name}-{DateTime.Now:yyyyMMdd-HHmmss}.tar.gz");
                if (await RunJobAsync(row.Key, row.Name, S.T("Backing up environment…"),
                    ["env", "backup", row.RawPath, destination], switchToActivity: false))
                    await ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Backup saved"), destination);
            };
            flyout.Items.Add(backup);
            flyout.Items.Add(new MenuFlyoutSeparator());
        }

        if (row.HasConfig)
        {
            var tomlItem = new MenuFlyoutItem { Text = S.T("View TOML"), Icon = Ui.Glyph("\uE943", 14) };
            tomlItem.Click += async (_, _) => await ShowTomlPreviewAsync(row);
            flyout.Items.Add(tomlItem);

            var editItem = new MenuFlyoutItem { Text = S.T("Open in Editor"), Icon = Ui.Glyph("\uE70F", 14) };
            editItem.Click += async (_, _) => await OpenInEditorAsync(row);
            flyout.Items.Add(editItem);
        }

        var exploreItem = new MenuFlyoutItem { Text = S.T("Show Configuration in Explorer"), Icon = Ui.Glyph("\uE8B7", 14) };
        exploreItem.Click += (_, _) => BackendClient.RevealInExplorer(row.DisplayPath, selectTarget: false);
        flyout.Items.Add(exploreItem);

        var logItem = new MenuFlyoutItem { Text = S.T("Open Resident Log"), Icon = Ui.Glyph("\uE9F9", 14) };
        logItem.Click += async (_, _) => await OpenResidentLogAsync(row);
        flyout.Items.Add(logItem);

        flyout.Items.Add(new MenuFlyoutSeparator());

        var doctorItem = new MenuFlyoutItem { Text = S.T("Diagnostics"), Icon = Ui.Glyph("\uE9D9", 14) };
        doctorItem.Click += async (_, _) => await ShowDiagnosticsAsync();
        flyout.Items.Add(doctorItem);

        if (!row.IsCreatingPlaceholder && !string.IsNullOrEmpty(row.Uuid))
        {
            flyout.Items.Add(new MenuFlyoutSeparator());
            var delete = new MenuFlyoutItem
            {
                Text = S.T("Delete environment…"), Icon = Ui.Glyph("\uE74D", 14),
                IsEnabled = !busy && !row.Running,
            };
            AutomationProperties.SetAutomationId(delete, "environment.delete");
            delete.Click += async (_, _) =>
            {
                if (!await ManagerDialogs.ConfirmAsync(windowRoot, S.T("Delete environment…"),
                    $"{row.Name}\n\n{S.T("This permanently deletes the environment, its files and settings. This cannot be undone.")}",
                    S.T("Delete"), primaryAccent: false)) return;
                if (!await RunJobAsync(row.Key, row.Name, S.T("Deleting environment…"),
                    ["env", "remove", row.RawPath], switchToActivity: false)) return;
                drafts.Remove(row.Key);
                pendingRestart.Remove(row.Key);
                jobs.Remove(row.Key);
                if (selectedKey == row.Key) selectedKey = rows.FirstOrDefault(r => r.Key != row.Key)?.Key;
                if (preferences.SelectedEnvironment == row.Key) preferences.SelectedEnvironment = selectedKey;
                preferences.AutoStartEnvironments.RemoveAll(id => string.Equals(id, row.Uuid, StringComparison.OrdinalIgnoreCase));
                preferences.Save();
                Render();
            };
            flyout.Items.Add(delete);
        }

        return new DropDownButton
        {
            Content = S.T("More…"),
            Flyout = flyout,
            Padding = new Thickness(12, 6, 12, 7),
            CornerRadius = new CornerRadius(6),
        };
    }

    // --- Tab 0: Overview ---

    private void RenderOverviewTab(EnvironmentRow row)
    {
        var summaryFields = new (string Path, string TitleKey)[]
        {
            ("resources.cpus", "CPU cores"),
            ("resources.memory", "Memory"),
            ("network.mode", "Network mode"),
            ("boot.mode", "Boot mode"),
            ("components.vulkan", "Vulkan GPU"),
        };

        var summaryRows = summaryFields.Select(f =>
        {
            var val = ManagerModelHelpers.UnwrapNode(ManagerModelHelpers.GetConfigNode(row.Config, f.Path));
            var display = ManagerModelHelpers.FormatDisplayValue(f.Path, val);
            return Ui.SettingRow(
                S.T(f.TitleKey),
                null,
                Ui.Label(display, 13.5, secondary: false, semiBold: false, scope: windowRoot),
                windowRoot,
                Ui.GlyphForField(f.Path),
                compact: true);
        }).ToArray();

        contentCanvas.Children.Add(Ui.Section(
            S.T("Saved configuration"),
            Ui.CardGroup(summaryRows, windowRoot),
            windowRoot,
            S.T("Memory is allocated on demand. Saved settings apply at the next environment start.")));

        // Configuration source card
        var viewTomlBtn = new Button { Content = S.T("View TOML"), CornerRadius = new CornerRadius(6) };
        viewTomlBtn.Click += async (_, _) => await ShowTomlPreviewAsync(row);
        var openEdBtn = new Button { Content = S.T("Open in Editor"), CornerRadius = new CornerRadius(6) };
        openEdBtn.Click += async (_, _) => await OpenInEditorAsync(row);
        var sourceActions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        sourceActions.Children.Add(viewTomlBtn);
        sourceActions.Children.Add(openEdBtn);

        contentCanvas.Children.Add(Ui.Section(
            S.T("Configuration source"),
            Ui.CardGroup([
                Ui.SettingRow(
                    row.Source == "host" ? S.T("Host env.toml") : S.T("Guest /etc/trames/env.toml"),
                    S.T(row.SourceNote),
                    sourceActions,
                    windowRoot,
                    "\uE943"),
            ], windowRoot),
            windowRoot));

        // Terminal & applications card
        var newTermBtn = Ui.IconTextButton("\uE756", S.T("New Terminal"));
        newTermBtn.IsEnabled = row.Running && !HasActiveWork(row.Key);
        newTermBtn.Click += (_, _) => LaunchConsoleTerminal(row, preferWt: preferences.Terminal != "conhost");

        var runAppBtn = Ui.IconTextButton("\uE737", S.T("Run App…"));
        runAppBtn.IsEnabled = row.Running && !HasActiveWork(row.Key);
        runAppBtn.Click += async (_, _) => await PromptAndRunAppAsync(row);

        var footBtn = new Button { Content = S.T("Wayland Terminal (foot)"), CornerRadius = new CornerRadius(6) };
        footBtn.IsEnabled = row.Running && !HasActiveWork(row.Key);
        footBtn.Click += (_, _) => LaunchWaylandApp(row, "/usr/bin/foot");

        var appButtons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        appButtons.Children.Add(footBtn);
        appButtons.Children.Add(runAppBtn);

        contentCanvas.Children.Add(Ui.Section(
            S.T("Terminal and applications"),
            Ui.CardGroup([
                Ui.SettingRow(
                    S.T("Windows Terminal"),
                    S.T("Open an interactive Linux shell in Windows Terminal (or system console)."),
                    newTermBtn,
                    windowRoot,
                    "\uE756"),
                Ui.SettingRow(
                    S.T("Linux graphical applications"),
                    S.T("Run a Wayland application in its own native Windows window."),
                    appButtons,
                    windowRoot,
                    "\uE737"),
            ], windowRoot),
            windowRoot));

        RenderActiveTasksSection();
    }

    // --- Tab 1: Configuration ---

    private void RenderConfigurationTab(EnvironmentRow row)
    {
        var topNote = row.Source == "host"
            ? row.ProfilePath ?? Path.Combine(row.DisplayPath, "env.toml")
            : S.T("The guest profile is cached at last start. Saving creates an explicit host profile.");

        var topBar = new StackPanel { Spacing = 10 };
        topBar.Children.Add(Ui.Label(topNote, 12, secondary: true, scope: windowRoot, selectable: true));

        var toolbar = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        var viewToml = Ui.IconTextButton("\uE943", S.T("View TOML"));
        viewToml.Click += async (_, _) => await ShowTomlPreviewAsync(row);
        var openEd = Ui.IconTextButton("\uE70F", S.T("Open in Editor"));
        openEd.Click += async (_, _) => await OpenInEditorAsync(row);
        toolbar.Children.Add(viewToml);
        toolbar.Children.Add(openEd);
        topBar.Children.Add(toolbar);
        contentCanvas.Children.Add(topBar);

        contentCanvas.Children.Add(Ui.CardGroup([
            Ui.SettingRow(S.T("Startup kernel"), row.Running ? $"{S.T("Running kernel")} · {row.CurrentKernel}" : S.T("Next start"),
                KernelButton(row), windowRoot, "\uE950")], windowRoot));

        // Group fields by section preserving backend order
        var sections = new List<(string Section, List<FieldDescriptor> Fields)>();
        foreach (var field in snapshot.Fields)
        {
            if (field.Path == "network.publish") continue;
            if (row.Type == "android" && field.Path.StartsWith("session.", StringComparison.Ordinal))
                continue;
            var group = sections.FirstOrDefault(s => s.Section == field.Section);
            if (group.Fields is null)
            {
                group = (field.Section, new List<FieldDescriptor>());
                sections.Add(group);
            }
            group.Fields.Add(field);
        }

        foreach (var (sectionKey, fields) in sections)
        {
            var settingRows = new List<UIElement>();
            foreach (var field in fields)
            {
                var control = BuildFieldControl(row, field);
                if (HasActiveWork(row.Key) && control is Control editor) editor.IsEnabled = false;
                settingRows.Add(Ui.SettingRow(
                    S.T(field.Title),
                    field.Path == "boot.mode" ? ManagerModelHelpers.BootHelp(row.Distribution) : string.IsNullOrEmpty(field.Help) ? null : S.T(field.Help),
                    control,
                    windowRoot,
                    Ui.GlyphForField(field.Path)));
            }
            contentCanvas.Children.Add(Ui.Section(S.T(sectionKey), Ui.CardGroup(settingRows, windowRoot), windowRoot));
        }
        RenderPublications(row);
    }

    private JsonArray PublicationRules(EnvironmentRow row)
    {
        var raw = EffectiveValue(row, "network.publish");
        if (raw is JsonArray array) return (JsonArray)array.DeepClone();
        return JsonNode.Parse(ManagerModelHelpers.FormatValue(raw) is { Length: > 0 } text ? text : "[]") as JsonArray ?? new JsonArray();
    }

    private void RenderPublications(EnvironmentRow row)
    {
        if (ManagerModelHelpers.FormatValue(EffectiveValue(row, "network.mode")) != "bridge") return;
        var rules = PublicationRules(row);
        var controls = new List<UIElement>();
        for (var i = 0; i < rules.Count; i++)
        {
            var index = i;
            var rule = rules[i];
            var remove = Ui.IconTextButton("\uE74D", S.T("Remove"));
            AutomationProperties.SetAutomationId(remove, $"network.publish.remove.{index}");
            remove.Click += (_, _) =>
            {
                var current = PublicationRules(row);
                current.RemoveAt(index);
                RecordChange(row, "network.publish", current);
                Render();
            };
            var title = $"{rule?["protocol"]?.ToString().ToUpperInvariant()}  {rule?["host"]} → {rule?["guest"]}";
            controls.Add(Ui.SettingRow(title, null, remove, windowRoot, "\uE968"));
        }
        var add = Ui.IconTextButton("\uE710", S.T("Publish port"));
        AutomationProperties.SetAutomationId(add, "network.publish.add");
        add.Click += async (_, _) =>
        {
            var request = await ManagerDialogs.PromptPublicationAsync(windowRoot);
            if (request is null) return;
            var current = PublicationRules(row);
            current.Add(new JsonObject { ["host"] = request.Host, ["guest"] = request.GuestPort, ["protocol"] = request.Protocol });
            RecordChange(row, "network.publish", current);
            Render();
        };
        controls.Add(Ui.SettingRow(S.T("Port publication"), S.T("Rules and grants apply when the environment next starts."), add, windowRoot, "\uE968"));
        contentCanvas.Children.Add(Ui.Section(S.T("Port publication"), Ui.CardGroup(controls, windowRoot), windowRoot,
            S.T("Host listening requires the port request in Configuration and the independent ports grant in Host Interop.")));
    }

    private FrameworkElement BuildFieldControl(EnvironmentRow row, FieldDescriptor field)
    {
        var value = EffectiveValue(row, field.Path);

        if (field.Kind == "bool")
        {
            var toggle = new ToggleSwitch
            {
                IsOn = value is bool b ? b : string.Equals(ManagerModelHelpers.FormatValue(value), "true", StringComparison.OrdinalIgnoreCase),
                OnContent = S.T("Enabled"),
                OffContent = S.T("Disabled"),
                MinWidth = 0,
            };
            AutomationProperties.SetAutomationId(toggle, field.Path);
            toggle.Toggled += (_, _) =>
            {
                if (!rendering) RecordChange(row, field.Path, toggle.IsOn);
            };
            return toggle;
        }

        if (field.Kind == "resource")
        {
            return Ui.ResourceCombo(field.Path, value, next =>
            {
                if (!rendering) RecordChange(row, field.Path, next);
            });
        }

        if (field.Kind is "switch" or "choice" or "network")
        {
            var combo = new ComboBox { Width = 200 };
            AutomationProperties.SetAutomationId(combo, field.Path);

            var options = field.Kind == "network"
                ? new[] { "" }.Concat(snapshot.Networks.Select(n => n.Name)).ToList()
                : field.Options.ToList();
            if (field.Path == "boot.mode")
            {
                if (row.Distribution == "alpine" && row.BootMode == "shell") options.Remove("systemd");
                combo.IsEnabled = !row.Running && options.Count > 1;
            }
            if (options.Count == 0 && field.Kind == "switch")
                options = ["auto", "true", "false"];

            var currentRaw = ManagerModelHelpers.FormatValue(value);
            var selectedIdx = 0;
            for (var i = 0; i < options.Count; i++)
            {
                var opt = options[i];
                var label = string.IsNullOrEmpty(opt) ? S.T("Not selected") : S.T(opt);
                combo.Items.Add(label);
                if (string.Equals(opt, currentRaw, StringComparison.OrdinalIgnoreCase))
                    selectedIdx = i;
            }
            combo.SelectedIndex = selectedIdx;
            if (field.Kind == "network")
                combo.IsEnabled = string.Equals(ManagerModelHelpers.FormatValue(EffectiveValue(row, "network.mode")), "bridge", StringComparison.OrdinalIgnoreCase);

            combo.SelectionChanged += (_, _) =>
            {
                if (rendering || combo.SelectedIndex < 0 || combo.SelectedIndex >= options.Count) return;
                var picked = options[combo.SelectedIndex];
                object? typed = field.Kind == "switch" && picked != "auto"
                    ? (object)(picked == "true")
                    : (field.Path == "network.bridge" && string.IsNullOrEmpty(picked) ? null : picked);
                RecordChange(row, field.Path, typed);
                if (field.Path == "network.mode")
                {
                    if (picked != "bridge")
                    {
                        RecordChange(row, "network.bridge", null);
                        RecordChange(row, "network.publish", new JsonArray());
                    }
                    else if (string.IsNullOrEmpty(ManagerModelHelpers.FormatValue(EffectiveValue(row, "network.bridge"))) && snapshot.Networks.Count > 0)
                        RecordChange(row, "network.bridge", snapshot.Networks[0].Name);
                    Render();
                }
            };
            return combo;
        }

        var box = new TextBox
        {
            Text = ManagerModelHelpers.FormatValue(value),
            Width = 228,
            PlaceholderText = field.Kind == "optional" ? S.T("None") : "",
        };
        AutomationProperties.SetAutomationId(box, field.Path);
        box.TextChanged += (_, _) =>
        {
            if (rendering) return;
            object? next = field.Kind == "optional" && string.IsNullOrEmpty(box.Text) ? null : box.Text;
            RecordChange(row, field.Path, next);
        };
        return box;
    }

    // --- Tab 2: Files and Sharing ---

    private void RenderFilesTab(EnvironmentRow row)
    {
        var storePath = Path.Combine(row.DisplayPath, "store");
        var showBtn = Ui.IconTextButton("\uE8B7", S.T("Show in Explorer"));
        showBtn.Click += (_, _) => BackendClient.RevealInExplorer(Directory.Exists(storePath) ? storePath : row.DisplayPath, selectTarget: true);

        var importBtn = Ui.IconTextButton("\uE896", S.T("Import File…"));
        importBtn.IsEnabled = !row.Running && !HasActiveWork(row.Key);
        importBtn.Click += async (_, _) => await ImportFileAsync(row);

        contentCanvas.Children.Add(Ui.Section(
            S.T("Private storage"),
            Ui.CardGroup([
                Ui.SettingRow(S.T("Environment files"), row.DisplayPath, showBtn, windowRoot, "\uE8B7", selectableHelp: true),
                Ui.SettingRow(
                    S.T("Import file into environment"),
                    row.Running
                        ? S.T("Stop the environment first before importing files.")
                        : S.T("Copy a Windows file into the guest store while the environment is stopped."),
                    importBtn,
                    windowRoot,
                    "\uE896"),
            ], windowRoot),
            windowRoot));

        // Mounted directories / HostFS sharing
        var addShareBtn = Ui.IconTextButton("\uE8F4", S.T("Add Shared Folder…"));
        addShareBtn.IsEnabled = !HasActiveWork(row.Key);
        addShareBtn.Click += async (_, _) => await AddSharedFolderAsync(row);

        var effectiveMounts = EffectiveMounts(row);
        var mountRows = new List<UIElement>();
        for (var i = 0; i < effectiveMounts.Count; i++)
        {
            if (effectiveMounts[i] is not JsonObject m) continue;
            var index = i;
            var alias = m["share"]?.GetValue<string>() ?? m["host"]?.GetValue<string>() ?? "";
            var target = m["target"]?.GetValue<string>() ?? "";
            var ro = m["readonly"]?.GetValue<bool>() == true;
            var hostPath = ManagerModelHelpers.GetConfigNode(row.Grants, $"shares.{alias}.host")?.GetValue<string>();
            var detail = $"{(string.IsNullOrEmpty(hostPath) ? alias : hostPath)} → {target}{(ro ? S.T(" · Read only") : "")}";
            var removeMountBtn = new Button { Content = S.T("Remove Mount"), CornerRadius = new CornerRadius(6) };
            removeMountBtn.Click += (_, _) =>
            {
                var updated = EffectiveMounts(row);
                if (index < updated.Count)
                {
                    updated.RemoveAt(index);
                    RecordChange(row, "mounts", updated);
                    Render();
                }
            };
            mountRows.Add(Ui.SettingRow(alias, detail, removeMountBtn, windowRoot, "\uE838"));
        }
        if (mountRows.Count == 0)
        {
            mountRows.Add(Ui.SettingRow(
                S.T("No shared folders"),
                S.T("Add a Windows folder and choose its guest path."),
                addShareBtn,
                windowRoot,
                "\uE838"));
        }
        else
        {
            contentCanvas.Children.Add(new StackPanel
            {
                Orientation = Orientation.Horizontal,
                Children = { addShareBtn },
            });
        }

        contentCanvas.Children.Add(Ui.Section(
            S.T("Mounted directories"),
            Ui.CardGroup(mountRows, windowRoot),
            windowRoot,
            S.T("Portable configuration stores share aliases. Host paths and grants stay on this Windows PC.")));

        if (ManagerModelHelpers.GetConfigNode(row.Grants, "shares") is JsonObject sharesObj && sharesObj.Count > 0)
        {
            var savedMounts = ManagerModelHelpers.GetConfigNode(row.Config, "mounts") as JsonArray;
            var authRows = new List<UIElement>();
            foreach (var kv in sharesObj.OrderBy(p => p.Key, StringComparer.OrdinalIgnoreCase))
            {
                var alias = kv.Key;
                var host = (kv.Value as JsonObject)?["host"]?.GetValue<string>() ?? "";
                var inUse = savedMounts?.OfType<JsonObject>().Any(m => string.Equals(m["share"]?.GetValue<string>(), alias, StringComparison.Ordinal)) == true;
                var revokeBtn = new Button { Content = S.T("Revoke"), CornerRadius = new CornerRadius(6), IsEnabled = !inUse && !HasActiveWork(row.Key) };
                revokeBtn.Click += async (_, _) =>
                {
                    if (await ManagerDialogs.ConfirmAsync(windowRoot, S.T("Revoke this shared folder?"), S.T("This removes the directory grant on this Windows PC. Existing environment files are preserved."), S.T("Revoke")))
                        await RunJobAsync(row.Key, row.Name, S.T("Saving host grant…"), ["env", "grant", row.RawPath, "unshare", alias], switchToActivity: false);
                };
                authRows.Add(Ui.SettingRow(
                    alias,
                    inUse ? S.T("Remove and save its mounts before revoking this directory.") : host,
                    revokeBtn,
                    windowRoot,
                    "\uE72E",
                    selectableHelp: !inUse));
            }
            contentCanvas.Children.Add(Ui.Section(S.T("Authorized Windows folders"), Ui.CardGroup(authRows, windowRoot), windowRoot));
        }
    }

    private JsonArray EffectiveMounts(EnvironmentRow row)
    {
        if (drafts.TryGetValue(row.Key, out var d) && d.Changes.TryGetValue("mounts", out var val) && val is JsonArray arr)
            return JsonNode.Parse(arr.ToJsonString()) as JsonArray ?? [];
        if (ManagerModelHelpers.GetConfigNode(row.Config, "mounts") is JsonArray saved)
            return JsonNode.Parse(saved.ToJsonString()) as JsonArray ?? [];
        return [];
    }

    private async Task AddSharedFolderAsync(EnvironmentRow row)
    {
        var existingAliases = new List<string>();
        if (ManagerModelHelpers.GetConfigNode(row.Grants, "shares") is JsonObject sharesObj)
            existingAliases.AddRange(sharesObj.Select(kv => kv.Key));

        var req = await ManagerDialogs.PromptSharedFolderAsync(windowRoot, hwnd, row.Name, existingAliases);
        if (req is null) return;

        var ok = await RunJobAsync(
            row.Key,
            row.Name,
            S.T("Authorizing shared folder…"),
            ["env", "grant", row.RawPath, "share", req.Alias, req.HostPath, req.ReadOnly ? "ro" : "rw"],
            switchToActivity: false);
        if (!ok) return;

        var latest = SelectedRow() ?? row;
        var mounts = EffectiveMounts(latest);
        for (var i = mounts.Count - 1; i >= 0; i--)
        {
            if (mounts[i] is JsonObject m && string.Equals(m["target"]?.GetValue<string>(), req.GuestPath, StringComparison.Ordinal))
                mounts.RemoveAt(i);
        }
        mounts.Add(new JsonObject
        {
            ["share"] = req.Alias,
            ["target"] = req.GuestPath,
            ["readonly"] = req.ReadOnly,
        });
        if (drafts.TryGetValue(latest.Key, out var draft))
            draft.Revision = latest.Revision;
        RecordChange(latest, "mounts", mounts);
        selectedTab = 2;
        Render();
    }

    // --- Tab 3: Host Interop ---

    private void RenderInteropTab(EnvironmentRow row)
    {
        if (!string.IsNullOrEmpty(row.GrantsError))
        {
            var warn = Ui.Label(row.GrantsError, 12.5, scope: windowRoot);
            warn.Foreground = new SolidColorBrush(Ui.ErrorRed);
            contentCanvas.Children.Add(warn);
        }

        var hasLiveCaps = snapshot.Capabilities.Count > 0;
        var caps = hasLiveCaps ? snapshot.Capabilities : ManagerModelHelpers.FallbackCapabilities();
        var capRows = new List<UIElement>();

        foreach (var cap in caps)
        {
            var requested = ManagerModelHelpers.UnwrapNode(ManagerModelHelpers.GetConfigNode(row.Config, $"interop.{cap.Key}.enabled")) is true;
            if (hasLiveCaps)
            {
                var granted = ManagerModelHelpers.UnwrapNode(ManagerModelHelpers.GetConfigNode(row.Grants, cap.Key)) is true;
                var combo = new ComboBox { Width = 156 };
                AutomationProperties.SetName(combo, S.T(cap.Title));
                AutomationProperties.SetAutomationId(combo, "Interop." + cap.Key);
                combo.Items.Add(S.T("Not allowed"));
                combo.Items.Add(S.T("Allowed"));
                combo.SelectedIndex = granted ? 1 : 0;
                combo.IsEnabled = string.IsNullOrEmpty(row.GrantsError) && !HasActiveWork(row.Key);
                var capturedCap = cap.Key;
                combo.SelectionChanged += async (_, _) =>
                {
                    if (rendering) return;
                    var allow = combo.SelectedIndex == 1;
                    await RunJobAsync(row.Key, row.Name, S.T("Saving host grant…"),
                        ["_manager", "permission", row.RawPath, capturedCap, allow ? "on" : "off", row.Revision],
                        switchToActivity: false);
                };
                var needsConfigHint = cap.Key == "ports" && !requested;
                capRows.Add(Ui.SettingRow(S.T(cap.Title), S.T(cap.Help) + (needsConfigHint ? " · " + S.T("Enable this capability in Configuration before use.") : ""), combo, windowRoot, "\uE72E"));
            }
            else
            {
                var badge = Ui.Badge(requested ? S.T("Requested") : S.T("Off"), highlight: false, scope: windowRoot);
                capRows.Add(Ui.SettingRow(S.T(cap.Title), S.T(cap.Help), badge, windowRoot, "\uE72E"));
            }
        }

        contentCanvas.Children.Add(Ui.Section(
            hasLiveCaps ? S.T("Host permissions") : S.T("Declared interop capabilities"),
            Ui.CardGroup(capRows, windowRoot),
            windowRoot,
            hasLiveCaps ? null : S.T("A capability needs a configuration request and an independent host grant. Interactive Windows host grants are being connected.")));
    }

    // --- Tab 4: Activity ---

    private void RenderActivityTab(EnvironmentRow row)
    {
        var job = LatestJobFor(row);

        var headerRow = new Grid { ColumnSpacing = 10 };
        headerRow.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        headerRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

        var statusStack = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 10, VerticalAlignment = VerticalAlignment.Center };
        if (job is not null && !job.IsComplete)
        {
            statusStack.Children.Add(new ProgressRing { IsActive = true, Width = 16, Height = 16 });
        }
        var jobHeading = job is null
            ? S.T("No operations recorded in this manager session.")
            : job.IsComplete ? FormatCompletedJobTitle(job.Title) : job.Title;
        statusStack.Children.Add(Ui.Label(jobHeading, 14, semiBold: true, scope: windowRoot));
        if (job is not null)
        {
            var pill = job.IsComplete
                ? Ui.StatusPill(job.ExitCode == 0, job.ExitCode != 0, job.ExitCode == 0 ? S.T("Completed") : S.T("Failed"), windowRoot)
                : Ui.StatusPill(true, false, S.T("Running"), windowRoot);
            statusStack.Children.Add(pill);
        }
        Grid.SetColumn(statusStack, 0);
        headerRow.Children.Add(statusStack);

        var btnBar = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        if (job is not null && !string.IsNullOrEmpty(job.Output))
        {
            var copyBtn = Ui.IconTextButton("\uE8C8", S.T("Copy Output"));
            copyBtn.Click += (_, _) => ManagerDialogs.CopyToClipboard(job.Output);
            btnBar.Children.Add(copyBtn);
        }
        if (row.HasConfig)
        {
            var logBtn = Ui.IconTextButton("\uE9F9", S.T("Open Resident Log"));
            logBtn.Click += async (_, _) => await OpenResidentLogAsync(row);
            btnBar.Children.Add(logBtn);
        }
        Grid.SetColumn(btnBar, 1);
        headerRow.Children.Add(btnBar);

        contentCanvas.Children.Add(headerRow);

        var (logViewer, logScroll, logBlock) = Ui.MonospaceScrollViewer(
            job?.Output ?? "",
            windowRoot,
            height: 360,
            wrap: true,
            placeholder: S.T("Task output is streamed here while the operation runs."));
        activeActivityLog = logBlock;
        activeActivityScroll = logScroll;
        contentCanvas.Children.Add(logViewer);

        if (job is not null && job.IsComplete && job.ExitCode != 0 && job.IsCreateTask)
        {
            var dismiss = new Button { Content = S.T("Dismiss Failed Task"), CornerRadius = new CornerRadius(6) };
            dismiss.Click += async (_, _) =>
            {
                jobs.Remove(job.Key);
                selectedKey = null;
                pendingSelectionName = null;
                await RefreshAsync();
            };
            contentCanvas.Children.Add(dismiss);
        }

        var footerNote = job is null
            ? S.T("Task output is streamed here while the operation runs.")
            : job.IsComplete
                ? (job.ExitCode == 0 ? S.T("Completed") : S.T("Failed"))
                : S.T("Operation running. Other environments remain available.");
        contentCanvas.Children.Add(Ui.Label(footerNote, 12, secondary: true, scope: windowRoot));

        RenderActiveTasksSection();
    }

    private static string FormatCompletedJobTitle(string title)
    {
        var text = (title ?? "").Trim().TrimEnd('…', '.');
        if (text.StartsWith("正在", StringComparison.Ordinal))
            text = text[2..];
        return text.Trim();
    }

    private void RenderActiveTasksSection()
    {
        var active = jobs.Values.Where(j => !j.IsQuiet && !j.IsComplete).ToList();
        if (active.Count == 0) return;

        var taskRows = active.Select(j =>
            Ui.SettingRow(j.EnvironmentName, j.Title, Ui.StatusPill(true, false, S.T("Running"), windowRoot), windowRoot, "\uE895")).ToArray();

        contentCanvas.Children.Add(Ui.Section(S.T("Active tasks"), Ui.CardGroup(taskRows, windowRoot), windowRoot));
    }

    // -------------------------------------------------------------------------
    // Global Pages: Networks & Trames Settings
    // -------------------------------------------------------------------------

    private Button CreateNetworkButton()
    {
        var create = Ui.IconTextButton("\uE710", S.T("Create network"));
        create.IsEnabled = !HasActiveWork("networks");
        AutomationProperties.SetAutomationId(create, "network.create");
        create.Click += async (_, _) =>
        {
            var request = await ManagerDialogs.PromptNetworkAsync(windowRoot);
            if (request is null) return;
            var args = new List<string> { "network", "create", request.Name };
            if (request.Internal) args.Add("--internal");
            await RunJobAsync("networks", request.Name, S.T("Creating network…"), args, switchToActivity: false);
        };
        return create;
    }

    private void RenderNetworksPage()
    {
        RenderHeader(
            S.T("Networks"),
            S.T("Trames-owned private networks; no Windows Hyper-V bridge is created."),
            null,
            [CreateNetworkButton()]);

        if (!string.IsNullOrEmpty(snapshot.NetworksError))
        {
            var err = Ui.Label(snapshot.NetworksError, 12.5, scope: windowRoot);
            err.Foreground = new SolidColorBrush(Ui.ErrorRed);
            contentCanvas.Children.Add(err);
        }

        var netRows = new List<UIElement>();
        foreach (var net in snapshot.Networks)
        {
            var membersText = net.Members.Count > 0 ? $"{net.Members.Count} ({string.Join(", ", net.Members)})" : "0";
            var help = $"{(net.Nat ? S.T("External access through NAT") : S.T("Internal network only"))} · {membersText}";
            var controls = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            controls.Children.Add(Ui.Badge(net.Nat ? "NAT" : S.T("Internal"), false, windowRoot));
            var remove = Ui.IconTextButton("\uE74D", S.T("Remove"));
            remove.IsEnabled = !HasActiveWork("networks");
            AutomationProperties.SetAutomationId(remove, $"network.remove.{net.Name}");
            remove.Click += async (_, _) =>
            {
                if (await ManagerDialogs.ConfirmAsync(windowRoot, S.T("Remove network"), $"{net.Name} · {S.T("Stop attached environments before removing a network.")}", S.T("Remove")))
                    await RunJobAsync("networks", net.Name, S.T("Removing network…"), ["network", "remove", net.Name], switchToActivity: false);
            };
            controls.Children.Add(remove);
            netRows.Add(Ui.SettingRow(net.Name, help, controls, windowRoot, "\uE839"));
        }
        if (netRows.Count == 0)
        {
            netRows.Add(Ui.SettingRow(
                S.T("No private networks"),
                S.T("Create a network, then select bridge mode in an environment's configuration."),
                Ui.Badge("host / bridge / none", false, windowRoot),
                windowRoot,
                "\uE839"));
        }

        contentCanvas.Children.Add(Ui.Section(S.T("Trames networks"), Ui.CardGroup(netRows, windowRoot), windowRoot));

        contentCanvas.Children.Add(Ui.Section(
            S.T("Host networking"),
            Ui.CardGroup([
                Ui.SettingRow(
                    S.T("Direct Windows networking"),
                    S.T("Default mode. Normal host bind addresses and port conflicts apply."),
                    Ui.Label(S.T("No publisher needed"), 12.5, secondary: true, scope: windowRoot),
                    windowRoot,
                    "\uE968"),
            ], windowRoot),
            windowRoot));

        RenderActiveTasksSection();
    }

    private void RenderSettingsPage()
    {
        RenderHeader(
            S.T("Trames Settings"),
            S.T("This Windows PC; independent from guest locale"),
            Ui.Badge(AppChannel.Name == "dev" ? S.T("Dev Channel") : S.T("Stable Channel"), highlight: AppChannel.Name == "dev", scope: windowRoot),
            []);

        if (!string.IsNullOrEmpty(snapshot.GlobalError))
        {
            var err = Ui.Label(snapshot.GlobalError, 12.5, scope: windowRoot);
            err.Foreground = new SolidColorBrush(Ui.ErrorRed);
            contentCanvas.Children.Add(err);
        }

        // Appearance: Interface Style + Language
        var themeCombo = new ComboBox { Width = 200 };
        var themeKeys = new[] { "system", "light", "dark" };
        themeCombo.Items.Add(S.T("Follow System"));
        themeCombo.Items.Add(S.T("Light"));
        themeCombo.Items.Add(S.T("Dark"));
        themeCombo.SelectedIndex = Math.Max(0, Array.IndexOf(themeKeys, preferences.Theme));
        themeCombo.SelectionChanged += (_, _) =>
        {
            if (rendering || themeCombo.SelectedIndex < 0) return;
            preferences.Theme = themeKeys[themeCombo.SelectedIndex];
            preferences.Save();
            ApplyTheme();
            Render();
        };

        var langCombo = new ComboBox { Width = 200 };
        var langKeys = new[] { "system", "zh-Hans", "en" };
        langCombo.Items.Add(S.T("Follow System"));
        langCombo.Items.Add("简体中文");
        langCombo.Items.Add("English");
        langCombo.SelectedIndex = Math.Max(0, Array.IndexOf(langKeys, preferences.Language));
        langCombo.SelectionChanged += (_, _) =>
        {
            if (rendering || langCombo.SelectedIndex < 0) return;
            preferences.Language = langKeys[langCombo.SelectedIndex];
            preferences.Save();
            S.Chinese = preferences.IsChinese;
            Render();
        };

        contentCanvas.Children.Add(Ui.Section(
            S.T("Appearance"),
            Ui.CardGroup([
                Ui.SettingRow(S.T("Interface Style"), S.T("Changes the Trames interface only, leaving application themes inside environments unchanged."), themeCombo, windowRoot, "\uE790"),
                Ui.SettingRow(S.T("Interface language"), S.T("Applies immediately to the Trames manager; guest locale is unchanged."), langCombo, windowRoot, "\uF2B7"),
            ], windowRoot),
            windowRoot));

        // General: Terminal preference, Channel, Data directory, Default environment
        var termCombo = new ComboBox { Width = 220 };
        var termKeys = new[] { "wt", "foot", "conhost" };
        termCombo.Items.Add(S.T("Windows Terminal (wt.exe)"));
        termCombo.Items.Add(S.T("Wayland Terminal (foot)"));
        termCombo.Items.Add(S.T("Classic Windows Console"));
        termCombo.SelectedIndex = Math.Max(0, Array.IndexOf(termKeys, preferences.Terminal));
        termCombo.SelectionChanged += (_, _) =>
        {
            if (rendering || termCombo.SelectedIndex < 0) return;
            preferences.Terminal = termKeys[termCombo.SelectedIndex];
            preferences.Save();
        };

        var openDataBtn = Ui.IconTextButton("\uE8B7", S.T("Open Folder"));
        openDataBtn.Click += (_, _) => BackendClient.RevealInExplorer(AppChannel.DataRoot, selectTarget: false);

        var generalRows = new List<UIElement>
        {
            Ui.SettingRow(S.T("Default terminal"), S.T("Choose how 'Open Terminal' opens a shell for running environments."), termCombo, windowRoot, "\uE756"),
            Ui.SettingRow(S.T("Install channel"), S.T("Stable and Dev channels keep isolated programs and environment registries."), Ui.Badge(AppChannel.Title, AppChannel.Name == "dev", windowRoot), windowRoot, "\uE74C"),
            Ui.SettingRow(S.T("Data directory"), AppChannel.DataRoot, openDataBtn, windowRoot, "\uE8B7", selectableHelp: true),
        };
        if (!string.IsNullOrEmpty(snapshot.DefaultEnvironment))
        {
            generalRows.Add(Ui.SettingRow(
                S.T("Default environment"),
                S.T("Used when the CLI has no environment selection"),
                Ui.Label(snapshot.DefaultEnvironment, 13.5, semiBold: true, scope: windowRoot),
                windowRoot,
                "\uE734"));
        }
        contentCanvas.Children.Add(Ui.Section(S.T("General"), Ui.CardGroup(generalRows, windowRoot), windowRoot));

        // System tray & Windows startup
        var closeToTrayToggle = new ToggleSwitch
        {
            IsOn = preferences.CloseToTray,
            OnContent = S.T("Enabled"),
            OffContent = S.T("Disabled"),
            MinWidth = 0,
        };
        closeToTrayToggle.Toggled += (_, _) =>
        {
            if (rendering) return;
            preferences.CloseToTray = closeToTrayToggle.IsOn;
            preferences.Save();
        };

        var loginStartupToggle = new ToggleSwitch
        {
            IsOn = StartupRegistration.IsEnabled(),
            OnContent = S.T("Enabled"),
            OffContent = S.T("Disabled"),
            MinWidth = 0,
        };
        loginStartupToggle.Toggled += async (_, _) =>
        {
            if (rendering) return;
            try
            {
                StartupRegistration.SetEnabled(loginStartupToggle.IsOn);
            }
            catch (Exception ex)
            {
                TramesApplication.Log(ex);
                await ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Operation failed"), ex.Message);
                Render();
            }
        };

        contentCanvas.Children.Add(Ui.Section(
            S.T("System tray and startup"),
            Ui.CardGroup([
                Ui.SettingRow(
                    S.T("Minimize to system tray on close"),
                    S.T("Keep Trames running in the notification area when closing the window. Use the tray menu to quit."),
                    closeToTrayToggle,
                    windowRoot,
                    "\uE8A7"),
                Ui.SettingRow(
                    S.T("Start Trames in tray at Windows login"),
                    S.T("Automatically launch the Trames manager quietly in the system tray when you sign in to Windows."),
                    loginStartupToggle,
                    windowRoot,
                    "\uE7E8"),
            ], windowRoot),
            windowRoot));

        // Per-environment auto-start with Trames tray manager
        var validEnvs = rows.Where(r => r.HasConfig && !string.IsNullOrEmpty(r.Uuid)).ToList();
        if (validEnvs.Count > 0)
        {
            var kernels = validEnvs.Select(env => Ui.SettingRow(env.Name,
                env.Running ? $"{S.T("Running kernel")} · {env.CurrentKernel}" : S.T("Next start"),
                KernelButton(env), windowRoot, "\uE950"));
            contentCanvas.Children.Add(Ui.Section(S.T("Startup kernel"), Ui.CardGroup(kernels, windowRoot), windowRoot,
                S.T("Each environment uses its saved kernel for manual starts, restarts and tray auto-start.")));

            var autoRows = validEnvs.Select(env =>
            {
                var uuid = env.Uuid;
                var toggle = new ToggleSwitch
                {
                    IsOn = preferences.AutoStartEnvironments.Contains(uuid, StringComparer.OrdinalIgnoreCase),
                    OnContent = S.T("Enabled"),
                    OffContent = S.T("Disabled"),
                    MinWidth = 0,
                };
                toggle.Toggled += (_, _) =>
                {
                    if (rendering) return;
                    if (toggle.IsOn)
                    {
                        if (!preferences.AutoStartEnvironments.Contains(uuid, StringComparer.OrdinalIgnoreCase))
                            preferences.AutoStartEnvironments.Add(uuid);
                    }
                    else
                    {
                        preferences.AutoStartEnvironments.RemoveAll(id => string.Equals(id, uuid, StringComparison.OrdinalIgnoreCase));
                    }
                    preferences.Save();
                };
                return Ui.SettingRow(
                    env.Name,
                    S.T("Automatically start this environment when Trames manager launches."),
                    toggle,
                    windowRoot,
                    "\uE756");
            }).ToArray();

            contentCanvas.Children.Add(Ui.Section(
                S.T("Start environments automatically"),
                Ui.CardGroup(autoRows, windowRoot),
                windowRoot));
        }

        // Configuration and Diagnostics
        var editGlobalBtn = new Button { Content = S.T("Open in Editor"), CornerRadius = new CornerRadius(6) };
        editGlobalBtn.IsEnabled = File.Exists(snapshot.GlobalPath);
        editGlobalBtn.Click += (_, _) => BackendClient.OpenInEditor(snapshot.GlobalPath);

        var diagBtn = Ui.IconTextButton("\uE9D9", S.T("Run Diagnostics"));
        diagBtn.Click += async (_, _) => await ShowDiagnosticsAsync();

        var noticesBtn = Ui.IconTextButton("\uE946", S.T("License & Notices"));
        noticesBtn.Click += async (_, _) => await ShowNoticesAsync();
        var versionDetail = string.IsNullOrEmpty(snapshot.AppVersion)
            ? $"{AppChannel.Title} · GPL-3.0-or-later"
            : $"{AppChannel.Title} {snapshot.AppVersion} · GPL-3.0-or-later";

        contentCanvas.Children.Add(Ui.Section(
            S.T("Configuration and diagnostics"),
            Ui.CardGroup([
                Ui.SettingRow(S.T("Global defaults"), snapshot.GlobalPath, editGlobalBtn, windowRoot, "\uE943", selectableHelp: true),
                Ui.SettingRow(S.T("Version and environment information"), S.T("Collect WHPX availability, channel identity, and build version"), diagBtn, windowRoot, "\uE9D9"),
                Ui.SettingRow(S.T("About and notices"), versionDetail, noticesBtn, windowRoot, "\uE946"),
            ], windowRoot),
            windowRoot));
    }

    // -------------------------------------------------------------------------
    // Sticky draft footer
    // -------------------------------------------------------------------------

    private void UpdateFooter()
    {
        var dirty = page == "env" && CurrentDraft()?.HasChanges == true;
        var savedNote = page == "env" && selectedKey is not null && pendingRestart.Contains(selectedKey);
        var busy = HasActiveWork(selectedKey);

        footerBar.Visibility = dirty || savedNote ? Visibility.Visible : Visibility.Collapsed;
        discardButton.Visibility = dirty ? Visibility.Visible : Visibility.Collapsed;
        saveButton.Visibility = dirty ? Visibility.Visible : Visibility.Collapsed;
        discardButton.Content = S.T("Discard");
        saveButton.Content = S.T("Check and Save");
        saveButton.IsEnabled = !busy;
        discardButton.IsEnabled = !busy;

        footerStatusLabel.Text = dirty
            ? S.T("Unsaved draft. Changes apply on the next start.")
            : savedNote
                ? S.T("Configuration saved. Applies on next start.")
                : "";
        footerStatusLabel.Foreground = dirty
            ? new SolidColorBrush(Ui.IsDark(windowRoot) ? Color.FromArgb(255, 252, 211, 77) : Color.FromArgb(255, 180, 83, 9))
            : Ui.ThemeBrush("TextSecondary", windowRoot);
    }

    // -------------------------------------------------------------------------
    // Actions
    // -------------------------------------------------------------------------

    private Task<bool> PrepareSystemdAsync(EnvironmentRow row) =>
        RunJobAsync(row.Key, row.Name, S.T("Preparing systemd…"),
            ["env", "setup", row.RawPath, "--init", "systemd"], switchToActivity: false);

    private Button KernelButton(EnvironmentRow row)
    {
        var button = Ui.IconTextButton("\uE950", row.DeploymentError is null ? row.NextKernel : S.T("Repair settings"),
            automationId: "KernelSettings." + row.Name);
        AutomationProperties.SetName(button, $"{row.Name} · {S.T("Startup kernel")} · {row.NextKernel}");
        button.IsEnabled = row.Deployment is not null && !HasActiveWork(row.Key);
        button.Click += async (_, _) => await EditKernelAsync(row);
        return button;
    }

    private async Task EditKernelAsync(EnvironmentRow row)
    {
        if (row.Deployment is null || HasActiveWork(row.Key)) return;
        if (drafts.TryGetValue(row.Key, out var draft) && draft.HasChanges)
        {
            await ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Startup kernel"), S.T("Save or discard the environment draft first."));
            return;
        }
        if (!await ManagerDialogs.EditKernelAsync(windowRoot, row, async json =>
        {
            await backend.RunAsync(["_manager", "kernel", row.RawPath, "set", row.Revision],
                input: json, cancellation: lifetime.Token);
        })) return;
        if (row.Running) pendingRestart.Add(row.Key);
        await RefreshAsync();
    }

    private async Task RestartEnvironmentAsync(EnvironmentRow row)
    {
        if (HasActiveWork(row.Key) || !row.Running) return;
        if (!await ManagerDialogs.ConfirmAsync(windowRoot,
            $"{S.T("Restart environment?")} · {row.Name}",
            $"{S.T("Next start")} · {row.NextKernel}\n{S.T("This ends its terminals and services. Other environments keep running.")}",
            S.T("Restart"))) return;
        if (await RunJobAsync(row.Key, row.Name, S.T("Restarting environment…"),
            ["env", "restart", row.RawPath], switchToActivity: false))
            pendingRestart.Remove(row.Key);
    }

    private async Task StartEnvironmentAsync(EnvironmentRow row)
    {
        if (row.BootMode == "systemd" && !await PrepareSystemdAsync(row)) return;
        var ok = await RunJobAsync(row.Key, row.Name, S.T("Starting environment…"), ["env", "start", row.RawPath], switchToActivity: false);
        if (ok) pendingRestart.Remove(row.Key);
    }

    private async Task StopEnvironmentAsync(EnvironmentRow row)
    {
        if (!await ManagerDialogs.ConfirmAsync(
            windowRoot,
            S.T("Stop environment?"),
            S.T("This ends its terminals and services. Other environments keep running."),
            S.T("Stop")))
            return;

        await RunJobAsync(row.Key, row.Name, S.T("Stopping and saving…"), ["env", "stop", row.RawPath], switchToActivity: false);
    }

    private void OpenPreferredTerminal(EnvironmentRow row)
    {
        if (preferences.Terminal == "foot")
            LaunchWaylandApp(row, "/usr/bin/foot");
        else
            LaunchConsoleTerminal(row, preferWt: preferences.Terminal == "wt");
    }

    private void LaunchConsoleTerminal(EnvironmentRow row, bool preferWt)
    {
        try
        {
            backend.OpenConsoleTerminal(row, preferWt);
        }
        catch (Exception ex)
        {
            TramesApplication.Log(ex);
            _ = ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Operation failed"), ex.Message);
        }
    }

    private async Task PromptAndRunAppAsync(EnvironmentRow row)
    {
        var command = await ManagerDialogs.PromptRunApplicationAsync(windowRoot, row.Name);
        if (!string.IsNullOrWhiteSpace(command))
            LaunchWaylandApp(row, "/bin/sh", "-lc", command);
    }

    private static bool IsMissingCommandError(string message) =>
        message.Contains("cannot execute", StringComparison.OrdinalIgnoreCase)
        || message.Contains("no such file", StringComparison.OrdinalIgnoreCase)
        || message.Contains("not found", StringComparison.OrdinalIgnoreCase)
        || message.Contains("errno 2", StringComparison.OrdinalIgnoreCase)
        || message.Contains("exit 127", StringComparison.OrdinalIgnoreCase);

    private async void LaunchWaylandApp(EnvironmentRow row, params string[] arguments)
    {
        applications++;
        var isFoot = arguments.Length == 1 && arguments[0] == "/usr/bin/foot";
        try
        {
            var args = new[] { "env", "exec", row.RawPath, "--" }.Concat(arguments).ToArray();
            await backend.RunAsync(args, line =>
            {
                if (jobs.TryGetValue(row.Key, out var existing)) existing.AppendLine(line);
            }, streamStderr: true);
        }
        catch (Exception ex)
        {
            TramesApplication.Log(ex);
            DispatcherQueue.TryEnqueue(async () =>
            {
                if (isFoot && IsMissingCommandError(ex.Message))
                {
                    if (!managerHidden && windowRoot.XamlRoot is not null)
                    {
                        var installCmd = row.Distribution.Equals("alpine", StringComparison.OrdinalIgnoreCase)
                            ? "apk add foot"
                            : row.Distribution.Equals("debian", StringComparison.OrdinalIgnoreCase)
                                ? "apt update && apt install -y foot"
                                : "foot";
                        var msg = string.Format(
                            S.T("Wayland terminal (foot) is not installed in \"{0}\".\n\nInstall it inside the environment with:\n  {1}\n\nYou can also open Windows Terminal instead."),
                            row.Name,
                            installCmd);
                        if (await ManagerDialogs.ConfirmAsync(
                            windowRoot,
                            S.T("Wayland terminal (foot) is not installed"),
                            msg,
                            S.T("Open Windows Terminal")))
                        {
                            LaunchConsoleTerminal(row, preferWt: true);
                        }
                    }
                    return;
                }
                errorMessage = ex.Message;
                Render();
                if (!managerHidden && windowRoot.XamlRoot is not null)
                    await ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Operation failed"), ex.Message);
            });
        }
        finally
        {
            applications--;
            if (managerHidden && applications == 0)
            {
                DispatcherQueue.TryEnqueue(() => { closingConfirmed = true; Close(); });
            }
        }
    }

    private async Task CreateEnvironmentAsync()
    {
        var request = await ManagerDialogs.ShowCreateWizardAsync(windowRoot, hwnd,
            rows.Select(row => row.Name).ToArray(), snapshot.DefaultClipboard);
        if (request is null) return;

        var operation = request.Kind switch
        {
            "backup" => "restore",
            "store" => "import-store",
            _ => "create",
        };
        var args = new List<string> { "env", operation, request.Name };
        var clipboard = request.Clipboard ? "on" : "off";
        if (operation != "create")
        {
            args.Add(request.SourcePath!);
        }
        else
        {
            args.AddRange(["--clipboard", clipboard]);
            if (request.Kind == "profile")
            {
                args.AddRange(["--config", request.SourcePath!]);
            }
            else
            {
                args.AddRange(["--init", request.BootMode,
                    "--cpus", ManagerModelHelpers.FormatValue(request.Cpus),
                    "--memory", ManagerModelHelpers.FormatValue(request.Memory)]);
                if (request.Kind == "custom")
                {
                    args.AddRange(["--rootfs", request.SourcePath!]);
                    if (request.Sha256 is not null) args.AddRange(["--sha256", request.Sha256]);
                }
                else
                {
                    args.AddRange(["--distro", request.Kind]);
                    if (request.Kind == "debian") args.AddRange(["--packages", request.Packages]);
                }
            }
        }

        pendingSelectionName = request.Name;
        var title = operation switch
        {
            "restore" => S.T("Verifying and restoring backup…"),
            "import-store" => S.T("Copying environment store…"),
            _ => S.T("Creating environment and preparing tools…"),
        };
        var ok = await RunJobAsync("create:" + request.Name, request.Name, title, args, isCreate: true);
        if (!ok)
        {
            if (pendingSelectionName == request.Name) pendingSelectionName = null;
            return;
        }
        if (operation != "create" && request.Clipboard != snapshot.DefaultClipboard)
        {
            var created = rows.FirstOrDefault(r => r.Name == request.Name);
            await RunJobAsync(created?.Key ?? request.Name, request.Name, S.T("Saving host grant…"),
                ["env", "grant", created?.RawPath ?? request.Name, "clipboard", clipboard], switchToActivity: false);
        }
    }

    private async Task ShowTomlPreviewAsync(EnvironmentRow row)
    {
        try
        {
            var draft = CurrentDraft();
            var revision = draft?.Revision ?? row.Revision;
            var changes = draft?.Changes ?? new Dictionary<string, object?>();
            var result = await backend.ValidateOrSaveAsync(row, revision, changes, save: false, lifetime.Token);
            await ManagerDialogs.ShowTomlPreviewAsync(windowRoot, row.Name, result.Toml);
        }
        catch (Exception ex)
        {
            await HandleConfigErrorAsync(row, ex);
        }
    }

    private async Task SaveConfigurationAsync()
    {
        var row = SelectedRow();
        var draft = CurrentDraft();
        if (row is null || draft is null || !draft.HasChanges) return;

        try
        {
            var changes = new Dictionary<string, object?>(draft.Changes);
            var revision = draft.Revision;
            var preview = await backend.ValidateOrSaveAsync(row, revision, changes, save: false, lifetime.Token);
            if (!await ManagerDialogs.ConfirmSaveDiffAsync(windowRoot, row.Name, preview.Changes))
                return;

            if (changes.TryGetValue("boot.mode", out var mode) && mode is "systemd"
                && !await PrepareSystemdAsync(row)) return;

            var saved = await backend.ValidateOrSaveAsync(row, revision, changes, save: true, lifetime.Token);
            foreach (var (key, value) in changes)
                if (draft.Changes.TryGetValue(key, out var current) && Equals(current, value))
                    draft.Changes.Remove(key);
            if (!draft.HasChanges) drafts.Remove(row.Key);
            else if (saved.Revision is not null) draft.Revision = saved.Revision;
            pendingRestart.Add(row.Key);
            errorMessage = null;
            await RefreshAsync();
        }
        catch (Exception ex)
        {
            await HandleConfigErrorAsync(row, ex);
        }
    }

    private async Task HandleConfigErrorAsync(EnvironmentRow row, Exception ex)
    {
        if (ex.Message.Contains("配置已被其他操作修改", StringComparison.Ordinal) ||
            ex.Message.Contains("changed outside", StringComparison.OrdinalIgnoreCase))
        {
            if (await ManagerDialogs.ShowConflictAsync(windowRoot))
            {
                await RefreshAsync();
                var updated = SelectedRow();
                if (updated is not null && drafts.TryGetValue(updated.Key, out var d))
                    d.Revision = updated.Revision;
            }
            return;
        }
        await ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Operation failed"), ex.Message);
    }

    private void DiscardConfiguration()
    {
        if (selectedKey is null) return;
        drafts.Remove(selectedKey);
        Render();
    }

    private async Task OpenInEditorAsync(EnvironmentRow row)
    {
        var profile = row.ProfilePath ?? Path.Combine(row.DisplayPath, "env.toml");
        if (File.Exists(profile))
        {
            BackendClient.OpenInEditor(profile);
            return;
        }
        if (!await ManagerDialogs.ConfirmAsync(
            windowRoot,
            S.T("Create a host profile?"),
            S.T("This copies the effective guest settings into a host env.toml. Future starts use that explicit profile."),
            S.T("Continue")))
            return;

        try
        {
            await backend.ValidateOrSaveAsync(row, row.Revision, new Dictionary<string, object?>(), save: true, lifetime.Token);
            await RefreshAsync();
            if (File.Exists(profile)) BackendClient.OpenInEditor(profile);
        }
        catch (Exception ex)
        {
            await ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Operation failed"), ex.Message);
        }
    }

    private async Task ImportFileAsync(EnvironmentRow row)
    {
        if (row.Running)
        {
            await ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Import file into environment"), S.T("Stop the environment first before importing files."));
            return;
        }
        var request = await ManagerDialogs.PromptImportFileAsync(windowRoot, hwnd, row.Name);
        if (request is null) return;

        var args = new List<string> { "env", "put", row.RawPath, request.HostPath, request.GuestPath };
        if (request.Executable) args.Add("--executable");
        await RunJobAsync(row.Key, row.Name, S.T("Importing file into environment…"), args, switchToActivity: true);
    }

    private async Task OpenResidentLogAsync(EnvironmentRow row)
    {
        var logPath = backend.ResidentLogPath(row);
        if (File.Exists(logPath))
            BackendClient.OpenInEditor(logPath);
        else
            await ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Open Resident Log"), S.T("No resident log file found yet."));
    }

    private async Task ShowDiagnosticsAsync()
    {
        try
        {
            var report = await backend.CollectDiagnosticsAsync(lifetime.Token);
            await ManagerDialogs.ShowDiagnosticsAsync(windowRoot, report);
        }
        catch (Exception ex)
        {
            await ManagerDialogs.ShowMessageAsync(windowRoot, S.T("Operation failed"), ex.Message);
        }
    }

    private async Task ShowNoticesAsync()
    {
        var baseDir = AppContext.BaseDirectory;
        var noticesPath = Path.Combine(baseDir, "THIRD_PARTY_NOTICES.txt");
        var licensePath = Path.Combine(baseDir, "LICENSE.txt");
        string content;
        if (File.Exists(noticesPath))
            content = await File.ReadAllTextAsync(noticesPath);
        else if (File.Exists(licensePath))
            content = await File.ReadAllTextAsync(licensePath);
        else
            content = $"{AppChannel.Title} {snapshot.AppVersion}\n{S.T("Trames is licensed under GPL-3.0-or-later.")}\n\nhttps://github.com/project-trames/trames-windows";
        await ManagerDialogs.ShowNoticesAsync(windowRoot, S.T("Third-Party Notices"), content);
    }

    // -------------------------------------------------------------------------
    // System Tray, Wakeup & Close Lifecycle
    // -------------------------------------------------------------------------

    private void ShowAndActivate()
    {
        if (isClosed) return;
        managerHidden = false;
        AppWindow.Show();
        if (AppWindow.Presenter is OverlappedPresenter presenter && presenter.State == OverlappedPresenterState.Minimized)
            presenter.Restore();
        Activate();
        SetForegroundWindow(hwnd);
        if (initialLoaded && !refreshing) _ = RefreshAsync();
    }

    private TrayMenuModel BuildTrayMenuModel() =>
        new()
        {
            Environments = rows.Where(r => r.HasConfig).ToList(),
            ActiveJob = env => HasActiveWork(env.Key) ? jobs[env.Key].Title : null,
            OnOpenWindow = () => DispatcherQueue.TryEnqueue(ShowAndActivate),
            OnNewEnvironment = () => DispatcherQueue.TryEnqueue(async () =>
            {
                ShowAndActivate();
                await CreateEnvironmentAsync();
            }),
            OnOpenSettings = () => DispatcherQueue.TryEnqueue(() =>
            {
                page = "settings";
                Render();
                ShowAndActivate();
            }),
            OnQuit = () => DispatcherQueue.TryEnqueue(async () => await RequestQuitAsync()),
            OnKernelSettings = env => DispatcherQueue.TryEnqueue(async () =>
            {
                selectedKey = env.Key;
                selectedTab = 1;
                page = "env";
                ShowAndActivate();
                Render();
                await EditKernelAsync(env);
            }),
            OnRestartEnvironment = env => DispatcherQueue.TryEnqueue(async () =>
            {
                ShowAndActivate();
                await RestartEnvironmentAsync(env);
            }),
            OnStartEnvironment = env => DispatcherQueue.TryEnqueue(async () => await StartEnvironmentAsync(env)),
            OnStopEnvironment = env => DispatcherQueue.TryEnqueue(async () =>
            {
                ShowAndActivate();
                await StopEnvironmentAsync(env);
            }),
            OnOpenTerminal = env => DispatcherQueue.TryEnqueue(() => OpenPreferredTerminal(env)),
            OnRunApplication = env => DispatcherQueue.TryEnqueue(async () =>
            {
                selectedKey = env.Key;
                page = "env";
                Render();
                ShowAndActivate();
                await PromptAndRunAppAsync(env);
            }),
        };

    private async Task RunAutoStartEnvironmentsAsync()
    {
        if (autoStartDone || preferences.AutoStartEnvironments.Count == 0) return;
        autoStartDone = true;
        var targets = rows
            .Where(r => r.HasConfig && !r.Running &&
                        preferences.AutoStartEnvironments.Contains(r.Uuid, StringComparer.OrdinalIgnoreCase))
            .ToList();
        foreach (var env in targets)
        {
            await StartEnvironmentAsync(env);
        }
    }

    private async Task RequestQuitAsync()
    {
        if (isClosed) return;

        if (jobs.Values.Any(j => !j.IsQuiet && !j.IsComplete))
        {
            ShowAndActivate();
            await ManagerDialogs.ShowMessageAsync(windowRoot, AppChannel.Title, S.T("A management task is still running. Wait for it to finish before closing."));
            return;
        }

        if (drafts.Values.Any(d => d.HasChanges))
        {
            ShowAndActivate();
            if (!await ManagerDialogs.ConfirmAsync(
                windowRoot,
                S.T("Discard unsaved drafts?"),
                S.T("Environment configuration files have not been changed."),
                S.T("Discard")))
                return;
        }

        if (applications > 0)
        {
            trayIcon?.Dispose();
            managerHidden = true;
            AppWindow.Hide();
            return;
        }

        closingConfirmed = true;
        trayIcon?.Dispose();
        Close();
    }

    private async void OnWindowClosing(AppWindow sender, AppWindowClosingEventArgs e)
    {
        if (closingConfirmed) return;

        // Default resident tray mode: closing the window hides cleanly to the notification area.
        if (!noTray && trayIcon is not null && preferences.CloseToTray)
        {
            e.Cancel = true;
            AppWindow.Hide();
            return;
        }

        // Existing exec transports drain until their guest applications end.
        if (applications > 0)
        {
            e.Cancel = true;
            managerHidden = true;
            AppWindow.Hide();
            return;
        }

        if (jobs.Values.Any(j => !j.IsQuiet && !j.IsComplete))
        {
            e.Cancel = true;
            await ManagerDialogs.ShowMessageAsync(windowRoot, AppChannel.Title, S.T("A management task is still running. Wait for it to finish before closing."));
            return;
        }

        if (drafts.Values.Any(d => d.HasChanges))
        {
            e.Cancel = true;
            if (await ManagerDialogs.ConfirmAsync(
                windowRoot,
                S.T("Discard unsaved drafts?"),
                S.T("Environment configuration files have not been changed."),
                S.T("Discard")))
            {
                closingConfirmed = true;
                trayIcon?.Dispose();
                Close();
            }
        }
    }

    // -------------------------------------------------------------------------
    // Visual verification capture helper (only runs when TRAMES_CAPTURE_PAGES=1)
    // -------------------------------------------------------------------------

    private async Task CaptureIfRequestedAsync()
    {
        if (Environment.GetEnvironmentVariable("TRAMES_CAPTURE_PAGES") != "1") return;
        var dir = Environment.GetEnvironmentVariable("TRAMES_CAPTURE_DIR");
        if (string.IsNullOrWhiteSpace(dir)) return;

        async Task Snap(string name)
        {
            // RenderTargetBitmap does not composite DWM Mica underneath transparent pixels;
            // paint the exact Mica BaseAlt fallback behind the sidebar only during screenshot capture.
            windowRoot.Background = Ui.ThemeBrush("SidebarFallback", windowRoot);
            await Task.Delay(250);
            await Capture.SaveAsync(windowRoot, name);
            windowRoot.Background = null;
        }

        // Light mode sweep
        windowRoot.RequestedTheme = ElementTheme.Light;
        UpdateTitleBarColors();
        page = "env"; selectedTab = 0; Render(); await Snap("light-overview");
        selectedTab = 1; Render(); await Snap("light-config");
        selectedTab = 2; Render(); await Snap("light-files");
        selectedTab = 3; Render(); await Snap("light-interop");
        selectedTab = 4; Render(); await Snap("light-activity");
        page = "networks"; Render(); await Snap("light-networks");
        page = "settings"; Render(); await Snap("light-settings");

        // Dark mode sweep
        windowRoot.RequestedTheme = ElementTheme.Dark;
        UpdateTitleBarColors();
        page = "env"; selectedTab = 0; Render(); await Snap("dark-overview");
        selectedTab = 1; Render(); await Snap("dark-config");
        page = "settings"; Render(); await Snap("dark-settings");

        // Restore user's theme & default overview
        ApplyTheme();
        page = "env"; selectedTab = 0; Render();

        if (Environment.GetEnvironmentVariable("TRAMES_CAPTURE_EXIT") == "1")
        {
            closingConfirmed = true;
            Close();
        }
    }

    [DllImport("user32.dll")]
    private static extern uint GetDpiForWindow(IntPtr window);

    [DllImport("user32.dll")]
    private static extern bool SetForegroundWindow(IntPtr hWnd);

    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int attrValue, int attrSize);
}
