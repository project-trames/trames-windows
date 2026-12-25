// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using System.Text.Json;

namespace Trames.WinUI;

internal static partial class ManagerDialogs
{
    public static async Task<bool> EditKernelAsync(FrameworkElement owner, EnvironmentRow row,
        Func<string, Task> save)
    {
        var dialog = MakeDialog(owner, $"{row.Name} · {S.T("Startup kernel")}");
        dialog.PrimaryButtonText = S.T("Check and Save");
        dialog.CloseButtonText = S.T("Cancel");
        var body = new StackPanel { Spacing = 12, MinWidth = 390 };
        var profile = row.Deployment!;
        var mode = new ComboBox { Header = S.T("Next start"), HorizontalAlignment = HorizontalAlignment.Stretch };
        mode.Items.Add(S.T("Hosted · Run the kernel in Windows"));
        mode.Items.Add(S.T("Guest · Run the kernel in the WHPX VM"));
        mode.SelectedIndex = row.NextKernel == "Guest" ? 1 : 0;
        AutomationProperties.SetAutomationId(mode, "KernelMode");
        if (row.Running)
            body.Children.Add(Ui.Label($"{S.T("Running kernel")} · {row.CurrentKernel}", 13, scope: owner));
        body.Children.Add(mode);
        var guest = new StackPanel { Spacing = 10 };
        var savedCpus = profile["cpus"]?.GetValue<double>();
        var savedMemory = profile["memory_mib"]?.GetValue<double>();
        var autoResources = new CheckBox
        {
            Content = S.T("Automatic CPU and memory (follow environment settings)"),
            IsChecked = savedCpus is null && savedMemory is null,
        };
        AutomationProperties.SetAutomationId(autoResources, "Kernel.auto_resources");
        guest.Children.Add(autoResources);
        var resources = new Grid { ColumnSpacing = 12 };
        resources.ColumnDefinitions.Add(new ColumnDefinition());
        resources.ColumnDefinitions.Add(new ColumnDefinition());
        NumberBox Amount(string name, string header, double? saved, double fallback)
        {
            var box = new NumberBox { Header = S.T(header), Minimum = 1,
                Value = saved ?? fallback, SmallChange = 1,
                SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Compact };
            AutomationProperties.SetAutomationId(box, "Kernel." + name);
            return box;
        }
        var cpus = Amount("cpus", "CPU cores", savedCpus, Math.Min(Environment.ProcessorCount, 4));
        var memory = Amount("memory_mib", "Memory (MiB)", savedMemory, 4096);
        Grid.SetColumn(memory, 1);
        resources.Children.Add(cpus);
        resources.Children.Add(memory);
        guest.Children.Add(resources);
        var network = new ComboBox { Header = S.T("Guest network"), HorizontalAlignment = HorizontalAlignment.Stretch };
        network.Items.Add(S.T("Offline"));
        network.Items.Add(S.T("Outbound only"));
        network.Items.Add(S.T("Host access and port forwarding"));
        network.SelectedIndex = profile["network"]!.GetValue<string>() switch { "host" => 2, "outbound" => 1, _ => 0 };
        AutomationProperties.SetAutomationId(network, "KernelNetwork");
        guest.Children.Add(network);
        var ports = new TextBox { Header = S.T("Port forwarding · one rule per line"),
            AcceptsReturn = true, MinHeight = 68, MaxHeight = 124, TextWrapping = TextWrapping.NoWrap,
            PlaceholderText = "tcp,127.0.0.1:8080,80",
            Text = string.Join(Environment.NewLine, profile["publish"]!.AsArray().Select(p => p!.GetValue<string>())) };
        AutomationProperties.SetAutomationId(ports, "KernelPorts");
        ScrollViewer.SetVerticalScrollBarVisibility(ports, ScrollBarVisibility.Auto);
        guest.Children.Add(ports);
        var portInfo = Ui.Label(S.T("Use tcp,127.0.0.1:8080,80 for local access. Wildcard addresses can expose a service to other machines."), 12, secondary: true, scope: owner);
        guest.Children.Add(portInfo);
        var shares = new CheckBox { Content = S.T("Mount authorized shared folders"), IsChecked = profile["shares"]!.GetValue<bool>() };
        AutomationProperties.SetAutomationId(shares, "KernelShares");
        guest.Children.Add(shares);
        guest.Children.Add(Ui.Label(S.T("Guest uses installed VM images and existing permissions. Bridge networking is unavailable."), 12, secondary: true, scope: owner));
        body.Children.Add(guest);
        body.Children.Add(Ui.Label(S.T("Saving does not stop the environment. Check any kernel-specific service or proxy settings before restarting."), 12.5, secondary: true, scope: owner));
        var error = Ui.Label(row.DeploymentError ?? "", 12.5, scope: owner);
        error.Foreground = new SolidColorBrush(Ui.ErrorRed);
        body.Children.Add(error);
        void Update()
        {
            guest.Visibility = mode.SelectedIndex == 1 ? Visibility.Visible : Visibility.Collapsed;
            resources.Visibility = autoResources.IsChecked == true ? Visibility.Collapsed : Visibility.Visible;
            ports.Visibility = portInfo.Visibility = network.SelectedIndex == 2 || !string.IsNullOrWhiteSpace(ports.Text)
                ? Visibility.Visible : Visibility.Collapsed;
        }
        autoResources.Checked += (_, _) => Update();
        autoResources.Unchecked += (_, _) => Update();
        network.SelectionChanged += (_, _) => Update();
        mode.SelectionChanged += (_, _) => Update();
        Update();
        dialog.Content = new ScrollViewer { Content = body, MaxHeight = 490, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
        dialog.PrimaryButtonClick += async (_, e) =>
        {
            var deferral = e.GetDeferral();
            try
            {
                var useAuto = autoResources.IsChecked == true;
                if (!useAuto && (!double.IsFinite(cpus.Value) || !double.IsFinite(memory.Value) ||
                    cpus.Value != Math.Truncate(cpus.Value) || memory.Value != Math.Truncate(memory.Value)))
                    throw new ArgumentException(S.T("Enter whole numbers for CPU cores and memory."));
                var data = JsonSerializer.Serialize(new {
                    kernel = mode.SelectedIndex == 1 ? "guest" : "hosted",
                    cpus = useAuto ? (int?)null : checked((int)cpus.Value),
                    memory_mib = useAuto ? (long?)null : checked((long)memory.Value),
                    network = network.SelectedIndex switch { 2 => "host", 1 => "outbound", _ => "offline" },
                    shares = shares.IsChecked == true,
                    publish = ports.Text.Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
                });
                await save(data);
            }
            catch (Exception ex)
            {
                e.Cancel = true;
                error.Text = ex.Message;
                error.StartBringIntoView();
            }
            finally { deferral.Complete(); }
        };
        return await dialog.ShowAsync() == ContentDialogResult.Primary;
    }
}
