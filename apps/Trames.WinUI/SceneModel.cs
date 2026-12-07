// SPDX-License-Identifier: GPL-3.0-or-later
using System.Text.Json.Serialization;
namespace Trames.WinUI;
internal sealed record SceneFile(ulong Handle, ulong Volume, string Id);
internal sealed record ScenePixels(ulong Id, int File, ulong Offset, ulong Length, int Width, int Height, int Stride, bool Alpha);
internal sealed record SceneSurface(ulong Surface, ScenePixels Pixels, int X, int Y, int[] Destination, float[] Source, uint Transform);
internal sealed record SceneFrame(ulong Sequence, ulong Window, ulong Revision, string Title,
    [property: JsonPropertyName("app_id")] string AppId, int Width, int Height, int[] Bounds,
    SceneSurface[] Scene, ScenePixels? Icon, [property: JsonPropertyName("icon_name")] string? IconName, SceneFile[] Files);
