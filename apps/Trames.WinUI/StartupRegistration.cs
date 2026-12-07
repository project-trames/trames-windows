// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.Win32;

namespace Trames.WinUI;

internal static class StartupRegistration
{
    private const string RunKeyPath = @"Software\Microsoft\Windows\CurrentVersion\Run";
    private static string ValueName => $"ProjectTrames.{AppChannel.Name}";

    public static bool IsEnabled()
    {
        try
        {
            using var key = Registry.CurrentUser.OpenSubKey(RunKeyPath, writable: false);
            var value = key?.GetValue(ValueName) as string;
            if (string.IsNullOrWhiteSpace(value)) return false;
            var currentExe = Environment.ProcessPath;
            return string.IsNullOrEmpty(currentExe) ||
                   value.Contains(currentExe, StringComparison.OrdinalIgnoreCase);
        }
        catch (Exception ex)
        {
            TramesApplication.Log(ex);
            return false;
        }
    }

    public static void SetEnabled(bool enabled)
    {
        using var key = Registry.CurrentUser.CreateSubKey(RunKeyPath, writable: true);
        if (enabled)
        {
            var exe = Environment.ProcessPath ?? throw new InvalidOperationException("Cannot resolve executable path.");
            key.SetValue(ValueName, $"\"{exe}\" --tray", RegistryValueKind.String);
        }
        else
        {
            key.DeleteValue(ValueName, throwOnMissingValue: false);
        }
    }
}
