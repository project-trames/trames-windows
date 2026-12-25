// SPDX-License-Identifier: GPL-3.0-or-later
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Trames.WinUI;

internal sealed record FieldDescriptor(
    string Path,
    string Title,
    string Section,
    string Kind,
    IReadOnlyList<string> Options,
    string Help);

internal sealed record CapabilityDescriptor(
    string Key,
    string Title,
    string Help,
    string Device);

internal sealed record NetworkDescriptor(
    string Name,
    bool Nat,
    IReadOnlyList<string> Members);

internal sealed record MountEntry(string Share, string Target, bool ReadOnly);

internal sealed class EnvironmentRow
{
    public required string Uuid { get; init; }
    public required string Name { get; init; }
    public string Type { get; init; } = "linux";
    public required string Distribution { get; init; }
    public string BootMode { get; init; } = "shell";
    public bool Running { get; init; }
    public JsonObject? Deployment { get; init; }
    public string? DeploymentError { get; init; }
    public string? ActiveMode { get; init; }
    public string NextKernel => Deployment?["kernel"]?.GetValue<string>() == "guest" ? "Guest" : "Hosted";
    public string CurrentKernel => ActiveMode switch { "guest" => "Guest", "hosted" => "Hosted", _ => S.T("Unknown") };
    public string KernelSummary => DeploymentError is not null ? S.T("Repair settings") :
        !Running ? NextKernel : CurrentKernel == NextKernel ? CurrentKernel : $"{CurrentKernel} → {NextKernel}";
    public string RawPath { get; init; } = "";
    public string DisplayPath => BackendClient.StripExtendedPrefix(RawPath);
    public string? ProfilePath { get; init; }
    public string Source { get; init; } = "host";
    public string SourceNote { get; init; } = "";
    public string? Control { get; init; }
    public string Revision { get; init; } = "";
    public string? Error { get; init; }
    public JsonObject? Config { get; init; }
    public JsonObject? Grants { get; init; }
    public string? GrantsError { get; init; }
    public bool Autostart { get; init; }
    public bool IsCreatingPlaceholder { get; init; }
    public bool HasConfig => Config is not null && string.IsNullOrEmpty(Error) && !IsCreatingPlaceholder;

    public string Key => !string.IsNullOrEmpty(Uuid) ? Uuid : !string.IsNullOrEmpty(RawPath) ? RawPath : Name;

    public string DistributionTitle =>
        string.IsNullOrEmpty(Distribution)
            ? "Linux"
            : char.ToUpperInvariant(Distribution[0]) + Distribution[1..];

    public string SystemSummary
    {
        get
        {
            if (IsCreatingPlaceholder) return S.T("Preparing environment…");
            if (!HasConfig) return S.T("Configuration needs attention.");
            return $"{DistributionTitle} · {BootMode} · {KernelSummary}";
        }
    }

    public string StateLabel =>
        IsCreatingPlaceholder
            ? S.T("Preparing environment…")
            : !HasConfig
                ? S.T("Configuration needs attention.")
                : Running ? S.T("Running") : S.T("Stopped");
}

internal sealed class ManagerSnapshot
{
    public int Version { get; init; } = 1;
    public string AppVersion { get; init; } = "";
    public string Channel { get; init; } = AppChannel.Name;
    public string Product { get; init; } = AppChannel.Title;
    public string RegistryRaw { get; init; } = AppChannel.DataRoot;
    public string RegistryDisplay => BackendClient.StripExtendedPrefix(RegistryRaw);
    public string GlobalPath { get; init; } = "";
    public bool DefaultClipboard { get; init; }
    public string? DefaultEnvironment { get; init; }
    public string? GlobalError { get; init; }
    public string? NetworksError { get; init; }
    public List<EnvironmentRow> Environments { get; init; } = [];
    public List<FieldDescriptor> Fields { get; init; } = [];
    public List<CapabilityDescriptor> Capabilities { get; init; } = [];
    public List<NetworkDescriptor> Networks { get; init; } = [];
}

internal sealed class DraftState
{
    public required string Revision { get; set; }
    public Dictionary<string, object?> Changes { get; } = new(StringComparer.Ordinal);
    public bool HasChanges => Changes.Count > 0;
}

internal sealed record FieldChange(string Path, string Before, string After);

internal sealed record ValidationResult(string Toml, List<FieldChange> Changes, string? Revision);

internal sealed class ManagerJob
{
    private const int MaxOutputChars = 2 * 1024 * 1024;
    private readonly StringBuilder buffer = new();

    public required string Key { get; init; }
    public required string EnvironmentName { get; init; }
    public required string Title { get; init; }
    public bool IsQuiet { get; init; }
    public bool IsCreateTask { get; init; }
    public bool IsComplete { get; set; }
    public int ExitCode { get; set; }
    public DateTimeOffset StartedAt { get; } = DateTimeOffset.Now;

    public string Output
    {
        get { lock (buffer) return buffer.ToString(); }
    }

    public void AppendLine(string line)
    {
        lock (buffer)
        {
            buffer.AppendLine(line);
            if (buffer.Length > MaxOutputChars)
                buffer.Remove(0, buffer.Length - MaxOutputChars);
        }
    }
}

internal static class ManagerModelHelpers
{
    public static string BootHelp(string distro) => S.T(distro switch
    {
        "debian" => "Selecting systemd installs missing systemd and D-Bus packages over the network.",
        "alpine" => "Alpine uses shell. Choose Debian for systemd.",
        _ => "Custom images must already include systemd and D-Bus for systemd boot.",
    });

    private static readonly Dictionary<string, (string TitleKey, string SectionKey, string Kind, string[] Options, string HelpKey)> KnownFields =
        new(StringComparer.Ordinal)
        {
            ["resources.cpus"] = ("CPU cores", "Compute", "resource", [], "all, or a positive core count"),
            ["resources.memory"] = ("Memory", "Compute", "resource", [], "auto shares host memory; a size is a demand-backed limit"),
            ["resources.memory_limit"] = ("Optional hard limit", "Compute", "resource", [], "Leave empty for no additional limit"),
            ["boot.mode"] = ("Boot mode", "Startup and sessions", "choice", ["shell", "systemd"], "Startup mode"),
            ["session.user"] = ("Login user", "Startup and sessions", "text", [], "Account name in /etc/passwd (default root); determines default shell and home directory"),
            ["session.cwd"] = ("Working directory", "Startup and sessions", "text", [], "Leave empty to use the login user's home directory"),
            ["display.windows"] = ("Application windows", "Native components", "bool", [], "Open native windows only when a guest application needs them"),
            ["components.vulkan"] = ("Vulkan GPU", "Native components", "switch", ["auto", "true", "false"], "Native GPU graphics and compute; guest loaders are separate"),
            ["components.audio"] = ("Audio output", "Native components", "bool", [], "Play ALSA audio through the default Windows output"),
            ["components.audio_input"] = ("Microphone", "Native components", "bool", [], "Allow this environment to capture the default Windows microphone"),
            ["components.vaapi"] = ("Video acceleration", "Native components", "switch", ["auto", "true", "false"], "VA-API hardware video decoding through Direct3D 11"),
            ["network.mode"] = ("Network mode", "Network connection", "choice", ["host", "bridge", "none"], "Host uses Windows networking; bridge joins a Trames network; none disables networking"),
            ["interop.ports.enabled"] = ("Request port publication", "Network connection", "bool", [], "Host listening also needs an independent ports grant"),
            ["network.bridge"] = ("Trames network", "Network connection", "network", [], "Required only in bridge mode"),
        };

    private static readonly (string Key, string TitleKey, string HelpKey, string Device)[] DefaultInteropCapabilities =
    [
        ("clipboard", "Clipboard", "Exchange text with Windows", "clipboard"),
        ("files", "Shared file control", "Only access authorized shared directories", "file-transfer"),
        ("mounts", "Dynamic mounts", "Only mount authorized share aliases", "mount-control"),
        ("ports", "Port management", "Manage publication for this environment", "port-forward"),
        ("host_ui", "Host UI actions", "Open the Trames interface from the guest", "host-control"),
        ("host_cli", "Trames CLI", "Read-only settings and this environment's lifecycle", "host-control"),
        ("host_exec", "Run Windows commands", "Execute commands as your Windows user", "host-exec"),
    ];

    public static IReadOnlyList<CapabilityDescriptor> FallbackCapabilities() =>
        DefaultInteropCapabilities
            .Select(c => new CapabilityDescriptor(c.Key, c.TitleKey, c.HelpKey, c.Device))
            .ToArray();

    public static FieldDescriptor EnrichField(JsonElement element, bool hasNetworks)
    {
        var path = element.GetProperty("path").GetString() ?? "";
        var rawTitle = element.TryGetProperty("title", out var t) ? t.GetString() ?? path : path;
        var rawSection = element.TryGetProperty("section", out var s) ? s.GetString() : null;
        var rawKind = element.TryGetProperty("kind", out var k) ? k.GetString() ?? "text" : "text";
        var rawHelp = element.TryGetProperty("help", out var h) ? h.GetString() : null;
        var rawOptions = new List<string>();
        if (element.TryGetProperty("options", out var opts) && opts.ValueKind == JsonValueKind.Array)
        {
            foreach (var item in opts.EnumerateArray())
                if (item.GetString() is { } str) rawOptions.Add(str);
        }

        if (KnownFields.TryGetValue(path, out var meta))
        {
            var options = rawOptions.Count > 0
                ? rawOptions
                : (path == "network.mode" && hasNetworks ? new List<string> { "host", "bridge", "none" } : meta.Options.ToList());
            return new FieldDescriptor(
                path,
                meta.TitleKey,
                string.IsNullOrWhiteSpace(rawSection) ? meta.SectionKey : rawSection!,
                meta.Kind,
                options,
                string.IsNullOrWhiteSpace(rawHelp) ? meta.HelpKey : rawHelp!);
        }

        return new FieldDescriptor(
            path,
            rawTitle,
            string.IsNullOrWhiteSpace(rawSection) ? "General" : rawSection!,
            rawKind,
            rawOptions,
            rawHelp ?? "");
    }

    public static JsonNode? GetConfigNode(JsonObject? root, string path)
    {
        JsonNode? current = root;
        foreach (var part in path.Split('.'))
        {
            if (current is JsonObject obj && obj.TryGetPropertyValue(part, out var next))
                current = next;
            else
                return null;
        }
        return current;
    }

    public static object? UnwrapNode(JsonNode? node)
    {
        if (node is null) return null;
        if (node is JsonValue val)
        {
            if (val.TryGetValue<bool>(out var b)) return b;
            if (val.TryGetValue<long>(out var l)) return l;
            if (val.TryGetValue<double>(out var d)) return d;
            if (val.TryGetValue<string>(out var s)) return s;
        }
        return node.ToJsonString();
    }

    public static string FormatValue(object? value) =>
        value switch
        {
            null => "",
            bool b => b ? "true" : "false",
            string s => s,
            JsonNode n => n is JsonValue ? FormatValue(UnwrapNode(n)) : n.ToJsonString(),
            _ => value.ToString() ?? "",
        };

    public static string FormatDisplayValue(string path, object? value)
    {
        var raw = FormatValue(value);
        if (path == "resources.cpus" && (raw == "all" || string.IsNullOrEmpty(raw)))
            return S.T("All cores");
        if (path == "resources.memory" && (raw == "auto" || string.IsNullOrEmpty(raw)))
            return S.T("Automatic (shared with Windows)");
        if (path == "resources.memory_limit" && string.IsNullOrEmpty(raw))
            return S.T("No additional limit");
        if (raw is "true" or "false" or "auto" or "host" or "bridge" or "none" or "shell" or "systemd")
            return S.T(raw);
        return string.IsNullOrEmpty(raw) ? S.T("None") : raw;
    }

    public static string FormatJsonElement(JsonElement el) =>
        el.ValueKind switch
        {
            JsonValueKind.Null or JsonValueKind.Undefined => S.T("None"),
            JsonValueKind.True => "true",
            JsonValueKind.False => "false",
            JsonValueKind.String => el.GetString() ?? "",
            _ => el.GetRawText(),
        };
}
