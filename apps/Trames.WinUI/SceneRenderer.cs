// SPDX-License-Identifier: GPL-3.0-or-later
namespace Trames.WinUI;
// Original scene order, viewport crop, all eight wl_output transforms and
// premultiplied alpha. Native SHM is read only; no guest byte crosses JSON.
internal static class SceneRenderer
{
    internal sealed record Rendered(byte[] Pixels, byte[]? Icon);
    internal static unsafe Rendered Compose(SceneFrame frame, int width, int height, double scale, bool icon)
    {
        if (frame.Bounds.Length != 4 || frame.Scene.Length > 2048 || width <= 0 || height <= 0 ||
            !double.IsFinite(scale) || scale <= 0 || scale > 8 || (long)width * height * 4 > 256L * 1024 * 1024)
            throw new InvalidDataException("Invalid native scene dimensions.");
        var output = new byte[checked(width * height * 4)];
        using var sources = new FramePixels(frame);
        fixed (byte* target = output)
        {
            foreach (var surface in frame.Scene)
            {
                if (surface.Destination.Length != 2 || surface.Source.Length != 4 || surface.Destination[0] <= 0 || surface.Destination[1] <= 0 || surface.Transform > 7 || surface.Source.Any(value => !float.IsFinite(value))) throw new InvalidDataException("Invalid Wayland surface transform.");
                var pixels = surface.Pixels ?? throw new InvalidDataException("GPU frame needs native renderer."); var source = (byte*)sources.Get(pixels).Address;
                var x0 = Math.Max(0, (int)Math.Floor((surface.X - (double)frame.Bounds[0]) * scale));
                var y0 = Math.Max(0, (int)Math.Floor((surface.Y - (double)frame.Bounds[1]) * scale));
                var x1 = Math.Min(width, (int)Math.Ceiling((surface.X - (double)frame.Bounds[0] + surface.Destination[0]) * scale));
                var y1 = Math.Min(height, (int)Math.Ceiling((surface.Y - (double)frame.Bounds[1] + surface.Destination[1]) * scale));
                for (var y = y0; y < y1; y++)
                {
                    var v = ((y + 0.5) / scale + frame.Bounds[1] - surface.Y) / surface.Destination[1];
                    if (v < 0 || v >= 1) continue;
                    var destination = (uint*)(target + (long)y * width * 4);
                    for (var x = x0; x < x1; x++)
                    {
                        var u = ((x + 0.5) / scale + frame.Bounds[0] - surface.X) / surface.Destination[0];
                        if (u < 0 || u >= 1) continue;
                        var sx = surface.Source[0] + u * surface.Source[2];
                        var sy = surface.Source[1] + v * surface.Source[3];
                        if ((surface.Transform & 4) != 0) sx = 1 - sx;
                        (sx, sy) = (surface.Transform & 3) switch { 1 => (sy, 1 - sx), 2 => (1 - sx, 1 - sy), 3 => (1 - sy, sx), _ => (sx, sy) };
                        var ix = Math.Clamp((int)Math.Floor(sx * pixels.Width), 0, pixels.Width - 1);
                        var iy = Math.Clamp((int)Math.Floor(sy * pixels.Height), 0, pixels.Height - 1);
                        var value = *(uint*)(source + (long)iy * pixels.Stride + ix * 4);
                        if (!pixels.Alpha) value |= 0xff000000;
                        destination[x] = Over(value, destination[x]);
                    }
                }
            }
        }
        return new(output, icon ? Icon(frame) : null);
    }
    internal static unsafe byte[]? Icon(SceneFrame frame)
    {
        using var sources = new FramePixels(frame);
        byte[]? iconPixels = null;
        if (frame.Icon is { } image)
        {
            if (image.Width != image.Height || image.Width > 4096) throw new InvalidDataException("Invalid Wayland icon size.");
            iconPixels = new byte[checked(image.Width * image.Height * 4)];
            var source = (byte*)sources.Get(image).Address;
            fixed (byte* target = iconPixels)
                for (var y = 0; y < image.Height; y++)
                {
                    Buffer.MemoryCopy(source + (long)y * image.Stride, target + (long)y * image.Width * 4, (long)image.Width * 4, (long)image.Width * 4);
                    if (!image.Alpha) { var row = (uint*)(target + (long)y * image.Width * 4); for (var x = 0; x < image.Width; x++) row[x] |= 0xff000000; }
                }
        }
        return iconPixels;
    }
    private static uint Over(uint source, uint destination)
    {
        var alpha = source >> 24;
        if (alpha == 255) return source;
        if (alpha == 0) return destination;
        var inverse = 255 - alpha;
        uint result = 0;
        for (var shift = 0; shift < 32; shift += 8)
        {
            var value = ((source >> shift) & 255) + ((((destination >> shift) & 255) * inverse + 127) / 255);
            result |= Math.Min(value, 255u) << shift;
        }
        return result;
    }
}
