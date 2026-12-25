// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage.Pickers;
using Windows.UI;

namespace Trames.WinUI;

internal sealed record CreateRequest(
    string Name,
    string Kind,
    string? SourcePath,
    string? Sha256,
    object? Cpus,
    object? Memory,
    string BootMode,
    string Packages,
    bool Clipboard);

internal sealed record NetworkCreateRequest(string Name, bool Internal);
internal sealed record PortPublishRequest(string Host, int GuestPort, string Protocol);

internal sealed record ImportFileRequest(string HostPath, string GuestPath, bool Executable);
internal sealed record SharedFolderRequest(string HostPath, string Alias, string GuestPath, bool ReadOnly);

internal static partial class ManagerDialogs
{
    public static async Task<NetworkCreateRequest?> PromptNetworkAsync(FrameworkElement owner)
    {
        var dialog = MakeDialog(owner, S.T("Create network"));
        var body = new StackPanel { Spacing = 12, MinWidth = 400 };
        var name = new TextBox { Header = S.T("Network name"), PlaceholderText = "work" };
        var internalOnly = new CheckBox { Content = S.T("Internal network only"), IsChecked = false };
        AutomationProperties.SetAutomationId(name, "network.create.name");
        AutomationProperties.SetAutomationId(internalOnly, "network.create.internal");
        body.Children.Add(name);
        body.Children.Add(internalOnly);
        body.Children.Add(Ui.Label(S.T("NAT enables external access. Internal networks keep local traffic and DNS only."), 12.5, secondary: true, scope: owner));
        dialog.Content = body;
        dialog.PrimaryButtonText = S.T("Create");
        dialog.CloseButtonText = S.T("Cancel");
        dialog.IsPrimaryButtonEnabled = false;
        name.TextChanged += (_, _) => dialog.IsPrimaryButtonEnabled = !string.IsNullOrWhiteSpace(name.Text);
        return await dialog.ShowAsync() == ContentDialogResult.Primary
            ? new NetworkCreateRequest(name.Text.Trim(), internalOnly.IsChecked == true) : null;
    }

    public static async Task<PortPublishRequest?> PromptPublicationAsync(FrameworkElement owner)
    {
        var dialog = MakeDialog(owner, S.T("Publish port"));
        var body = new StackPanel { Spacing = 12, MinWidth = 400 };
        var host = new TextBox { Header = S.T("Host address and port"), Text = "127.0.0.1:8080" };
        var guest = new NumberBox { Header = S.T("Guest port"), Minimum = 1, Maximum = 65535, Value = 80, SmallChange = 1, SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Compact };
        var protocol = new ComboBox { Header = S.T("Protocol"), HorizontalAlignment = HorizontalAlignment.Stretch };
        protocol.Items.Add("TCP"); protocol.Items.Add("UDP"); protocol.SelectedIndex = 0;
        var error = Ui.Label("", 12.5, scope: owner);
        error.Foreground = new SolidColorBrush(Ui.ErrorRed);
        AutomationProperties.SetAutomationId(host, "network.publish.host");
        AutomationProperties.SetAutomationId(guest, "network.publish.guest");
        AutomationProperties.SetAutomationId(protocol, "network.publish.protocol");
        body.Children.Add(host); body.Children.Add(guest); body.Children.Add(protocol); body.Children.Add(error);
        dialog.Content = body;
        dialog.PrimaryButtonText = S.T("Add");
        dialog.CloseButtonText = S.T("Cancel");
        PortPublishRequest? request = null;
        dialog.PrimaryButtonClick += (_, e) =>
        {
            if (!System.Net.IPEndPoint.TryParse(host.Text.Trim(), out var endpoint) || endpoint.Port == 0 ||
                double.IsNaN(guest.Value) || guest.Value < 1 || guest.Value > 65535 || guest.Value != Math.Truncate(guest.Value))
            {
                e.Cancel = true;
                error.Text = S.T("Use a numeric IP address and ports from 1 to 65535.");
                return;
            }
            request = new PortPublishRequest(endpoint.ToString(), (int)guest.Value, protocol.SelectedIndex == 0 ? "tcp" : "udp");
        };
        return await dialog.ShowAsync() == ContentDialogResult.Primary ? request : null;
    }

    public static void CopyToClipboard(string text)
    {
        var package = new DataPackage();
        package.SetText(text);
        Clipboard.SetContent(package);
    }

    private static ContentDialog MakeDialog(FrameworkElement owner, string title) =>
        new()
        {
            Title = title,
            XamlRoot = owner.XamlRoot,
            RequestedTheme = owner.ActualTheme,
        };

    public static async Task<bool> ConfirmAsync(
        FrameworkElement owner,
        string title,
        string message,
        string confirmLabel,
        bool primaryAccent = true)
    {
        var dialog = MakeDialog(owner, title);
        dialog.Content = Ui.Label(message, 13.5, secondary: true, scope: owner);
        dialog.PrimaryButtonText = confirmLabel;
        dialog.CloseButtonText = S.T("Cancel");
        if (primaryAccent) dialog.DefaultButton = ContentDialogButton.Primary;
        return await dialog.ShowAsync() == ContentDialogResult.Primary;
    }

    public static async Task ShowMessageAsync(FrameworkElement owner, string title, string message)
    {
        var dialog = MakeDialog(owner, title);
        dialog.Content = Ui.Label(message, 13.5, secondary: true, scope: owner, selectable: true);
        dialog.CloseButtonText = S.T("OK");
        await dialog.ShowAsync();
    }

    public static async Task<bool> ShowConflictAsync(FrameworkElement owner)
    {
        var dialog = MakeDialog(owner, S.T("Configuration changed outside the manager"));
        dialog.Content = Ui.Label(S.T("Reload the latest configuration and review your draft again before saving."), 13.5, secondary: true, scope: owner);
        dialog.PrimaryButtonText = S.T("Reload and Review");
        dialog.CloseButtonText = S.T("Cancel");
        dialog.DefaultButton = ContentDialogButton.Primary;
        return await dialog.ShowAsync() == ContentDialogResult.Primary;
    }

    public static async Task ShowTomlPreviewAsync(FrameworkElement owner, string envName, string toml)
    {
        var dialog = MakeDialog(owner, $"{envName} · {S.T("Effective TOML preview")}");
        dialog.Resources["ContentDialogMaxWidth"] = 780.0;
        var body = new StackPanel { Spacing = 12, Width = 680 };
        body.Children.Add(Ui.Label(S.T("Uses the same configuration model as the CLI. Host grants are stored separately."), 12.5, secondary: true, scope: owner));
        var (viewer, _, _) = Ui.MonospaceScrollViewer(toml, owner, height: 420, wrap: false);
        body.Children.Add(viewer);
        dialog.Content = body;
        dialog.PrimaryButtonText = S.T("Copy TOML");
        dialog.CloseButtonText = S.T("Close");
        dialog.PrimaryButtonClick += (_, e) =>
        {
            e.Cancel = true;
            CopyToClipboard(toml);
            dialog.PrimaryButtonText = S.T("Copied");
        };
        await dialog.ShowAsync();
    }

    public static async Task<bool> ConfirmSaveDiffAsync(
        FrameworkElement owner,
        string envName,
        IReadOnlyList<FieldChange> changes)
    {
        var dialog = MakeDialog(owner, S.T("Save configuration?"));
        dialog.Resources["ContentDialogMaxWidth"] = 720.0;
        var body = new StackPanel { Spacing = 12, MaxWidth = 640 };
        body.Children.Add(Ui.Label($"{envName} — {S.T("The running environment continues unchanged. Saved settings apply on the next start.")}", 13, secondary: true, scope: owner));

        if (changes.Count == 0)
        {
            body.Children.Add(Ui.Label(S.T("No effective changes detected."), 13, secondary: false, scope: owner));
        }
        else
        {
            var rows = changes.Select(change =>
            {
                var diffText = new TextBlock
                {
                    Text = $"{change.Before}  →  {change.After}",
                    FontFamily = new FontFamily("Cascadia Mono, Consolas, Courier New"),
                    FontSize = 12.5,
                    Foreground = Ui.ThemeBrush("TextPrimary", owner),
                    TextWrapping = TextWrapping.Wrap,
                    IsTextSelectionEnabled = true,
                };
                var row = new StackPanel { Spacing = 6, Margin = new Thickness(16, 12, 16, 12) };
                row.Children.Add(Ui.Label(change.Path, 12.5, semiBold: true, scope: owner));
                row.Children.Add(diffText);
                return row;
            }).ToArray();

            body.Children.Add(new ScrollViewer
            {
                MaxHeight = 280,
                Content = Ui.CardGroup(rows, owner),
            });
        }

        dialog.Content = body;
        dialog.PrimaryButtonText = S.T("Save");
        dialog.CloseButtonText = S.T("Cancel");
        dialog.DefaultButton = ContentDialogButton.Primary;
        return await dialog.ShowAsync() == ContentDialogResult.Primary;
    }

    public static async Task<string?> PromptRunApplicationAsync(FrameworkElement owner, string envName)
    {
        var dialog = MakeDialog(owner, $"{envName} · {S.T("Run Linux Application")}");
        var body = new StackPanel { Spacing = 12, MinWidth = 440 };
        body.Children.Add(Ui.Label(S.T("Enter a Linux command to launch inside this running environment. Wayland apps open as native Windows windows."), 12.5, secondary: true, scope: owner));

        var commandBox = new TextBox
        {
            Header = S.T("Linux command"),
            PlaceholderText = "gtk3-demo",
        };
        body.Children.Add(commandBox);

        var quickRow = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        quickRow.Children.Add(Ui.Label(S.T("Quick launch"), 12, secondary: true, scope: owner));
        foreach (var preset in new[] { "foot", "gtk3-demo", "vkcube" })
        {
            var chip = new Button
            {
                Content = preset,
                Padding = new Thickness(10, 4, 10, 4),
                CornerRadius = new CornerRadius(14),
                FontSize = 12,
            };
            chip.Click += (_, _) => commandBox.Text = preset;
            quickRow.Children.Add(chip);
        }
        body.Children.Add(quickRow);

        dialog.Content = body;
        dialog.PrimaryButtonText = S.T("Run");
        dialog.CloseButtonText = S.T("Cancel");
        dialog.DefaultButton = ContentDialogButton.Primary;

        if (await dialog.ShowAsync() == ContentDialogResult.Primary && !string.IsNullOrWhiteSpace(commandBox.Text))
            return commandBox.Text.Trim();
        return null;
    }

    public static async Task<ImportFileRequest?> PromptImportFileAsync(FrameworkElement owner, IntPtr hwnd, string envName)
    {
        var dialog = MakeDialog(owner, $"{envName} · {S.T("Import file into environment")}");
        var body = new StackPanel { Spacing = 14, MinWidth = 460 };

        var hostBox = new TextBox
        {
            Header = S.T("Host file"),
            PlaceholderText = @"C:\path\to\file",
            HorizontalAlignment = HorizontalAlignment.Stretch,
        };
        var browse = new Button
        {
            Content = S.T("Choose File…"),
            VerticalAlignment = VerticalAlignment.Bottom,
        };
        var hostRow = new Grid { ColumnSpacing = 8 };
        hostRow.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        hostRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        Grid.SetColumn(hostBox, 0);
        Grid.SetColumn(browse, 1);
        hostRow.Children.Add(hostBox);
        hostRow.Children.Add(browse);

        var guestBox = new TextBox
        {
            Header = S.T("Guest destination path"),
            PlaceholderText = "/tmp/file",
        };
        var executableCheck = new CheckBox
        {
            Content = S.T("Mark as executable (chmod +x)"),
        };
        var errorLabel = Ui.Label("", 12, scope: owner);
        errorLabel.Foreground = new SolidColorBrush(Ui.ErrorRed);
        errorLabel.Visibility = Visibility.Collapsed;

        browse.Click += async (_, _) =>
        {
            var picked = await PickFileAsync(hwnd);
            if (!string.IsNullOrEmpty(picked))
            {
                hostBox.Text = picked;
                if (string.IsNullOrWhiteSpace(guestBox.Text))
                    guestBox.Text = "/tmp/" + Path.GetFileName(picked);
            }
        };

        body.Children.Add(hostRow);
        body.Children.Add(guestBox);
        body.Children.Add(Ui.Label(S.T("Absolute Linux path (e.g. /tmp/tool). Existing files are never overwritten."), 12, secondary: true, scope: owner));
        body.Children.Add(executableCheck);
        body.Children.Add(errorLabel);

        dialog.Content = body;
        dialog.PrimaryButtonText = S.T("Import");
        dialog.CloseButtonText = S.T("Cancel");
        dialog.DefaultButton = ContentDialogButton.Primary;

        dialog.PrimaryButtonClick += (_, e) =>
        {
            if (string.IsNullOrWhiteSpace(hostBox.Text) || !File.Exists(hostBox.Text.Trim()))
            {
                e.Cancel = true;
                errorLabel.Text = S.T("Please choose a valid host file.");
                errorLabel.Visibility = Visibility.Visible;
                return;
            }
            if (string.IsNullOrWhiteSpace(guestBox.Text) || !guestBox.Text.Trim().StartsWith('/'))
            {
                e.Cancel = true;
                errorLabel.Text = S.T("Absolute Linux path (e.g. /tmp/tool). Existing files are never overwritten.");
                errorLabel.Visibility = Visibility.Visible;
            }
        };

        if (await dialog.ShowAsync() == ContentDialogResult.Primary)
            return new ImportFileRequest(hostBox.Text.Trim(), guestBox.Text.Trim(), executableCheck.IsChecked == true);
        return null;
    }

    public static async Task<SharedFolderRequest?> PromptSharedFolderAsync(
        FrameworkElement owner,
        IntPtr hwnd,
        string envName,
        IReadOnlyCollection<string> existingAliases)
    {
        var picked = await PickFolderAsync(hwnd);
        if (string.IsNullOrEmpty(picked)) return null;

        var leaf = Path.GetFileName(picked.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar));
        var sanitized = new string((leaf ?? "").Where(c => char.IsAsciiLetterOrDigit(c) || c is '-' or '_').ToArray());
        if (string.IsNullOrEmpty(sanitized)) sanitized = "project";
        var defaultAlias = sanitized;
        for (var i = 2; existingAliases.Contains(defaultAlias, StringComparer.OrdinalIgnoreCase); i++)
            defaultAlias = $"{sanitized}-{i}";

        var dialog = MakeDialog(owner, $"{envName} · {S.T("Shared Folder")}");
        var body = new StackPanel { Spacing = 12, MinWidth = 460 };
        body.Children.Add(Ui.Label(S.T("The host path stays in this Windows PC's grants. TOML stores only the share alias and guest path."), 12.5, secondary: true, scope: owner));

        var hostBox = new TextBox { Header = S.T("Host folder"), Text = picked, IsReadOnly = true };
        var aliasBox = new TextBox { Header = S.T("Share alias"), Text = defaultAlias, PlaceholderText = "project" };
        var guestBox = new TextBox { Header = S.T("Guest path"), Text = "/mnt/" + defaultAlias, PlaceholderText = "/mnt/project" };
        var roCheck = new CheckBox { Content = S.T("Read only"), IsChecked = false };
        var errorLabel = Ui.Label("", 12, scope: owner);
        errorLabel.Foreground = new SolidColorBrush(Ui.ErrorRed);
        errorLabel.Visibility = Visibility.Collapsed;

        AutomationProperties.SetAutomationId(aliasBox, "share.alias");
        AutomationProperties.SetAutomationId(guestBox, "share.guest");
        AutomationProperties.SetAutomationId(roCheck, "share.readonly");

        body.Children.Add(hostBox);
        body.Children.Add(aliasBox);
        body.Children.Add(guestBox);
        body.Children.Add(roCheck);
        body.Children.Add(errorLabel);

        dialog.Content = body;
        dialog.PrimaryButtonText = S.T("Continue");
        dialog.CloseButtonText = S.T("Cancel");
        dialog.DefaultButton = ContentDialogButton.Primary;

        dialog.PrimaryButtonClick += (_, e) =>
        {
            var alias = aliasBox.Text.Trim();
            var target = guestBox.Text.Trim();
            if (!Directory.Exists(picked))
            {
                e.Cancel = true;
                errorLabel.Text = S.T("Please choose an existing host folder.");
                errorLabel.Visibility = Visibility.Visible;
                return;
            }
            if (string.IsNullOrEmpty(alias) || !alias.All(c => char.IsAsciiLetterOrDigit(c) || c is '-' or '_'))
            {
                e.Cancel = true;
                errorLabel.Text = S.T("Share alias must use letters, numbers, '-' or '_'.");
                errorLabel.Visibility = Visibility.Visible;
                return;
            }
            if (!target.StartsWith('/') || target == "/")
            {
                e.Cancel = true;
                errorLabel.Text = S.T("Guest path must be an absolute path starting with '/' (not '/').");
                errorLabel.Visibility = Visibility.Visible;
            }
        };

        if (await dialog.ShowAsync() == ContentDialogResult.Primary)
            return new SharedFolderRequest(picked, aliasBox.Text.Trim(), guestBox.Text.Trim(), roCheck.IsChecked == true);
        return null;
    }

    public static async Task ShowNoticesAsync(FrameworkElement owner, string title, string text)
    {
        var dialog = MakeDialog(owner, title);
        dialog.Resources["ContentDialogMaxWidth"] = 760.0;
        var body = new StackPanel { Spacing = 12, Width = 640 };
        body.Children.Add(Ui.Label(S.T("Trames is licensed under GPL-3.0-or-later."), 12.5, secondary: true, scope: owner));
        var (viewer, _, _) = Ui.MonospaceScrollViewer(text, owner, height: 380, wrap: true);
        body.Children.Add(viewer);
        dialog.Content = body;
        dialog.CloseButtonText = S.T("Close");
        await dialog.ShowAsync();
    }

    public static async Task ShowDiagnosticsAsync(FrameworkElement owner, string report)
    {
        var dialog = MakeDialog(owner, S.T("Diagnostics Report"));
        dialog.Resources["ContentDialogMaxWidth"] = 760.0;
        var body = new StackPanel { Spacing = 12, Width = 640 };
        var (viewer, _, _) = Ui.MonospaceScrollViewer(report, owner, height: 380, wrap: true);
        body.Children.Add(viewer);
        dialog.Content = body;
        dialog.PrimaryButtonText = S.T("Copy Report");
        dialog.CloseButtonText = S.T("Close");
        dialog.PrimaryButtonClick += (_, e) =>
        {
            e.Cancel = true;
            CopyToClipboard(report);
            dialog.PrimaryButtonText = S.T("Copied");
        };
        await dialog.ShowAsync();
    }

    public static async Task<CreateRequest?> ShowCreateWizardAsync(FrameworkElement owner, IntPtr hwnd, IReadOnlyCollection<string> existingNames, bool defaultClipboard)
    {
        var step = 0;
        var kind = "alpine";
        var bootMode = "shell";
        var envName = "";
        var sourcePath = "";
        var clipboard = defaultClipboard;
        var packages = "standard";
        var presets = new[] {
            (Id: "standard", Title: S.T("Daily tools (default)"), Help: S.T("Git, curl, SSH, editors, networking and archive tools.")),
            (Id: "development", Title: S.T("Daily + development tools"), Help: S.T("Daily tools plus C/C++, Python, pip, venv, CMake and Ninja.")),
            (Id: "minimal", Title: S.T("Minimal base"), Help: S.T("Debian with Bash and whiptail only. No additional tool set.")),
        };
        var choices = new (string Id, string Glyph, string Title, string Subtitle)[]
        {
            ("alpine", "\uE756", S.T("Alpine Linux"), S.T("Small image with musl and apk.")),
            ("debian", "\uE770", S.T("Debian Linux"), S.T("Bash, optional systemd and tool presets.")),
            ("custom", "\uE8B7", S.T("Custom amd64 rootfs"), S.T("Import a tar archive or directory.")),
            ("profile", "\uE943", S.T("From a TOML profile"), S.T("Create a fresh image using saved settings.")),
            ("backup", "\uE777", S.T("Restore a backup"), S.T("Verify and restore a Trames backup.")),
            ("store", "\uE8C8", S.T("Import existing store"), S.T("Copy a stopped private store.")),
        };
        var sha256 = "";
        object? selectedCpus = "all";
        object? selectedMemory = "auto";
        var validationError = "";

        var dialog = MakeDialog(owner, S.T("New Environment"));
        dialog.Resources["ContentDialogMaxWidth"] = 720.0;
        // The dialog's content presenter subtracts its own padding. A content
        // MinWidth can exceed that constraint and clip the cards' right edge.
        var container = new StackPanel { Spacing = 14, MaxWidth = 640 };
        var scroll = new ScrollViewer
        {
            Content = container,
            MaxHeight = Math.Clamp(owner.ActualHeight - 210, 220, 580),
            HorizontalScrollMode = ScrollMode.Disabled,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
        };
        dialog.Content = scroll;
        dialog.CloseButtonText = S.T("Cancel");
        dialog.DefaultButton = ContentDialogButton.Primary;

        void RenderWizard()
        {
            container.Children.Clear();
            scroll.ChangeView(null, 0, null, true);
            var imported = kind is "profile" or "backup" or "store";
            var source = choices.First(c => c.Id == kind);
            var stepTitles = new[]
            {
                S.T("1 · Choose source"),
                S.T("2 · Configure"),
                S.T("3 · Review and authorize"),
            };

            // Step indicator pills
            var stepper = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            for (var i = 0; i < stepTitles.Length; i++)
            {
                stepper.Children.Add(Ui.Badge(stepTitles[i], highlight: i == step, scope: owner));
            }
            container.Children.Add(stepper);

            if (step == 0)
            {
                var cards = new Grid { RowSpacing = 8, ColumnSpacing = 8 };
                cards.ColumnDefinitions.Add(new ColumnDefinition());
                cards.ColumnDefinitions.Add(new ColumnDefinition());
                for (var i = 0; i < 3; i++) cards.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
                foreach (var choice in choices)
                {
                    var selected = kind == choice.Id;
                    var row = new Grid { ColumnSpacing = 8, Padding = new Thickness(10, 13, 10, 13) };
                    row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                    row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
                    row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

                    var iconBox = new Border
                    {
                        Width = 34,
                        Height = 34,
                        CornerRadius = new CornerRadius(7),
                        Background = Ui.ThemeBrush("IconWell", owner),
                        Child = Ui.Glyph(choice.Glyph, 16, Ui.ThemeBrush("TextPrimary", owner)),
                    };
                    var textStack = new StackPanel { Spacing = 2, VerticalAlignment = VerticalAlignment.Center };
                    textStack.Children.Add(Ui.Label(choice.Title, 13.5, semiBold: true, scope: owner));
                    textStack.Children.Add(Ui.Label(choice.Subtitle, 12, secondary: true, scope: owner));

                    var radio = new FontIcon
                    {
                        Glyph = selected ? "\uE73E" : "\uEA3A",
                        FontFamily = new FontFamily("Segoe Fluent Icons, Segoe MDL2 Assets"),
                        FontSize = 15,
                        Foreground = selected
                            ? new SolidColorBrush(Ui.RunningGreen)
                            : Ui.ThemeBrush("TextTertiary", owner),
                        VerticalAlignment = VerticalAlignment.Center,
                    };

                    Grid.SetColumn(iconBox, 0);
                    Grid.SetColumn(textStack, 1);
                    Grid.SetColumn(radio, 2);
                    row.Children.Add(iconBox);
                    row.Children.Add(textStack);
                    row.Children.Add(radio);

                    var btn = new Button
                    {
                        Content = row,
                        HorizontalAlignment = HorizontalAlignment.Stretch,
                        HorizontalContentAlignment = HorizontalAlignment.Stretch,
                        VerticalAlignment = VerticalAlignment.Stretch,
                        Padding = new Thickness(0),
                        CornerRadius = new CornerRadius(8),
                        Background = Ui.ThemeBrush(selected ? "NavActive" : "CardBackground", owner),
                        BorderBrush = selected
                            ? new SolidColorBrush(Ui.RunningGreen)
                            : Ui.ThemeBrush("CardBorder", owner),
                        BorderThickness = new Thickness(selected ? 1.5 : 1),
                    };
                    AutomationProperties.SetAutomationId(btn, "environment.create.source." + choice.Id);
                    AutomationProperties.SetName(btn, choice.Title);
                    AutomationProperties.SetHelpText(btn, choice.Subtitle);
                    var captured = choice.Id;
                    btn.Click += (_, _) =>
                    {
                        if (kind != captured)
                        {
                            sourcePath = sha256 = "";
                            bootMode = "shell";
                            kind = captured;
                        }
                        validationError = "";
                        RenderWizard();
                    };
                    Grid.SetColumn(btn, cards.Children.Count % 2);
                    Grid.SetRow(btn, cards.Children.Count / 2);
                    cards.Children.Add(btn);
                }
                container.Children.Add(Ui.Label(S.T("Linux images · amd64"), 13, semiBold: true, scope: owner));
                container.Children.Add(cards);
                container.Children.Add(Ui.Label(S.T("Profiles and imports get a new identity. The original environment stays unchanged."), 12, secondary: true, scope: owner));
            }
            else if (step == 1)
            {
                var nameBox = new TextBox
                {
                    Header = S.T("Environment name"),
                    PlaceholderText = kind == "debian" ? "debian-dev" : kind == "alpine" ? "alpine-dev" : "linux-dev",
                    Text = envName,
                };
                AutomationProperties.SetAutomationId(nameBox, "environment.create.name");
                nameBox.TextChanged += (_, _) => envName = nameBox.Text;
                container.Children.Add(nameBox);
                container.Children.Add(Ui.Label(S.T("Use letters, numbers, '-' or '_' (max 40 characters)."), 11.5, secondary: true, scope: owner));

                if (kind == "custom" || imported)
                {
                    var pathBox = new TextBox
                    {
                        Header = kind == "custom" ? S.T("Rootfs path") : source.Title,
                        PlaceholderText = source.Subtitle,
                        Text = sourcePath,
                    };
                    AutomationProperties.SetAutomationId(pathBox, "environment.create.path");
                    pathBox.TextChanged += (_, _) => sourcePath = pathBox.Text;

                    var pickFile = new Button { Content = S.T("Choose File…") };
                    var pickDir = new Button { Content = S.T("Choose Folder…") };
                    pickFile.Click += async (_, _) =>
                    {
                        var f = await PickFileAsync(hwnd);
                        if (!string.IsNullOrEmpty(f)) { sourcePath = f; pathBox.Text = f; }
                    };
                    pickDir.Click += async (_, _) =>
                    {
                        var d = await PickFolderAsync(hwnd);
                        if (!string.IsNullOrEmpty(d)) { sourcePath = d; pathBox.Text = d; }
                    };

                    var buttons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
                    if (kind != "store") buttons.Children.Add(pickFile);
                    if (kind is "custom" or "store") buttons.Children.Add(pickDir);

                    var shaBox = new TextBox
                    {
                        Header = S.T("Optional SHA-256 checksum"),
                        PlaceholderText = S.T("Leave empty to skip checksum verification"),
                        Text = sha256,
                    };
                    shaBox.TextChanged += (_, _) => sha256 = shaBox.Text;

                    container.Children.Add(pathBox);
                    container.Children.Add(buttons);
                    if (kind == "custom") container.Children.Add(shaBox);
                    if (imported) container.Children.Add(Ui.Label(kind switch
                    {
                        "profile" => S.T("The profile supplies the image, boot mode, CPU and memory. Local image paths resolve relative to the TOML file."),
                        "backup" => S.T("Choose an amd64 Trames backup. Its inventory and checksums are verified before restore."),
                        _ => S.T("Choose the store directory containing manifest and objects. Stop the source environment first."),
                    }, 12, secondary: true, scope: owner));
                }

                if (!imported)
                {
                    var rows = new List<UIElement>();
                    var boot = new ComboBox { Width = 190, IsEnabled = kind != "alpine" };
                    AutomationProperties.SetAutomationId(boot, "environment.create.boot");
                    AutomationProperties.SetName(boot, S.T("Boot mode"));
                    boot.Items.Add("shell");
                    if (kind != "alpine") boot.Items.Add("systemd");
                    boot.SelectedIndex = bootMode == "systemd" ? 1 : 0;
                    boot.SelectionChanged += (_, _) => { if (boot.SelectedIndex >= 0) bootMode = boot.SelectedIndex == 1 ? "systemd" : "shell"; };
                    rows.Add(Ui.SettingRow(S.T("Boot mode"), ManagerModelHelpers.BootHelp(kind), boot, owner, "\uE7E8"));
                    if (kind == "debian")
                    {
                        var tools = new ComboBox { Width = 228 };
                        AutomationProperties.SetAutomationId(tools, "environment.create.packages");
                        AutomationProperties.SetName(tools, S.T("Debian tools"));
                        foreach (var preset in presets) tools.Items.Add(preset.Title);
                        tools.SelectedIndex = Array.FindIndex(presets, p => p.Id == packages);
                        var note = Ui.Label(presets[tools.SelectedIndex].Help, 12, secondary: true, scope: owner);
                        tools.SelectionChanged += (_, _) =>
                        {
                            if (tools.SelectedIndex < 0) return;
                            packages = presets[tools.SelectedIndex].Id;
                            note.Text = presets[tools.SelectedIndex].Help;
                        };
                        rows.Add(Ui.SettingRow(S.T("Debian tools"), S.T("All presets download whiptail for interactive setup."), tools, owner, "\uE7B8"));
                        rows.Add(new Border { Padding = new Thickness(14, 8, 14, 8), Child = note });
                    }
                    var cpuCombo = Ui.ResourceCombo("resources.cpus", selectedCpus, v => selectedCpus = v);
                    var memCombo = Ui.ResourceCombo("resources.memory", selectedMemory, v => selectedMemory = v);
                    AutomationProperties.SetName(cpuCombo, S.T("CPU cores"));
                    AutomationProperties.SetName(memCombo, S.T("Memory"));
                    rows.Add(Ui.SettingRow(S.T("CPU cores"), S.T("all, or a positive core count"), cpuCombo, owner, "\uE950"));
                    rows.Add(Ui.SettingRow(S.T("Memory"), S.T("auto shares host memory; a size is a demand-backed limit"), memCombo, owner, "\uE964"));
                    container.Children.Add(Ui.CardGroup(rows, owner));
                }
            }
            else
            {
                var review = new List<UIElement>();
                void Add(string label, string value)
                {
                    var text = Ui.Label(value, 13, scope: owner);
                    text.MaxWidth = 300;
                    review.Add(Ui.SettingRow(S.T(label), null, text, owner));
                }
                Add("Environment name", envName);
                Add("Source", source.Title);
                if (sourcePath.Length != 0) Add("Path", sourcePath);
                if (kind == "custom" && sha256.Length != 0) Add("SHA-256", sha256);
                if (!imported)
                {
                    Add("Boot mode", bootMode);
                    if (kind == "debian") Add("Debian tools", presets.First(p => p.Id == packages).Title);
                    Add("CPU cores", ManagerModelHelpers.FormatDisplayValue("resources.cpus", selectedCpus));
                    Add("Memory", ManagerModelHelpers.FormatDisplayValue("resources.memory", selectedMemory));
                }
                container.Children.Add(Ui.CardGroup(review, owner));
                var allow = new CheckBox { Content = S.T("Allow clipboard access for guest integrations"), IsChecked = clipboard };
                AutomationProperties.SetAutomationId(allow, "environment.create.clipboard");
                allow.Checked += (_, _) => clipboard = true;
                allow.Unchecked += (_, _) => clipboard = false;
                container.Children.Add(allow);
                container.Children.Add(Ui.Label(S.T("Windows Terminal copy and paste is separate. Imported environments do not inherit the source's host grants."), 12, secondary: true, scope: owner));
                container.Children.Add(Ui.Label(S.T("The new environment receives its own identity. Existing environments are not replaced."), 12, secondary: true, scope: owner));
            }

            if (!string.IsNullOrEmpty(validationError))
            {
                var err = Ui.Label(validationError, 12.5, scope: owner);
                err.Foreground = new SolidColorBrush(Ui.ErrorRed);
                container.Children.Insert(1, err);
            }

            dialog.PrimaryButtonText = step == 2 ? S.T("Create Environment") : S.T("Continue");
            dialog.SecondaryButtonText = step > 0 ? S.T("Back") : "";
        }

        RenderWizard();

        dialog.SecondaryButtonClick += (_, e) =>
        {
            e.Cancel = true;
            if (step > 0)
            {
                step--;
                validationError = "";
                RenderWizard();
            }
        };

        dialog.PrimaryButtonClick += (_, e) =>
        {
            if (step == 0)
            {
                e.Cancel = true;
                step = 1;
                validationError = "";
                RenderWizard();
                return;
            }
            if (step == 1)
            {
                e.Cancel = true;
                validationError = "";
                var trimmed = envName.Trim();
                if (trimmed.Length is < 1 or > 40 || !trimmed.All(c => char.IsAsciiLetterOrDigit(c) || c is '-' or '_'))
                {
                    validationError = S.T("Invalid name. Use letters, numbers, '-' or '_' (1–40 chars).");
                    RenderWizard();
                    return;
                }
                sourcePath = sourcePath.Trim();
                sha256 = sha256.Trim();
                if (existingNames.Contains(trimmed))
                    validationError = S.T("This environment name is already in use.");
                else if (kind is "profile" or "backup" && !File.Exists(sourcePath))
                    validationError = S.T("Choose an existing file.");
                else if (kind == "store" && !Directory.Exists(sourcePath))
                    validationError = S.T("Choose an existing store directory.");
                else if (kind == "custom" && !File.Exists(sourcePath) && !Directory.Exists(sourcePath))
                    validationError = S.T("Please choose a rootfs file or directory.");
                else if (kind == "custom" && sha256.Length > 0 && (Directory.Exists(sourcePath) || sha256.Length != 64 || !sha256.All(Uri.IsHexDigit)))
                    validationError = S.T("SHA-256 requires a file and 64 hexadecimal digits.");
                else if (kind is "debian" or "alpine" or "custom")
                {
                    if (selectedCpus is not "all" && (selectedCpus is not int count || count < 1 || count > Math.Min(32, Environment.ProcessorCount)))
                        validationError = S.T("Choose an available CPU count or all cores.");
                    else if (!System.Text.RegularExpressions.Regex.IsMatch(selectedMemory?.ToString() ?? "", @"^(auto|[1-9][0-9]*(GiB|MiB|KiB|B)?)$"))
                        validationError = S.T("Use auto or a positive memory size such as 4GiB.");
                }
                if (!string.IsNullOrEmpty(validationError))
                {
                    RenderWizard();
                    return;
                }
                envName = trimmed;
                validationError = "";
                step = 2;
                RenderWizard();
            }
        };

        if (await dialog.ShowAsync() == ContentDialogResult.Primary)
        {
            return new CreateRequest(
                envName.Trim(),
                kind,
                string.IsNullOrEmpty(sourcePath) ? null : sourcePath,
                kind == "custom" && !string.IsNullOrWhiteSpace(sha256) ? sha256.Trim() : null,
                selectedCpus,
                selectedMemory, bootMode, packages, clipboard);
        }
        return null;
    }

    private static async Task<string?> PickFileAsync(IntPtr hwnd)
    {
        var picker = new FileOpenPicker { SuggestedStartLocation = PickerLocationId.Downloads };
        picker.FileTypeFilter.Add("*");
        WinRT.Interop.InitializeWithWindow.Initialize(picker, hwnd);
        var file = await picker.PickSingleFileAsync();
        return file?.Path;
    }

    internal static async Task<string?> PickFolderAsync(IntPtr hwnd)
    {
        var picker = new FolderPicker { SuggestedStartLocation = PickerLocationId.Downloads };
        picker.FileTypeFilter.Add("*");
        WinRT.Interop.InitializeWithWindow.Initialize(picker, hwnd);
        var folder = await picker.PickSingleFolderAsync();
        return folder?.Path;
    }
}
