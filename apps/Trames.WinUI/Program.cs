// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI.Xaml;
using Microsoft.UI.Dispatching;
using System.Runtime.InteropServices;
using System.Diagnostics;

namespace Trames.WinUI;
internal static class Program
{
    internal static Process StartPresenter(string path)
    {
        var start = new ProcessStartInfo(Environment.ProcessPath!) { UseShellExecute = false, CreateNoWindow = true };
        start.ArgumentList.Add("--presenter"); start.ArgumentList.Add(path);
        return Process.Start(start) ?? throw new IOException("无法启动应用窗口。");
    }
    [STAThread]
    public static void Main(string[] args)
    {
        WinRT.ComWrappersSupport.InitializeComWrappers();
        Application.Start(initialization =>
        {
            SynchronizationContext.SetSynchronizationContext(
                new DispatcherQueueSynchronizationContext(DispatcherQueue.GetForCurrentThread()));
            _ = new TramesApplication(args);
        });
    }
}
public sealed partial class TramesApplication : Application
{
    private readonly string[] arguments;
    private Window? launcher;
    private SceneClient? presenter;
    public TramesApplication(string[] args) { InitializeComponent(); arguments = args; UnhandledException += (_, e) => Log(e.Exception); }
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
        else { launcher = new LauncherWindow(new BackendClient(arguments)); launcher.Activate(); }
    }
    private async Task FinishPresenterAsync()
    {
        try { if (presenter is not null) await presenter.Completion; }
        catch (Exception error) { Log(error); }
        finally { Exit(); }
    }
    internal static void Log(Exception error)
    {
        var directory = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Trames", "logs");
        Directory.CreateDirectory(directory);
        File.AppendAllText(Path.Combine(directory, "gui.log"), $"{DateTimeOffset.Now:o} {error}\n");
    }
}
