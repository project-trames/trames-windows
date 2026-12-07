// SPDX-License-Identifier: GPL-3.0-or-later
using System.Runtime.InteropServices;
namespace Trames.WinUI;
internal static class AppChannel
{
    internal static string Read(string directory)
    {
        var path = Path.Combine(directory, "trames-channel");
        if (!File.Exists(path)) return "dev";
        var value = File.ReadAllText(path).Trim();
        return value is "stable" or "dev" ? value : throw new IOException("trames-channel must be stable or dev");
    }
    internal static string Name { get; } = Read(AppContext.BaseDirectory);
    internal static string Title => Name == "dev" ? "Trames Dev" : "Trames";
    internal static string DataRoot => Environment.GetEnvironmentVariable("TRAMES_HOME") ?? Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), Name == "dev" ? "TramesDev" : "Trames");
    internal static void Initialize()
    {
        Environment.SetEnvironmentVariable("TRAMES_HOME", DataRoot);
        Marshal.ThrowExceptionForHR(SetCurrentProcessExplicitAppUserModelID("ProjectTrames." + Name));
    }
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern int SetCurrentProcessExplicitAppUserModelID(string appId);
}
