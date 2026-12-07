// SPDX-License-Identifier: GPL-3.0-or-later
using System.Diagnostics;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.Json.Nodes;

namespace Trames.WinUI;
internal sealed record EnvironmentRow(string Uuid, string Name, string Distribution, string Status, string Path, string? Control, string Revision, JsonObject Config);
internal sealed class BackendClient
{
    private readonly string executable;
    public BackendClient(string[] args)
    {
        var index = Array.IndexOf(args, "--backend");
        executable = index >= 0 && index + 1 < args.Length ? Path.GetFullPath(args[index + 1]) :
            Path.Combine(AppContext.BaseDirectory, "trames.exe");
        if (AppChannel.Read(Path.GetDirectoryName(executable)!) != AppChannel.Name)
            throw new IOException("启动器和后端必须属于同一版本通道。");
    }
    public async Task<string> RunAsync(IReadOnlyList<string> arguments, Action<string>? output = null,
        CancellationToken cancellation = default, string? input = null)
    {
        var start = new ProcessStartInfo(executable)
        {
            UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardOutput = true, RedirectStandardError = true, RedirectStandardInput = input is not null,
            StandardInputEncoding = input is null ? null : new System.Text.UTF8Encoding(false),
        };
        foreach (var argument in arguments) start.ArgumentList.Add(argument);
        using var process = new Process { StartInfo = start };
        if (!process.Start()) throw new IOException("无法启动 Trames 后端。");
        using var registration = cancellation.Register(() =>
        {
            try { if (!process.HasExited) process.Kill(entireProcessTree: true); }
            catch (InvalidOperationException) { }
        });
        var errors = process.StandardError.ReadToEndAsync(cancellation);
        if (input is not null) { await process.StandardInput.WriteAsync(input); process.StandardInput.Close(); }
        var result = new System.Text.StringBuilder();
        while (await process.StandardOutput.ReadLineAsync(cancellation) is { } line)
        {
            result.AppendLine(line); output?.Invoke(line);
        }
        await process.WaitForExitAsync(cancellation);
        var stderr = await errors;
        if (process.ExitCode != 0) throw new IOException(string.IsNullOrWhiteSpace(stderr) ?
            $"Trames 后端退出，状态 {process.ExitCode}。" : stderr.Trim());
        return result.ToString();
    }
    public async Task<List<EnvironmentRow>> EnvironmentsAsync(CancellationToken cancellation = default)
    {
        using var json = JsonDocument.Parse(await RunAsync(["_manager", "snapshot"], cancellation: cancellation));
        var rows = new List<EnvironmentRow>();
        foreach (var row in json.RootElement.GetProperty("environments").EnumerateArray())
        {
            var config = row.GetProperty("config");
            var identity = config.GetProperty("environment");
            rows.Add(new(identity.GetProperty("uuid").GetString()!, identity.GetProperty("name").GetString()!,
                config.GetProperty("image").GetProperty("distribution").GetString()!,
                row.TryGetProperty("running", out var running) && running.GetBoolean() ? "运行中" : "已停止",
                row.GetProperty("path").GetString()!, row.TryGetProperty("control", out var control) ? control.GetString() : null,
                row.TryGetProperty("revision", out var revision) ? revision.GetString()! : "", JsonNode.Parse(config.GetRawText())!.AsObject()));
        }
        return rows;
    }
}
