// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI.Dispatching;
using Microsoft.UI.Windowing;
using Microsoft.Win32.SafeHandles;
using System.Buffers.Binary;
using System.ComponentModel;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Threading.Channels;
namespace Trames.WinUI;
internal sealed class SceneClient : IDisposable
{
    private readonly DispatcherQueue dispatcher;
    private readonly CancellationTokenSource lifetime = new();
    private readonly Channel<byte[]> outgoing = Channel.CreateBounded<byte[]>(new BoundedChannelOptions(256) { SingleReader = true, FullMode = BoundedChannelFullMode.Wait });
    private readonly Dictionary<ulong, GuestWindow> windows = [];
    private readonly HashSet<ulong> closing = [];
    private static readonly JsonSerializerOptions json = new() { PropertyNameCaseInsensitive = true };
    private Socket? socket;
    private DisplayAreaWatcher? displayWatcher;
    private bool disposed;
    internal Task Completion { get; }
    internal SceneClient(string path, DispatcherQueue dispatcher)
    { this.dispatcher = dispatcher; Completion = RunAsync(path); }
    internal void Send(object value)
    {
        if (disposed) return;
        var bytes = JsonSerializer.SerializeToUtf8Bytes(value);
        if (bytes.Length > 65532 || !outgoing.Writer.TryWrite(bytes)) Dispose();
    }
    private async Task RunAsync(string path)
    {
        Task? writer = null;
        var queued = new Queue<JsonDocument>();
        try
        {
            socket = new Socket(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified);
            await socket.ConnectAsync(new UnixDomainSocketEndPoint(path), lifetime.Token);
            using var stream = new NetworkStream(socket, ownsSocket: false);
            writer = WriteAsync(stream);
            Send(new { kind = "subscribe", version = 1 });
            var hello = await ReadAsync(stream);
            using var owner = NativePeer.Validate(socket, hello.RootElement);
            var traceFrames = hello.RootElement.TryGetProperty("frame_timing", out var timing) && timing.GetBoolean();
            var probeTitle = traceFrames && hello.RootElement.TryGetProperty("probe_title", out var probe) ? probe.GetString() : null;
            hello.Dispose();
            Send(DisplayOutputs.BuildDesktopOutputsPacket());
            await OnUi(() =>
            {
                try
                {
                    displayWatcher = DisplayArea.CreateWatcher();
                    void OnDisplayChange()
                    {
                        Send(DisplayOutputs.BuildDesktopOutputsPacket());
                        foreach (var w in windows.Values) w.ReportOutputs(force: true);
                    }
                    displayWatcher.Added += (_, _) => OnDisplayChange();
                    displayWatcher.Removed += (_, _) => OnDisplayChange();
                    displayWatcher.Updated += (_, _) => OnDisplayChange();
                    displayWatcher.Start();
                }
                catch (Exception ex) { TramesApplication.Log(ex); }
                return Task.CompletedTask;
            });
            while (true)
            {
                using var packet = queued.Count > 0 ? queued.Dequeue() : await ReadAsync(stream);
                var root = packet.RootElement;
                switch (root.GetProperty("kind").GetString())
                {
                    case "frame": {
                        var frame = root.Deserialize<SceneFrame>(json) ?? throw new InvalidDataException("Empty Wayland frame.");
                        using var gpuHandles = new GpuHandles(frame.Gpus ?? []);
                        if (gpuHandles.Values.Length > 0)
                        {
                            Send(new { kind = "validate_gpu", sequence = frame.Sequence, handles = gpuHandles.Handles });
                            while (true)
                            {
                                var reply = await ReadAsync(stream).WaitAsync(TimeSpan.FromSeconds(15), lifetime.Token);
                                if (reply.RootElement.GetProperty("kind").GetString() == "gpu_validated")
                                { using (reply) if (reply.RootElement.GetProperty("sequence").GetUInt64() != frame.Sequence) throw new InvalidDataException("Mismatched GPU capability validation."); break; }
                                if (queued.Count >= 256) { reply.Dispose(); throw new InvalidDataException("Too many queued GPU frames."); }
                                queued.Enqueue(reply);
                            }
                        }
                        await OnUi(async () =>
                        {
                            if (closing.Contains(frame.Window)) { Send(new { kind = "ack", sequence = frame.Sequence, presented = false }); return; }
                            if (!windows.TryGetValue(frame.Window, out var window))
                            {
                                window = new GuestWindow(frame.Window, Send, traceFrames, probeTitle);
                                windows.Add(frame.Window, window);
                                window.Closed += (_, _) => { windows.Remove(frame.Window); closing.Add(frame.Window); };
                            }
                            await window.ApplyAsync(frame, gpuHandles);
                        });
                        break;
                    }
                    case "closed":
                        var id = root.GetProperty("window").GetUInt64();
                        await OnUi(() => { if (windows.Remove(id, out var window)) window.CloseFromGuest(); closing.Remove(id); return Task.CompletedTask; });
                        break;
                    default: throw new InvalidDataException("Unknown Wayland message.");
                }
            }
        }
        catch (Exception error) when (error is OperationCanceledException || disposed) { }
        catch (Exception error) { TramesApplication.Log(error); }
        finally
        {
            Dispose();
            foreach (var packet in queued) packet.Dispose();
            if (writer is not null) { try { await writer; } catch (Exception) { } }
            await OnUi(() =>
            {
                try { displayWatcher?.Stop(); } catch { }
                displayWatcher = null;
                foreach (var window in windows.Values.ToArray()) window.CloseFromGuest();
                windows.Clear();
                return Task.CompletedTask;
            });
        }
    }
    private Task OnUi(Func<Task> work)
    {
        var result = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        if (!dispatcher.TryEnqueue(async () => { try { await work(); result.SetResult(); } catch (Exception error) { result.SetException(error); } })) result.SetCanceled();
        return result.Task;
    }
    private async Task WriteAsync(Stream stream)
    {
        await foreach (var bytes in outgoing.Reader.ReadAllAsync(lifetime.Token))
        {
            var header = new byte[4]; BinaryPrimitives.WriteUInt32LittleEndian(header, (uint)bytes.Length);
            await stream.WriteAsync(header, lifetime.Token); await stream.WriteAsync(bytes, lifetime.Token);
        }
    }
    private async Task<JsonDocument> ReadAsync(Stream stream)
    {
        var header = new byte[4]; await stream.ReadExactlyAsync(header, lifetime.Token);
        var size = BinaryPrimitives.ReadUInt32LittleEndian(header);
        if (size == 0 || size > 4 * 1024 * 1024) throw new InvalidDataException("Invalid native scene packet size.");
        var bytes = new byte[size]; await stream.ReadExactlyAsync(bytes, lifetime.Token); return JsonDocument.Parse(bytes);
    }
    public void Dispose()
    {
        if (disposed) return; disposed = true; lifetime.Cancel(); outgoing.Writer.TryComplete(); socket?.Dispose();
    }
}
internal static class NativePeer
{
    internal static SafeProcessHandle Validate(Socket socket, JsonElement hello)
    {
        var pidBytes = new byte[4];
        socket.IOControl((IOControlCode)0x58000100, null, pidBytes);
        var pid = BinaryPrimitives.ReadUInt32LittleEndian(pidBytes);
        if (hello.GetProperty("kind").GetString() != "hello" || hello.GetProperty("version").GetInt32() != 1 ||
            hello.GetProperty("pid").GetUInt32() != pid || hello.GetProperty("receiver").GetUInt32() != (uint)Environment.ProcessId ||
            hello.GetProperty("receiver_created").GetUInt64() != Created(GetCurrentProcess())) throw new InvalidDataException("Native presenter identity differs.");
        var process = OpenProcess(0x1000 | 0x100000, false, pid);
        if (process.IsInvalid) { process.Dispose(); throw new Win32Exception(Marshal.GetLastWin32Error()); }
        try
        { if (Created(process.DangerousGetHandle()) != hello.GetProperty("created").GetUInt64() || WaitForSingleObject(process, 0) != 258) throw new InvalidDataException("Environment process identity changed."); return process; }
        catch { process.Dispose(); throw; }
    }
    private static ulong Created(IntPtr process)
    { if (!GetProcessTimes(process, out var creation, out _, out _, out _)) throw new Win32Exception(Marshal.GetLastWin32Error()); return creation; }
    [DllImport("kernel32.dll")] private static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll", SetLastError = true)] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool GetProcessTimes(IntPtr process, out ulong creation, out ulong exit, out ulong kernel, out ulong user);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern SafeProcessHandle OpenProcess(uint access, [MarshalAs(UnmanagedType.Bool)] bool inherit, uint pid);
    [DllImport("kernel32.dll")] private static extern uint WaitForSingleObject(SafeProcessHandle process, uint timeout);
}
