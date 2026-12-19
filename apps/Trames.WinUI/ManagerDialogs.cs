// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage.Pickers;
using Windows.UI;

namespace Trames.WinUI;

internal sealed record CreateRequest(
    string Name,
    string Kind,
    string? CustomRootfsPath,
    string? Sha256,
    object? Cpus,
    object? Memory,
    string BootMode);

internal sealed record NetworkCreateRequest(string Name, bool Internal);
internal sealed record PortPublishRequest(string Host, int GuestPort, string Protocol);

internal sealed record ImportFileRequest(string HostPath, string GuestPath, bool Executable);

internal static class ManagerDialogs
{
    public static async Task<NetworkCreateRequest?> PromptNetworkAsync(FrameworkElement owner)
    {
        var dialog = MakeDialog(owner, S.T("Create network"));
        var body = new StackPanel { Spacing = 12, MinWidth = 400 };
        var name = new TextBox { Header = S.T("Network name"), PlaceholderText = "work" };
        var internalOnly = new CheckBox { Content = S.T("Internal network only"), IsChecked = false };
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetAutomationId(name, "network.create.name");
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetAutomationId(internalOnly, "network.create.internal");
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
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetAutomationId(host, "network.publish.host");
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetAutomationId(guest, "network.publish.guest");
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetAutomationId(protocol, "network.publish.protocol");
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

    public static async Task<CreateRequest?> ShowCreateWizardAsync(FrameworkElement owner, IntPtr hwnd)
    {
        var step = 0;
        var kind = "alpine";
        var bootMode = "shell";
        var envName = "";
        var rootfsPath = "";
        var sha256 = "";
        object? selectedCpus = "all";
        object? selectedMemory = "auto";
        var validationError = "";

        var dialog = MakeDialog(owner, S.T("New Environment"));
        dialog.Resources["ContentDialogMaxWidth"] = 720.0;
        // The dialog's content presenter subtracts its own padding. A content
        // MinWidth can exceed that constraint and clip the cards' right edge.
        var container = new StackPanel { Spacing = 14, MaxWidth = 640 };
        dialog.Content = container;
        dialog.CloseButtonText = S.T("Cancel");
        dialog.DefaultButton = ContentDialogButton.Primary;

        void RenderWizard()
        {
            container.Children.Clear();
            var stepTitles = new[]
            {
                S.T("1 · Choose source"),
                S.T("2 · Configure"),
                S.T("3 · Review and confirm"),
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
                var choices = new (string Id, string Glyph, string Title, string Subtitle)[]
                {
                    ("alpine", "\uE756", S.T("Alpine — lightweight Linux (amd64)"), S.T("Fast boot, small footprint, musl libc and apk.")),
                    ("debian", "\uE770", S.T("Debian — full Linux ecosystem (amd64)"), S.T("Bash login shell. Setup downloads whiptail for interactive package configuration.")),
                    ("custom", "\uE8B7", S.T("Custom amd64 rootfs"), S.T("Import an amd64 Linux rootfs tar/tar.gz archive or directory.")),
                };

                var cards = new StackPanel { Spacing = 8 };
                foreach (var choice in choices)
                {
                    var selected = kind == choice.Id;
                    var row = new Grid { ColumnSpacing = 12, Padding = new Thickness(14, 12, 14, 12) };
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
                        Padding = new Thickness(0),
                        CornerRadius = new CornerRadius(8),
                        Background = Ui.ThemeBrush(selected ? "NavActive" : "CardBackground", owner),
                        BorderBrush = selected
                            ? new SolidColorBrush(Ui.RunningGreen)
                            : Ui.ThemeBrush("CardBorder", owner),
                        BorderThickness = new Thickness(selected ? 1.5 : 1),
                    };
                    Microsoft.UI.Xaml.Automation.AutomationProperties.SetAutomationId(btn, "environment.create.source." + choice.Id);
                    var captured = choice.Id;
                    btn.Click += (_, _) =>
                    {
                        if (kind != captured) bootMode = "shell";
                        kind = captured;
                        validationError = "";
                        RenderWizard();
                    };
                    cards.Children.Add(btn);
                }
                container.Children.Add(cards);
            }
            else if (step == 1)
            {
                var nameBox = new TextBox
                {
                    Header = S.T("Environment name"),
                    PlaceholderText = kind == "debian" ? "debian-dev" : kind == "alpine" ? "alpine-dev" : "custom-linux",
                    Text = envName,
                };
                Microsoft.UI.Xaml.Automation.AutomationProperties.SetAutomationId(nameBox, "environment.create.name");
                nameBox.TextChanged += (_, _) => envName = nameBox.Text;
                container.Children.Add(nameBox);
                container.Children.Add(Ui.Label(S.T("Use letters, numbers, '-' or '_' (max 40 characters)."), 11.5, secondary: true, scope: owner));

                if (kind == "custom")
                {
                    var pathBox = new TextBox
                    {
                        Header = S.T("Rootfs path"),
                        PlaceholderText = @"C:\path\to\rootfs.tar.gz",
                        Text = rootfsPath,
                    };
                    pathBox.TextChanged += (_, _) => rootfsPath = pathBox.Text;

                    var pickFile = new Button { Content = S.T("Choose File…") };
                    var pickDir = new Button { Content = S.T("Choose Folder…") };
                    pickFile.Click += async (_, _) =>
                    {
                        var f = await PickFileAsync(hwnd);
                        if (!string.IsNullOrEmpty(f)) { rootfsPath = f; pathBox.Text = f; }
                    };
                    pickDir.Click += async (_, _) =>
                    {
                        var d = await PickFolderAsync(hwnd);
                        if (!string.IsNullOrEmpty(d)) { rootfsPath = d; pathBox.Text = d; }
                    };

                    var buttons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
                    buttons.Children.Add(pickFile);
                    buttons.Children.Add(pickDir);

                    var shaBox = new TextBox
                    {
                        Header = S.T("Optional SHA-256 checksum"),
                        PlaceholderText = S.T("Leave empty to skip checksum verification"),
                        Text = sha256,
                    };
                    shaBox.TextChanged += (_, _) => sha256 = shaBox.Text;

                    container.Children.Add(pathBox);
                    container.Children.Add(buttons);
                    container.Children.Add(shaBox);
                }

                var boot = new ComboBox { Width = 150, IsEnabled = kind != "alpine" };
                Microsoft.UI.Xaml.Automation.AutomationProperties.SetAutomationId(boot, "environment.create.boot");
                boot.Items.Add("shell");
                if (kind != "alpine") boot.Items.Add("systemd");
                boot.SelectedIndex = bootMode == "systemd" ? 1 : 0;
                boot.SelectionChanged += (_, _) => bootMode = boot.SelectedIndex == 1 ? "systemd" : "shell";
                var cpuCombo = Ui.ResourceCombo("resources.cpus", selectedCpus, v => selectedCpus = v);
                var memCombo = Ui.ResourceCombo("resources.memory", selectedMemory, v => selectedMemory = v);
                container.Children.Add(Ui.CardGroup([
                    Ui.SettingRow(S.T("Boot mode"), ManagerModelHelpers.BootHelp(kind), boot, owner, "\uE7E8"),
                    Ui.SettingRow(S.T("CPU cores"), S.T("all, or a positive core count"), cpuCombo, owner, "\uE950"),
                    Ui.SettingRow(S.T("Memory"), S.T("auto shares host memory; a size is a demand-backed limit"), memCombo, owner, "\uE964"),
                ], owner));
            }
            else
            {
                var sourceLabel = kind switch
                {
                    "alpine" => "Alpine Linux (amd64)",
                    "debian" => "Debian Linux (amd64)",
                    _ => rootfsPath,
                };
                var sourceValue = Ui.Label(sourceLabel, 13, secondary: true, scope: owner);
                sourceValue.MaxWidth = 300;
                container.Children.Add(Ui.CardGroup([
                    Ui.SettingRow(S.T("Environment name"), null, Ui.Label(envName.Trim(), 13.5, semiBold: true, scope: owner), owner),
                    Ui.SettingRow(S.T("Source"), null, sourceValue, owner),
                    Ui.SettingRow(S.T("Boot mode"), null, Ui.Label(bootMode, 13, scope: owner), owner),
                    Ui.SettingRow(S.T("CPU cores"), null, Ui.Label(ManagerModelHelpers.FormatDisplayValue("resources.cpus", selectedCpus), 13, scope: owner), owner),
                    Ui.SettingRow(S.T("Memory"), null, Ui.Label(ManagerModelHelpers.FormatDisplayValue("resources.memory", selectedMemory), 13, scope: owner), owner),
                ], owner));
                container.Children.Add(Ui.Label(S.T("The new environment receives its own identity. Existing environments are not replaced."), 12, secondary: true, scope: owner));
            }

            if (!string.IsNullOrEmpty(validationError))
            {
                var err = Ui.Label(validationError, 12.5, scope: owner);
                err.Foreground = new SolidColorBrush(Ui.ErrorRed);
                container.Children.Add(err);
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
                var trimmed = envName.Trim();
                if (trimmed.Length is < 1 or > 40 || !trimmed.All(c => char.IsAsciiLetterOrDigit(c) || c is '-' or '_'))
                {
                    validationError = S.T("Invalid name. Use letters, numbers, '-' or '_' (1–40 chars).");
                    RenderWizard();
                    return;
                }
                if (kind == "custom" && string.IsNullOrWhiteSpace(rootfsPath))
                {
                    validationError = S.T("Please choose a rootfs file or directory.");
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
                kind == "custom" ? rootfsPath.Trim() : null,
                kind == "custom" && !string.IsNullOrWhiteSpace(sha256) ? sha256.Trim() : null,
                selectedCpus,
                selectedMemory, bootMode);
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

    private static async Task<string?> PickFolderAsync(IntPtr hwnd)
    {
        var picker = new FolderPicker { SuggestedStartLocation = PickerLocationId.Downloads };
        picker.FileTypeFilter.Add("*");
        WinRT.Interop.InitializeWithWindow.Initialize(picker, hwnd);
        var folder = await picker.PickSingleFolderAsync();
        return folder?.Path;
    }
}
