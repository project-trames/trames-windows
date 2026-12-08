// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media.Imaging;
using System.Runtime.InteropServices.WindowsRuntime;
using Windows.Graphics.Imaging;
namespace Trames.WinUI;
internal static class Capture
{
    internal static void Input(FrameworkElement element, ulong window)
    {
        var directory = Environment.GetEnvironmentVariable("TRAMES_GPU_CAPTURE_DIR");
        if (string.IsNullOrWhiteSpace(directory)) return;
        var targets = Microsoft.UI.Xaml.Media.VisualTreeHelper.FindElementsInHostCoordinates(
            new Windows.Foundation.Point(element.ActualWidth / 2, element.ActualHeight / 2), element).ToArray();
        File.WriteAllText(Path.Combine(directory, $"input-{window}.json"), System.Text.Json.JsonSerializer.Serialize(new { width = element.ActualWidth, height = element.ActualHeight, root_hit = targets.Contains(element), targets = targets.Select(t => t.GetType().Name).ToArray() }));
    }
    private static async Task PixelsAsync(string directory, string name, byte[] pixels, int width, int height)
    {
        Directory.CreateDirectory(directory);
        var temporary = Path.Combine(directory, ".capture-" + Guid.NewGuid().ToString("N") + ".png");
        try
        {
            // This is an unpackaged desktop app. Use the same native filesystem
            // access as the CLI and metadata writer; StorageFile.MoveAsync can
            // reject a same-folder replacement in the capture directory.
            using (var file = new FileStream(temporary, FileMode.CreateNew, FileAccess.ReadWrite, FileShare.Read))
            using (var stream = file.AsRandomAccessStream())
            {
                var encoder = await BitmapEncoder.CreateAsync(BitmapEncoder.PngEncoderId, stream);
                encoder.SetPixelData(BitmapPixelFormat.Bgra8, BitmapAlphaMode.Premultiplied, (uint)width, (uint)height, 96, 96, pixels);
                await encoder.FlushAsync();
            }
            File.Move(temporary, Path.Combine(directory, name + ".png"), overwrite: true);
        }
        finally { File.Delete(temporary); }
    }

    internal static async Task FrameAsync(byte[] pixels, int width, int height, string name, object metadata)
    {
        var directory = Environment.GetEnvironmentVariable("TRAMES_CAPTURE_DIR");
        if (string.IsNullOrWhiteSpace(directory)) return;
        await PixelsAsync(directory, "composed-" + name, pixels, width, height);
        var temp = Path.Combine(directory, ".metadata-" + Guid.NewGuid().ToString("N"));
        File.WriteAllText(temp, System.Text.Json.JsonSerializer.Serialize(metadata));
        File.Move(temp, Path.Combine(directory, name + ".json"), overwrite: true);
    }
    internal static async Task SaveAsync(FrameworkElement element, string name)
    {
        var directory = Environment.GetEnvironmentVariable("TRAMES_CAPTURE_DIR");
        if (string.IsNullOrWhiteSpace(directory) || element.ActualWidth <= 0 || element.ActualHeight <= 0) return;
        try
        {
            var image = new RenderTargetBitmap(); await image.RenderAsync(element);
            var pixels = (await image.GetPixelsAsync()).ToArray();
            if (image.PixelWidth == 0 || image.PixelHeight == 0) return;
            await PixelsAsync(directory, name, pixels, image.PixelWidth, image.PixelHeight);
        }
        catch (Exception error) { TramesApplication.Log(error); }
    }
}
