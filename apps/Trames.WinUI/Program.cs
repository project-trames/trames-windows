// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI.Xaml;
using Microsoft.UI.Dispatching;
using System.Diagnostics;

namespace Trames.WinUI;

internal static class Program
{
    internal static Process StartPresenter(string path)
    {
        var start = new ProcessStartInfo(Environment.ProcessPath!) { UseShellExecute = false, CreateNoWindow = true };
        start.ArgumentList.Add("--presenter");
        start.ArgumentList.Add(path);
        return Process.Start(start) ?? throw new IOException(S.T("Unable to start the application window."));
    }

    [STAThread]
    public static void Main(string[] args)
    {
        AppChannel.Initialize();
        var isPresenter = Array.IndexOf(args, "--presenter") >= 0;
        var startInTray = args.Any(a => a.Equals("--tray", StringComparison.OrdinalIgnoreCase));
        var noTray = args.Any(a => a.Equals("--no-tray", StringComparison.OrdinalIgnoreCase)) ||
                     Environment.GetEnvironmentVariable("TRAMES_CAPTURE_PAGES") == "1";

        SingleInstance? instance = null;
        if (!isPresenter && !noTray)
        {
            instance = SingleInstance.TryAcquire(signalExisting: !startInTray);
            if (instance is null) return;
        }

        try
        {
            WinRT.ComWrappersSupport.InitializeComWrappers();
            Application.Start(initialization =>
            {
                SynchronizationContext.SetSynchronizationContext(
                    new DispatcherQueueSynchronizationContext(DispatcherQueue.GetForCurrentThread()));
                _ = new TramesApplication(args, instance, startInTray, noTray);
            });
        }
        finally
        {
            instance?.Dispose();
        }
    }
}

public sealed partial class TramesApplication : Application
{
    private readonly string[] arguments;
    private readonly SingleInstance? singleInstance;
    private readonly bool startInTray;
    private readonly bool noTray;
    private Window? launcher;
    private SceneClient? presenter;

    internal TramesApplication(string[] args, SingleInstance? singleInstance, bool startInTray, bool noTray)
    {
        InitializeComponent();
        arguments = args;
        this.singleInstance = singleInstance;
        this.startInTray = startInTray;
        this.noTray = noTray;
        UnhandledException += (_, e) => Log(e.Exception);
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        var index = Array.IndexOf(arguments, "--presenter");
        if (index >= 0 && index + 1 < arguments.Length)
        {
            // A presenter owns only this environment's HWNDs and received native
            // capability slots. Exiting reclaims even unread exports after a
            // runtime crash; closing the launcher never owns this lifetime.
            launcher = new Window { Title = "Trames presentation host" };
            launcher.AppWindow.Hide();
            presenter = new SceneClient(arguments[index + 1], DispatcherQueue.GetForCurrentThread());
            _ = FinishPresenterAsync();
        }
        else
        {
            var manager = new LauncherWindow(new BackendClient(arguments), singleInstance, startInTray, noTray);
            launcher = manager;
            if (startInTray)
                manager.AppWindow.Hide();
            else
                manager.Activate();
        }
    }

    private async Task FinishPresenterAsync()
    {
        try { if (presenter is not null) await presenter.Completion; }
        catch (Exception error) { Log(error); }
        finally { Exit(); }
    }

    internal static void Log(Exception error)
    {
        var directory = Path.Combine(AppChannel.DataRoot, "logs");
        Directory.CreateDirectory(directory);
        File.AppendAllText(Path.Combine(directory, "gui.log"), $"{DateTimeOffset.Now:o} {error}\n");
    }
}
