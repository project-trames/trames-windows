// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.Graphics;
using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.UI.Windowing;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Trames.WinUI;
internal sealed class LauncherWindow : Window
{
    private readonly BackendClient backend;
    private readonly ListView environments = new() { SelectionMode = ListViewSelectionMode.Single };
    private readonly StackPanel details = new() { Spacing = 18, Padding = new Thickness(32) };
    private readonly TextBlock status = new() { TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
    private readonly TextBox output = new() { IsReadOnly = true, AcceptsReturn = true, TextWrapping = TextWrapping.Wrap, MinHeight = 180, MaxHeight = 360 };
    private readonly Button start = new() { Content = "启动", MinWidth = 96 };
    private readonly Button stop = new() { Content = "停止", MinWidth = 96 };
    private readonly Button refresh = new() { Content = "刷新" };
    private readonly CancellationTokenSource lifetime = new();
    private readonly TextBlock nameLabel = new() { FontSize = 28, FontWeight = Microsoft.UI.Text.FontWeights.SemiBold };
    private readonly TextBlock summaryLabel = new() { Opacity = 0.65 };
    private readonly Button terminalButton = new() { Content = "打开终端" };
    private readonly Button applicationButton = new() { Content = "运行应用…" };
    private readonly Button settingsButton = new() { Content = "设置…" };
    private sealed record Draft(string Revision, Dictionary<string, object?> Changes);
    private readonly Dictionary<string, Draft> drafts = [];
    private string? errorMessage;
    private int applications;
    private bool managerHidden;
    private bool busy;
    private readonly Dictionary<string, Process> presenters = [];
    public LauncherWindow(BackendClient backend)
    {
        this.backend = backend;
        Title = AppChannel.Title;
        var scale = Math.Max(1, GetDpiForWindow(WinRT.Interop.WindowNative.GetWindowHandle(this)) / 96.0);
        var work = DisplayArea.GetFromWindowId(AppWindow.Id, DisplayAreaFallback.Primary).WorkArea;
        AppWindow.Resize(new SizeInt32(Math.Min(work.Width, (int)(1120 * scale)), Math.Min(work.Height, (int)(760 * scale))));
        var root = (Grid)Microsoft.UI.Xaml.Markup.XamlReader.Load("<Grid xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation' Background='{ThemeResource ApplicationPageBackgroundThemeBrush}'/>");
        root.ColumnDefinitions.Add(new() { Width = new GridLength(280) });
        root.ColumnDefinitions.Add(new() { Width = new GridLength(1, GridUnitType.Star) });
        var sidebar = new Grid { Padding = new Thickness(16), RowSpacing = 16 };
        sidebar.RowDefinitions.Add(new() { Height = GridLength.Auto });
        sidebar.RowDefinitions.Add(new() { Height = new GridLength(1, GridUnitType.Star) });
        sidebar.RowDefinitions.Add(new() { Height = GridLength.Auto });
        var heading = new StackPanel { Spacing = 8 };
        heading.Children.Add(new TextBlock { Text = AppChannel.Title, FontSize = 28, FontWeight = Microsoft.UI.Text.FontWeights.SemiBold });
        heading.Children.Add(new TextBlock { Text = AppChannel.Name == "dev" ? "开发版 · 环境" : "稳定版 · 环境", Opacity = 0.65 });
        sidebar.Children.Add(heading);
        Grid.SetRow(environments, 1); sidebar.Children.Add(environments);
        var tools = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        tools.Children.Add(refresh);
        var create = new Button { Content = "新建环境" };
        tools.Children.Add(create); Grid.SetRow(tools, 2); sidebar.Children.Add(tools);
        root.Children.Add(sidebar);
        root.SizeChanged += (_, e) => { root.ColumnDefinitions[0].Width = new GridLength(Math.Clamp(e.NewSize.Width * 0.25, 160, 280)); details.Padding = new Thickness(e.NewSize.Width < 900 ? 16 : 32); };
        var scroll = new ScrollViewer { Content = details, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled };
        Grid.SetColumn(scroll, 1); root.Children.Add(scroll);
        Content = root;
        root.Loaded += async (_, _) => await Capture.SaveAsync(root, "launcher");
        AutomationProperties.SetAutomationId(environments, "EnvironmentList");
        AutomationProperties.SetAutomationId(status, "BackendStatus");
        AutomationProperties.SetAutomationId(start, "StartEnvironment");
        AutomationProperties.SetAutomationId(stop, "StopEnvironment");
        AutomationProperties.SetAutomationId(settingsButton, "EnvironmentSettings");
        AutomationProperties.SetAutomationId(terminalButton, "OpenTerminal");
        refresh.Click += async (_, _) => { errorMessage = null; await RefreshAsync(); };
        environments.SelectionChanged += (_, _) => ShowEnvironment();
        create.Click += async (_, _) => await CreateAsync();
        start.Click += async (_, _) => await RunSelectedAsync("start");
        stop.Click += async (_, _) => await RunSelectedAsync("stop");
        AppWindow.Closing += (_, e) =>
        {
            // Existing exec transports drain until their guest applications end.
            // Hiding the manager keeps its stdout/stderr readers valid.
            if (applications > 0) { e.Cancel = true; managerHidden = true; AppWindow.Hide(); }
        };
        Closed += (_, _) => lifetime.Cancel();
        ShowEnvironment();
        Activated += async (_, _) => { if (!busy && environments.Items.Count == 0) await RefreshAsync(); };
    }
    private void ShowEnvironment()
    {
        var selected = environments.SelectedItem as EnvironmentRow;
        if (details.Children.Count == 0)
        {
            details.Children.Add(nameLabel); details.Children.Add(summaryLabel);
            var actions = new Grid { ColumnSpacing = 12, RowSpacing = 10, HorizontalAlignment = HorizontalAlignment.Left };
            actions.ColumnDefinitions.Add(new() { Width = GridLength.Auto }); actions.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
            for (var row = 0; row < 3; row++) actions.RowDefinitions.Add(new() { Height = GridLength.Auto });
            var buttons = new[] { start, stop, terminalButton, applicationButton, settingsButton };
            for (var i = 0; i < buttons.Length; i++) { Grid.SetColumn(buttons[i], i % 2); Grid.SetRow(buttons[i], i / 2); actions.Children.Add(buttons[i]); }
            details.Children.Add(actions); details.Children.Add(status);
            details.Children.Add(new TextBlock { Text = "运行记录", FontSize = 18 }); details.Children.Add(output);
            terminalButton.Click += (_, _) => { if (environments.SelectedItem is EnvironmentRow row) Launch(row, "/usr/bin/foot"); };
            applicationButton.Click += async (_, _) => await ApplicationAsync();
            settingsButton.Click += async (_, _) => await SettingsAsync();
        }
        settingsButton.IsEnabled = selected is not null && !busy;
        nameLabel.Text = selected?.Name ?? "你的 Linux 环境";
        summaryLabel.Text = selected is null ? "创建或选择一个环境，打开终端与应用窗口。" : $"{selected.Distribution}  ·  {selected.Status}";
        start.IsEnabled = selected?.Status == "已停止" && !busy;
        stop.IsEnabled = terminalButton.IsEnabled = applicationButton.IsEnabled = selected?.Status == "运行中" && !busy;
    }
    private async Task RefreshAsync()
    {
        if (busy) return;
        busy = true; refresh.IsEnabled = false;
        try
        {
            var rows = await backend.EnvironmentsAsync(lifetime.Token);
            foreach (var row in rows.Where(row => row.Status == "运行中" && row.Control is not null))
                if (!presenters.TryGetValue(row.Uuid, out var existing) || existing.HasExited)
                { existing?.Dispose(); presenters[row.Uuid] = Program.StartPresenter(row.Control!); }
            foreach (var stopped in presenters.Keys.Where(id => !rows.Any(row => row.Uuid == id && row.Status == "运行中")).ToArray())
            { presenters[stopped].Dispose(); presenters.Remove(stopped); }
            var selected = (environments.SelectedItem as EnvironmentRow)?.Uuid;
            environments.ItemsSource = rows;
            environments.DisplayMemberPath = "Name";
            environments.SelectedItem = rows.FirstOrDefault(row => row.Uuid == selected) ?? rows.FirstOrDefault();
            status.Text = errorMessage ?? (rows.Count == 0 ? "尚未创建环境。" : $"{rows.Count} 个环境");
        }
        catch (OperationCanceledException) { }
        catch (Exception error) { status.Text = errorMessage = error.Message; TramesApplication.Log(error); }
        finally { busy = false; refresh.IsEnabled = true; ShowEnvironment(); await Capture.SaveAsync((FrameworkElement)Content, "launcher"); }
    }
    private async Task RunSelectedAsync(string action)
    {
        if (busy || environments.SelectedItem is not EnvironmentRow row) return;
        errorMessage = null;
        busy = true; start.IsEnabled = stop.IsEnabled = false;
        try
        {
            await backend.RunAsync(["env", action, row.Path], line => DispatcherQueue.TryEnqueue(() =>
            { output.Text = (output.Text + line + "\n")[Math.Max(0, output.Text.Length + line.Length + 1 - 65536)..]; }), lifetime.Token);
            status.Text = action == "start" ? "环境已启动。" : "环境已停止。";
        }
        catch (OperationCanceledException) { }
        catch (Exception error) { status.Text = errorMessage = error.Message; }
        finally { busy = false; await RefreshAsync(); }
    }
    private async Task SettingsAsync()
    {
        if (environments.SelectedItem is not EnvironmentRow row || string.IsNullOrEmpty(row.Revision)) return;
        if (!drafts.TryGetValue(row.Uuid, out var draft)) drafts[row.Uuid] = draft = new(row.Revision, []);
        var panel = new StackPanel { Spacing = 14, MinWidth = 430 };
        object? Current(string path)
        {
            if (draft.Changes.TryGetValue(path, out var value)) return value;
            JsonNode? node = row.Config;
            foreach (var part in path.Split('.')) node = node?[part];
            return node is null ? null : JsonSerializer.Deserialize<object>(node.ToJsonString());
        }
        foreach (var (path, title) in new[] { ("resources.cpus", "CPU 核心（all 或数量）"), ("resources.memory", "内存（auto 或 MiB / GiB）"), ("resources.memory_limit", "额外内存上限（留空表示无）"), ("session.user", "登录用户"), ("session.cwd", "工作目录（留空使用用户目录）"), ("network.mode", "网络（host / none）") })
        {
            var field = new TextBox { Header = title, Text = Current(path)?.ToString() ?? "" };
            AutomationProperties.SetAutomationId(field, path);
            field.TextChanged += (_, _) => { draft.Changes[path] = path == "resources.cpus" && int.TryParse(field.Text, out var count) ? count : path == "resources.memory_limit" && field.Text.Length == 0 ? null : field.Text; };
            panel.Children.Add(field);
        }
        var vulkan = new ComboBox { Header = "Vulkan GPU", HorizontalAlignment = HorizontalAlignment.Stretch };
        foreach (var label in new[] { "自动", "启用", "禁用" }) vulkan.Items.Add(label);
        vulkan.SelectedIndex = Current("components.vulkan")?.ToString()?.ToLowerInvariant() switch { "true" => 1, "false" => 2, _ => 0 };
        AutomationProperties.SetAutomationId(vulkan, "components.vulkan");
        vulkan.SelectionChanged += (_, _) => { draft.Changes["components.vulkan"] = vulkan.SelectedIndex switch { 1 => (object)true, 2 => false, _ => "auto" }; };
        panel.Children.Add(vulkan);
        var windows = new CheckBox { Content = "应用窗口", IsChecked = Current("display.windows")?.ToString()?.Equals("true", StringComparison.OrdinalIgnoreCase) == true };
        windows.Checked += (_, _) => draft.Changes["display.windows"] = true; windows.Unchecked += (_, _) => draft.Changes["display.windows"] = false; panel.Children.Add(windows);
        var result = new TextBlock { TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true }; panel.Children.Add(result);
        var dialog = new ContentDialog { Title = row.Name + " · 设置", Content = new ScrollViewer { Content = panel, MaxHeight = 520 }, PrimaryButtonText = "保存", SecondaryButtonText = "预览", CloseButtonText = "取消", XamlRoot = ((FrameworkElement)Content).XamlRoot };
        string Patch() => JsonSerializer.Serialize(new { version = 1, revision = draft.Revision, changes = draft.Changes });
        dialog.SecondaryButtonClick += async (_, e) =>
        {
            e.Cancel = true; var deferral = e.GetDeferral();
            try { using var preview = JsonDocument.Parse(await backend.RunAsync(["_manager", "validate", row.Path], input: Patch())); result.Text = string.Join("\n", preview.RootElement.GetProperty("changes").EnumerateArray().Select(change => $"{change.GetProperty("path").GetString()}: {change.GetProperty("before")} → {change.GetProperty("after")}")); }
            catch (Exception error) { result.Text = error.Message; }
            finally { deferral.Complete(); }
        };
        dialog.PrimaryButtonClick += async (_, e) =>
        {
            var deferral = e.GetDeferral();
            try { await backend.RunAsync(["_manager", "save", row.Path], input: Patch()); drafts.Remove(row.Uuid); }
            catch (Exception error) { e.Cancel = true; result.Text = error.Message; }
            finally { deferral.Complete(); }
        };
        await dialog.ShowAsync(); await RefreshAsync();
    }
    private async Task ApplicationAsync()
    {
        if (environments.SelectedItem is not EnvironmentRow row) return;
        var command = new TextBox { Header = "Linux 命令", PlaceholderText = "例如：gtk3-demo", MinWidth = 380 };
        var dialog = new ContentDialog { Title = "运行应用", Content = command, PrimaryButtonText = "运行", CloseButtonText = "取消", XamlRoot = ((FrameworkElement)Content).XamlRoot };
        if (await dialog.ShowAsync() == ContentDialogResult.Primary && !string.IsNullOrWhiteSpace(command.Text)) Launch(row, "/bin/sh", "-lc", command.Text);
    }
    private async void Launch(EnvironmentRow row, params string[] arguments)
    {
        applications++;
        try
        {
            // Guest application lifetime is independent of the launcher window.
            await backend.RunAsync(new[] { "env", "exec", row.Path, "--" }.Concat(arguments).ToArray(),
                line => DispatcherQueue.TryEnqueue(() => output.Text += line + "\n"));
        }
        catch (Exception error) { TramesApplication.Log(error); DispatcherQueue.TryEnqueue(() => status.Text = errorMessage = error.Message); }
        finally { applications--; if (managerHidden && applications == 0) Close(); }
    }
    [DllImport("user32.dll")] private static extern uint GetDpiForWindow(IntPtr window);
    private async Task CreateAsync()
    {
        var name = new TextBox { Header = "名称", PlaceholderText = "例如：Debian" };
        var distribution = new ComboBox { Header = "发行版", SelectedIndex = 0, HorizontalAlignment = HorizontalAlignment.Stretch };
        distribution.Items.Add("Debian"); distribution.Items.Add("Alpine");
        var form = new StackPanel { Spacing = 16, MinWidth = 380 };
        form.Children.Add(name); form.Children.Add(distribution);
        var dialog = new ContentDialog { Title = "新建环境", Content = form, PrimaryButtonText = "创建", CloseButtonText = "取消", DefaultButton = ContentDialogButton.Primary, XamlRoot = ((FrameworkElement)Content).XamlRoot };
        if (await dialog.ShowAsync() != ContentDialogResult.Primary || string.IsNullOrWhiteSpace(name.Text)) return;
        busy = true;
        try
        {
            await backend.RunAsync(["env", "create", name.Text, "--distro", distribution.SelectedIndex == 0 ? "debian" : "alpine"],
                line => DispatcherQueue.TryEnqueue(() => output.Text += line + "\n"), lifetime.Token);
        }
        catch (Exception error) { status.Text = errorMessage = error.Message; }
        finally { busy = false; await RefreshAsync(); }
    }
}
