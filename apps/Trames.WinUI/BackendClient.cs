// SPDX-License-Identifier: GPL-3.0-or-later
using System.Diagnostics;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Trames.WinUI;

internal sealed class BackendClient
{
    private readonly string executable;

    public string ExecutablePath => executable;

    public BackendClient(string[] args)
    {
        var index = Array.IndexOf(args, "--backend");
        executable = index >= 0 && index + 1 < args.Length
            ? Path.GetFullPath(args[index + 1])
            : Path.Combine(AppContext.BaseDirectory, "trames.exe");
        if (AppChannel.Read(Path.GetDirectoryName(executable)!) != AppChannel.Name)
            throw new IOException(S.T("Launcher and backend must belong to the same release channel."));
    }

    public static string StripExtendedPrefix(string? path)
    {
        if (string.IsNullOrEmpty(path)) return "";
        if (path.StartsWith(@"\\?\UNC\", StringComparison.OrdinalIgnoreCase))
            return @"\\" + path[8..];
        if (path.StartsWith(@"\\?\", StringComparison.Ordinal))
            return path[4..];
        return path;
    }

    public async Task<string> RunAsync(
        IReadOnlyList<string> arguments,
        Action<string>? output = null,
        CancellationToken cancellation = default,
        string? input = null,
        bool streamStderr = false)
    {
        var start = new ProcessStartInfo(executable)
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            RedirectStandardInput = input is not null,
            StandardOutputEncoding = new UTF8Encoding(false),
            StandardErrorEncoding = new UTF8Encoding(false),
            StandardInputEncoding = input is null ? null : new UTF8Encoding(false),
        };
        foreach (var argument in arguments) start.ArgumentList.Add(argument);

        using var process = new Process { StartInfo = start };
        if (!process.Start()) throw new IOException(S.T("Unable to start the Trames backend."));

        using var registration = cancellation.Register(() =>
        {
            try { if (!process.HasExited) process.Kill(entireProcessTree: true); }
            catch (InvalidOperationException) { }
        });

        if (input is not null)
        {
            await process.StandardInput.WriteAsync(input);
            process.StandardInput.Close();
        }

        var stdoutBuilder = new StringBuilder();
        var stderrBuilder = new StringBuilder();

        var readStdout = Task.Run(async () =>
        {
            while (await process.StandardOutput.ReadLineAsync(cancellation) is { } line)
            {
                stdoutBuilder.AppendLine(line);
                output?.Invoke(line);
            }
        }, cancellation);

        var readStderr = Task.Run(async () =>
        {
            while (await process.StandardError.ReadLineAsync(cancellation) is { } line)
            {
                stderrBuilder.AppendLine(line);
                if (streamStderr) output?.Invoke(line);
            }
        }, cancellation);

        await Task.WhenAll(readStdout, readStderr);
        await process.WaitForExitAsync(cancellation);

        var stderr = stderrBuilder.ToString().Trim();
        if (process.ExitCode != 0)
        {
            throw new IOException(string.IsNullOrWhiteSpace(stderr)
                ? S.BackendExited(process.ExitCode)
                : stderr);
        }

        return stdoutBuilder.ToString();
    }

    public async Task<ManagerSnapshot> SnapshotAsync(CancellationToken cancellation = default)
    {
        var raw = await RunAsync(["_manager", "snapshot"], cancellation: cancellation);
        using var doc = JsonDocument.Parse(raw);
        var root = doc.RootElement;

        var registry = root.TryGetProperty("registry", out var reg) ? reg.GetString() ?? AppChannel.DataRoot : AppChannel.DataRoot;
        var channel = root.TryGetProperty("channel", out var ch) ? ch.GetString() ?? AppChannel.Name : AppChannel.Name;
        var product = root.TryGetProperty("product", out var prod) ? prod.GetString() ?? AppChannel.Title : AppChannel.Title;
        var globalPath = root.TryGetProperty("global_path", out var gp) && gp.ValueKind == JsonValueKind.String
            ? gp.GetString()!
            : Path.Combine(StripExtendedPrefix(registry), "config.toml");

        string? defaultEnv = null;
        if (root.TryGetProperty("global", out var global) && global.ValueKind == JsonValueKind.Object &&
            global.TryGetProperty("default_environment", out var de) && de.ValueKind == JsonValueKind.String)
        {
            defaultEnv = de.GetString();
        }

        var networks = new List<NetworkDescriptor>();
        if (root.TryGetProperty("networks", out var netArr) && netArr.ValueKind == JsonValueKind.Array)
        {
            foreach (var net in netArr.EnumerateArray())
            {
                var name = net.TryGetProperty("name", out var n) ? n.GetString() ?? "" : "";
                var nat = net.TryGetProperty("nat", out var na) && na.ValueKind == JsonValueKind.True;
                var members = new List<string>();
                if (net.TryGetProperty("members", out var m) && m.ValueKind == JsonValueKind.Array)
                    foreach (var item in m.EnumerateArray())
                        if (item.GetString() is { } s) members.Add(s);
                if (net.TryGetProperty("members", out var memberMap) && memberMap.ValueKind == JsonValueKind.Object)
                    foreach (var item in memberMap.EnumerateObject()) members.Add(item.Name);
                networks.Add(new NetworkDescriptor(name, nat, members));
            }
        }

        var fields = new List<FieldDescriptor>();
        if (root.TryGetProperty("fields", out var fArr) && fArr.ValueKind == JsonValueKind.Array)
        {
            foreach (var field in fArr.EnumerateArray())
                fields.Add(ManagerModelHelpers.EnrichField(field, networks.Count > 0));
        }

        var capabilities = new List<CapabilityDescriptor>();
        if (root.TryGetProperty("capabilities", out var cArr) && cArr.ValueKind == JsonValueKind.Array)
        {
            foreach (var cap in cArr.EnumerateArray())
            {
                capabilities.Add(new CapabilityDescriptor(
                    cap.GetProperty("key").GetString() ?? "",
                    cap.GetProperty("title").GetString() ?? "",
                    cap.TryGetProperty("help", out var help) ? help.GetString() ?? "" : "",
                    cap.TryGetProperty("device", out var dev) ? dev.GetString() ?? "" : ""));
            }
        }

        var environments = new List<EnvironmentRow>();
        if (root.TryGetProperty("environments", out var envArr) && envArr.ValueKind == JsonValueKind.Array)
        {
            foreach (var row in envArr.EnumerateArray())
            {
                var rawPath = row.TryGetProperty("path", out var p) ? p.GetString() ?? "" : "";
                var cleanPath = StripExtendedPrefix(rawPath);
                var error = row.TryGetProperty("error", out var err) && err.ValueKind == JsonValueKind.String ? err.GetString() : null;
                var revision = row.TryGetProperty("revision", out var rev) && rev.ValueKind == JsonValueKind.String ? rev.GetString()! : "";
                var control = row.TryGetProperty("control", out var ctrl) && ctrl.ValueKind == JsonValueKind.String ? ctrl.GetString() : null;
                var running = row.TryGetProperty("running", out var run) && run.ValueKind == JsonValueKind.True;
                if (!running && row.TryGetProperty("state", out var st) && st.ValueKind == JsonValueKind.String)
                    running = st.GetString()!.StartsWith("running", StringComparison.OrdinalIgnoreCase);

                JsonObject? configObj = null;
                string uuid = "", name = "", type = "linux", distro = "linux", bootMode = "shell";
                if (row.TryGetProperty("config", out var cfg) && cfg.ValueKind == JsonValueKind.Object)
                {
                    configObj = JsonNode.Parse(cfg.GetRawText()) as JsonObject;
                    if (cfg.TryGetProperty("environment", out var id) && id.ValueKind == JsonValueKind.Object)
                    {
                        uuid = id.TryGetProperty("uuid", out var u) ? u.GetString() ?? "" : "";
                        name = id.TryGetProperty("name", out var n) ? n.GetString() ?? "" : "";
                        if (id.TryGetProperty("type", out var ty) && ty.ValueKind == JsonValueKind.String)
                            type = ty.GetString()!;
                    }
                    if (cfg.TryGetProperty("image", out var img) && img.ValueKind == JsonValueKind.Object &&
                        img.TryGetProperty("distribution", out var d) && d.ValueKind == JsonValueKind.String)
                    {
                        distro = d.GetString()!;
                    }
                    if (cfg.TryGetProperty("boot", out var boot) && boot.ValueKind == JsonValueKind.Object &&
                        boot.TryGetProperty("mode", out var bm) && bm.ValueKind == JsonValueKind.String)
                    {
                        bootMode = bm.GetString()!;
                    }
                }
                if (string.IsNullOrEmpty(name) && row.TryGetProperty("name", out var topName) && topName.ValueKind == JsonValueKind.String)
                    name = topName.GetString()!;

                var profilePath = row.TryGetProperty("profile", out var pp) && pp.ValueKind == JsonValueKind.String
                    ? StripExtendedPrefix(pp.GetString()!)
                    : Path.Combine(cleanPath, "env.toml");

                var explicitProfile = File.Exists(profilePath);
                var source = row.TryGetProperty("source", out var src) && src.ValueKind == JsonValueKind.String
                    ? src.GetString()!
                    : (explicitProfile ? "host" : "guest");
                var sourceNote = row.TryGetProperty("source_note", out var sn) && sn.ValueKind == JsonValueKind.String
                    ? sn.GetString()!
                    : (source == "host" ? "Explicit host profile" : "Guest profile, cached at last start; omitted values use defaults");

                JsonObject? grantsObj = null;
                if (row.TryGetProperty("grants", out var gr) && gr.ValueKind == JsonValueKind.Object)
                    grantsObj = JsonNode.Parse(gr.GetRawText()) as JsonObject;

                var grantsError = row.TryGetProperty("grants_error", out var ge) && ge.ValueKind == JsonValueKind.String
                    ? ge.GetString()
                    : null;

                var autostart = row.TryGetProperty("autostart", out var auto) && auto.ValueKind == JsonValueKind.True;

                environments.Add(new EnvironmentRow
                {
                    Uuid = uuid,
                    Name = name,
                    Type = type,
                    Distribution = distro,
                    BootMode = bootMode,
                    Running = running,
                    Deployment = row.TryGetProperty("deployment", out var dep) ? JsonNode.Parse(dep.GetRawText()) as JsonObject : null,
                    DeploymentError = row.TryGetProperty("deployment_error", out var depErr) ? depErr.GetString() : null,
                    ActiveMode = row.TryGetProperty("current_kernel", out var active) ? active.GetString() : null,
                    RawPath = rawPath,
                    ProfilePath = profilePath,
                    Source = source,
                    SourceNote = sourceNote,
                    Control = control,
                    Revision = revision,
                    Error = error,
                    Config = configObj,
                    Grants = grantsObj,
                    GrantsError = grantsError,
                    Autostart = autostart,
                });
            }
        }

        return new ManagerSnapshot
        {
            Version = root.TryGetProperty("version", out var v) && v.TryGetInt32(out var ver) ? ver : 1,
            AppVersion = root.TryGetProperty("app_version", out var av) && av.ValueKind == JsonValueKind.String ? av.GetString() ?? "" : "",
            Channel = channel,
            Product = product,
            RegistryRaw = registry,
            GlobalPath = StripExtendedPrefix(globalPath),
            DefaultEnvironment = defaultEnv,
            DefaultClipboard = global.ValueKind == JsonValueKind.Object &&
                global.TryGetProperty("permission_defaults", out var defaults) &&
                defaults.TryGetProperty("clipboard", out var clipboard) && clipboard.ValueKind == JsonValueKind.True,
            GlobalError = root.TryGetProperty("global_error", out var gErr) && gErr.ValueKind == JsonValueKind.String ? gErr.GetString() : null,
            NetworksError = root.TryGetProperty("networks_error", out var nErr) && nErr.ValueKind == JsonValueKind.String ? nErr.GetString() : null,
            Environments = environments,
            Fields = fields,
            Capabilities = capabilities,
            Networks = networks,
        };
    }

    public async Task<ValidationResult> ValidateOrSaveAsync(
        EnvironmentRow row,
        string revision,
        IReadOnlyDictionary<string, object?> changes,
        bool save,
        CancellationToken cancellation = default)
    {
        var payload = JsonSerializer.Serialize(new
        {
            version = 1,
            revision,
            changes,
        });
        var output = await RunAsync(["_manager", save ? "save" : "validate", row.RawPath], cancellation: cancellation, input: payload);
        using var doc = JsonDocument.Parse(output);
        var root = doc.RootElement;
        var toml = root.TryGetProperty("toml", out var t) ? t.GetString() ?? "" : "";
        var newRev = root.TryGetProperty("revision", out var r) && r.ValueKind == JsonValueKind.String ? r.GetString() : null;
        var list = new List<FieldChange>();
        if (root.TryGetProperty("changes", out var chArr) && chArr.ValueKind == JsonValueKind.Array)
        {
            foreach (var item in chArr.EnumerateArray())
            {
                list.Add(new FieldChange(
                    item.GetProperty("path").GetString() ?? "",
                    ManagerModelHelpers.FormatJsonElement(item.GetProperty("before")),
                    ManagerModelHelpers.FormatJsonElement(item.GetProperty("after"))));
            }
        }
        return new ValidationResult(toml, list, newRev);
    }

    public static string? FindWindowsTerminal()
    {
        var localAppData = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        var storeAlias = Path.Combine(localAppData, "Microsoft", "WindowsApps", "wt.exe");
        if (File.Exists(storeAlias)) return storeAlias;

        var pathEnv = Environment.GetEnvironmentVariable("PATH") ?? "";
        foreach (var dir in pathEnv.Split(';', StringSplitOptions.RemoveEmptyEntries))
        {
            try
            {
                var candidate = Path.Combine(dir.Trim(), "wt.exe");
                if (File.Exists(candidate)) return candidate;
            }
            catch { }
        }
        return null;
    }

    public void OpenConsoleTerminal(EnvironmentRow row, bool preferWindowsTerminal)
    {
        var wt = preferWindowsTerminal ? FindWindowsTerminal() : null;
        var target = !string.IsNullOrEmpty(row.Uuid) ? row.Uuid : row.Name;
        var title = $"{row.Name} — {AppChannel.Title}";

        if (wt is not null)
        {
            var start = new ProcessStartInfo(wt)
            {
                UseShellExecute = false,
                CreateNoWindow = false,
            };
            start.ArgumentList.Add("-w");
            start.ArgumentList.Add("0");
            start.ArgumentList.Add("new-tab");
            start.ArgumentList.Add("--title");
            start.ArgumentList.Add(title);
            start.ArgumentList.Add(executable);
            start.ArgumentList.Add("env");
            start.ArgumentList.Add("shell");
            start.ArgumentList.Add(target);
            start.Environment["TRAMES_HOME"] = AppChannel.DataRoot;
            Process.Start(start);
        }
        else
        {
            var start = new ProcessStartInfo(executable)
            {
                UseShellExecute = false,
                CreateNoWindow = false,
            };
            start.ArgumentList.Add("env");
            start.ArgumentList.Add("shell");
            start.ArgumentList.Add(target);
            start.Environment["TRAMES_HOME"] = AppChannel.DataRoot;
            Process.Start(start);
        }
    }

    public static void RevealInExplorer(string path, bool selectTarget)
    {
        var clean = StripExtendedPrefix(path);
        if (string.IsNullOrWhiteSpace(clean)) return;

        if (selectTarget && (File.Exists(clean) || Directory.Exists(clean)))
        {
            Process.Start(new ProcessStartInfo("explorer.exe", $"/select,\"{clean}\"") { UseShellExecute = true });
        }
        else
        {
            var dir = Directory.Exists(clean) ? clean : Path.GetDirectoryName(clean);
            if (!string.IsNullOrEmpty(dir) && Directory.Exists(dir))
                Process.Start(new ProcessStartInfo("explorer.exe", $"\"{dir}\"") { UseShellExecute = true });
        }
    }

    public static void OpenInEditor(string filePath)
    {
        var clean = StripExtendedPrefix(filePath);
        if (!File.Exists(clean)) return;
        try
        {
            Process.Start(new ProcessStartInfo(clean) { UseShellExecute = true });
        }
        catch
        {
            Process.Start(new ProcessStartInfo("notepad.exe", $"\"{clean}\"") { UseShellExecute = true });
        }
    }

    public string ResidentLogPath(EnvironmentRow row) =>
        Path.Combine(AppChannel.DataRoot, "logs", $"{row.Uuid}.log");

    public async Task<string> CollectDiagnosticsAsync(CancellationToken cancellation = default)
    {
        var sb = new StringBuilder();
        sb.AppendLine($"Channel: {AppChannel.Name} ({AppChannel.Title})");
        sb.AppendLine($"Data Root: {AppChannel.DataRoot}");
        sb.AppendLine($"Backend: {executable}");
        sb.AppendLine($"Windows Terminal: {FindWindowsTerminal() ?? "not found"}");
        sb.AppendLine();
        try
        {
            sb.AppendLine("=== Version ===");
            sb.AppendLine((await RunAsync(["--version"], cancellation: cancellation)).Trim());
            sb.AppendLine();
        }
        catch (Exception ex) { sb.AppendLine($"Version error: {ex.Message}"); }

        try
        {
            sb.AppendLine("=== WHPX Doctor ===");
            sb.AppendLine((await RunAsync(["doctor"], cancellation: cancellation)).Trim());
        }
        catch (Exception ex) { sb.AppendLine($"Doctor error: {ex.Message}"); }

        return sb.ToString().TrimEnd();
    }
}
