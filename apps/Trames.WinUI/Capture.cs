// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media.Imaging;
using System.Runtime.InteropServices.WindowsRuntime;
using Windows.Graphics.Imaging;
using Windows.Storage;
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
        var folder = await StorageFolder.GetFolderFromPathAsync(directory);
        var file = await folder.CreateFileAsync(".capture-" + Guid.NewGuid().ToString("N") + ".png", CreationCollisionOption.FailIfExists);
        try
        {
            using (var stream = await file.OpenAsync(FileAccessMode.ReadWrite))
            {
                var encoder = await BitmapEncoder.CreateAsync(BitmapEncoder.PngEncoderId, stream);
                encoder.SetPixelData(BitmapPixelFormat.Bgra8, BitmapAlphaMode.Premultiplied, (uint)width, (uint)height, 96, 96, pixels);
                await encoder.FlushAsync();
            }
            await file.MoveAsync(folder, name + ".png", NameCollisionOption.ReplaceExisting);
        }
        finally { var temporary = Path.Combine(directory, file.Name); if (file.Name.StartsWith(".capture-")) File.Delete(temporary); }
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
