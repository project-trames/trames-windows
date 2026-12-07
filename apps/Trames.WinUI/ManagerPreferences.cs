// SPDX-License-Identifier: GPL-3.0-or-later
using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Trames.WinUI;

internal sealed class ManagerPreferences
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        WriteIndented = true,
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
    };

    [JsonPropertyName("theme")]
    public string Theme { get; set; } = "system";

    [JsonPropertyName("language")]
    public string Language { get; set; } = "system";

    [JsonPropertyName("terminal")]
    public string Terminal { get; set; } = "wt";

    [JsonPropertyName("selected_environment")]
    public string? SelectedEnvironment { get; set; }

    [JsonPropertyName("close_to_tray")]
    public bool CloseToTray { get; set; } = true;

    [JsonPropertyName("autostart_environments")]
    public List<string> AutoStartEnvironments { get; set; } = [];

    private static string PreferencesPath => Path.Combine(AppChannel.DataRoot, "manager-ui.json");

    public bool IsChinese =>
        Language switch
        {
            "zh-Hans" => true,
            "en" => false,
            _ => CultureInfo.CurrentUICulture.Name.StartsWith("zh", StringComparison.OrdinalIgnoreCase),
        };

    public static ManagerPreferences Load()
    {
        try
        {
            if (File.Exists(PreferencesPath))
            {
                var json = File.ReadAllText(PreferencesPath);
                var parsed = JsonSerializer.Deserialize<ManagerPreferences>(json, JsonOptions);
                if (parsed is not null)
                {
                    if (parsed.Theme is not ("system" or "light" or "dark")) parsed.Theme = "system";
                    if (parsed.Language is not ("system" or "zh-Hans" or "en")) parsed.Language = "system";
                    if (parsed.Terminal is not ("wt" or "foot" or "conhost")) parsed.Terminal = "wt";
                    return parsed;
                }
            }
        }
        catch (Exception error)
        {
            TramesApplication.Log(error);
        }
        return new ManagerPreferences();
    }

    public void Save()
    {
        try
        {
            Directory.CreateDirectory(AppChannel.DataRoot);
            var temp = PreferencesPath + ".tmp";
            File.WriteAllText(temp, JsonSerializer.Serialize(this, JsonOptions));
            File.Move(temp, PreferencesPath, overwrite: true);
        }
        catch (Exception error)
        {
            TramesApplication.Log(error);
        }
    }
}
