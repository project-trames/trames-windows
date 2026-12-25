// SPDX-License-Identifier: GPL-3.0-or-later
using System.Text.Json.Serialization;
namespace Trames.WinUI;
internal sealed record SceneFile(ulong Handle, ulong Volume, string Id);
internal sealed record ScenePixels(ulong Id, int File, ulong Offset, ulong Length, int Width, int Height, int Stride, bool Alpha);
internal sealed record SceneSurface(ulong Surface, ScenePixels? Pixels, int X, int Y, int[] Destination, float[] Source, uint Transform, int? Gpu);
internal sealed record SceneFrame(ulong Sequence, ulong Window, ulong Revision, string Title,
    [property: JsonPropertyName("app_id")] string AppId, int Width, int Height, int[] Bounds,
    SceneSurface[] Scene, ScenePixels? Icon, [property: JsonPropertyName("icon_name")] string? IconName, SceneFile[] Files, SceneGpu[] Gpus,
    ulong Request = 0, bool Fullscreen = false, bool Maximized = false, bool Minimized = false, ulong? Output = null);

internal sealed record SceneGpu(ulong Handle, ulong Size,
    [property: JsonPropertyName("memory_type")] uint MemoryType, uint Width, uint Height, uint Format, uint Usage, bool Alpha,
    [property: JsonPropertyName("device_uuid")] int[] DeviceUuid,
    [property: JsonPropertyName("driver_uuid")] int[] DriverUuid, int[] Luid);
