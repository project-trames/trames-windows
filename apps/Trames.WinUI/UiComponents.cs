// SPDX-License-Identifier: GPL-3.0-or-later
using Microsoft.UI;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Windows.UI;

namespace Trames.WinUI;

internal static class Ui
{
    public static readonly Color RunningGreen = Color.FromArgb(255, 16, 185, 129);
    public static readonly Color RunningGreenBgLight = Color.FromArgb(255, 230, 247, 240);
    public static readonly Color RunningGreenBgDark = Color.FromArgb(255, 24, 54, 43);
    public static readonly Color WarningAmber = Color.FromArgb(255, 245, 158, 11);
    public static readonly Color WarningAmberBgLight = Color.FromArgb(255, 254, 243, 220);
    public static readonly Color WarningAmberBgDark = Color.FromArgb(255, 59, 46, 23);
    public static readonly Color DevOrange = Color.FromArgb(255, 217, 78, 16);
    public static readonly Color DevOrangeBgLight = Color.FromArgb(255, 252, 235, 225);
    public static readonly Color DevOrangeBgDark = Color.FromArgb(255, 61, 38, 25);
    public static readonly Color DevOrangeTextDark = Color.FromArgb(255, 253, 186, 116);
    public static readonly Color ErrorRed = Color.FromArgb(255, 220, 38, 38);

    public static bool IsDark(FrameworkElement? scope) =>
        scope?.ActualTheme == ElementTheme.Dark;

    public static Brush ThemeBrush(string key, FrameworkElement? scope = null)
    {
        var dark = IsDark(scope);
        // Opaque semantic Fluent colors preserve razor-sharp ClearType rendering
        // across cards, text, and RenderTargetBitmap captures in both Light and Dark themes.
        return key switch
        {
            "SidebarFallback" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 25, 25, 27)
                : Color.FromArgb(255, 241, 243, 246)),
            "CardBackground" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 42, 42, 46)
                : Color.FromArgb(255, 255, 255, 255)),
            "CardBorder" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 58, 58, 63)
                : Color.FromArgb(255, 228, 231, 236)),
            "Divider" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 52, 52, 57)
                : Color.FromArgb(255, 236, 239, 243)),
            "ContentSurface" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 32, 32, 35)
                : Color.FromArgb(255, 247, 248, 250)),
            "FooterSurface" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 38, 38, 42)
                : Color.FromArgb(255, 242, 244, 247)),
            "IconWell" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 52, 52, 58)
                : Color.FromArgb(255, 242, 244, 247)),
            "NavActive" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 50, 50, 55)
                : Color.FromArgb(255, 232, 235, 239)),
            "TextPrimary" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 245, 245, 247)
                : Color.FromArgb(255, 24, 25, 28)),
            "TextSecondary" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 168, 172, 180)
                : Color.FromArgb(255, 90, 95, 106)),
            "TextTertiary" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 122, 126, 135)
                : Color.FromArgb(255, 132, 138, 150)),
            "LogBackground" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 24, 25, 28)
                : Color.FromArgb(255, 255, 255, 255)),
            "NeutralPillBg" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 53, 53, 58)
                : Color.FromArgb(255, 236, 239, 243)),
            "StoppedDot" => new SolidColorBrush(dark
                ? Color.FromArgb(255, 107, 114, 128)
                : Color.FromArgb(255, 156, 163, 175)),
            _ => Application.Current.Resources.TryGetValue(key, out var found) && found is Brush b
                ? b
                : new SolidColorBrush(Colors.Transparent),
        };
    }

    public static FontIcon Glyph(string glyph, double size = 15, Brush? foreground = null)
    {
        var icon = new FontIcon
        {
            Glyph = glyph,
            FontFamily = new FontFamily("Segoe Fluent Icons, Segoe MDL2 Assets"),
            FontSize = size,
            VerticalAlignment = VerticalAlignment.Center,
        };
        if (foreground is not null) icon.Foreground = foreground;
        return icon;
    }

    public static TextBlock Label(
        string text,
        double size = 13.5,
        bool secondary = false,
        bool semiBold = false,
        FrameworkElement? scope = null,
        bool selectable = false,
        bool wrap = true)
    {
        return new TextBlock
        {
            Text = text,
            FontSize = size,
            FontWeight = semiBold ? FontWeights.SemiBold : FontWeights.Normal,
            Foreground = ThemeBrush(secondary ? "TextSecondary" : "TextPrimary", scope),
            TextWrapping = wrap ? TextWrapping.Wrap : TextWrapping.NoWrap,
            TextTrimming = wrap ? TextTrimming.None : TextTrimming.CharacterEllipsis,
            IsTextSelectionEnabled = selectable,
            VerticalAlignment = VerticalAlignment.Center,
        };
    }

    public static Button IconTextButton(
        string glyph,
        string text,
        bool accent = false,
        string? automationId = null)
    {
        var content = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 7,
            VerticalAlignment = VerticalAlignment.Center,
        };
        content.Children.Add(Glyph(glyph, 13.5));
        content.Children.Add(new TextBlock
        {
            Text = text,
            VerticalAlignment = VerticalAlignment.Center,
        });
        var button = new Button
        {
            Content = content,
            Padding = new Thickness(13, 6, 14, 7),
            CornerRadius = new CornerRadius(6),
        };
        if (accent && Application.Current.Resources.TryGetValue("AccentButtonStyle", out var style) && style is Style s)
            button.Style = s;
        AutomationProperties.SetName(button, text);
        if (!string.IsNullOrEmpty(automationId))
            AutomationProperties.SetAutomationId(button, automationId);
        return button;
    }

    public static Border StatusPill(bool running, bool warning, string text, FrameworkElement? scope)
    {
        var dark = IsDark(scope);
        Color dotColor;
        Color bgColor;
        Brush fgBrush;

        if (running)
        {
            dotColor = RunningGreen;
            bgColor = dark ? RunningGreenBgDark : RunningGreenBgLight;
            fgBrush = new SolidColorBrush(dark ? Color.FromArgb(255, 110, 231, 183) : Color.FromArgb(255, 5, 122, 85));
        }
        else if (warning)
        {
            dotColor = WarningAmber;
            bgColor = dark ? WarningAmberBgDark : WarningAmberBgLight;
            fgBrush = new SolidColorBrush(dark ? Color.FromArgb(255, 252, 211, 77) : Color.FromArgb(255, 180, 83, 9));
        }
        else
        {
            dotColor = dark ? Color.FromArgb(255, 134, 140, 152) : Color.FromArgb(255, 132, 138, 150);
            bgColor = dark ? Color.FromArgb(255, 53, 53, 58) : Color.FromArgb(255, 234, 237, 242);
            fgBrush = ThemeBrush("TextSecondary", scope);
        }

        var row = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 6,
            VerticalAlignment = VerticalAlignment.Center,
        };
        row.Children.Add(new Ellipse
        {
            Width = 7,
            Height = 7,
            Fill = new SolidColorBrush(dotColor),
            VerticalAlignment = VerticalAlignment.Center,
        });
        row.Children.Add(new TextBlock
        {
            Text = text,
            FontSize = 12,
            FontWeight = FontWeights.Medium,
            Foreground = fgBrush,
            VerticalAlignment = VerticalAlignment.Center,
        });

        return new Border
        {
            Background = new SolidColorBrush(bgColor),
            CornerRadius = new CornerRadius(11),
            Padding = new Thickness(9, 3, 10, 4),
            VerticalAlignment = VerticalAlignment.Center,
            Child = row,
        };
    }

    public static Border Badge(string text, bool highlight, FrameworkElement? scope)
    {
        var dark = IsDark(scope);
        var bg = highlight
            ? new SolidColorBrush(dark ? DevOrangeBgDark : DevOrangeBgLight)
            : ThemeBrush("NeutralPillBg", scope);
        var fg = highlight
            ? new SolidColorBrush(dark ? DevOrangeTextDark : DevOrange)
            : ThemeBrush("TextSecondary", scope);

        return new Border
        {
            Background = bg,
            CornerRadius = new CornerRadius(5),
            Padding = new Thickness(7, 2, 7, 3),
            VerticalAlignment = VerticalAlignment.Center,
            Child = new TextBlock
            {
                Text = text,
                FontSize = 11,
                FontWeight = FontWeights.SemiBold,
                Foreground = fg,
            },
        };
    }

    public static Border CardGroup(IEnumerable<UIElement> rows, FrameworkElement? scope)
    {
        var stack = new StackPanel { Spacing = 0 };
        var index = 0;
        foreach (var row in rows)
        {
            if (index++ > 0)
            {
                stack.Children.Add(new Border
                {
                    Height = 1,
                    Background = ThemeBrush("Divider", scope),
                    Margin = new Thickness(16, 0, 16, 0),
                });
            }
            stack.Children.Add(row);
        }

        return new Border
        {
            Background = ThemeBrush("CardBackground", scope),
            BorderBrush = ThemeBrush("CardBorder", scope),
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8),
            Child = stack,
        };
    }

    public static Grid SettingRow(
        string title,
        string? help,
        FrameworkElement trailing,
        FrameworkElement? scope,
        string? glyph = null,
        bool selectableHelp = false,
        bool compact = false)
    {
        var grid = new Grid
        {
            Padding = compact ? new Thickness(16, 10, 16, 10) : new Thickness(16, 13, 16, 13),
            ColumnSpacing = 14,
            MinHeight = compact ? 44 : 52,
        };
        if (!string.IsNullOrEmpty(glyph))
        {
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            var iconBox = new Border
            {
                Width = 32,
                Height = 32,
                CornerRadius = new CornerRadius(6),
                Background = ThemeBrush("IconWell", scope),
                VerticalAlignment = VerticalAlignment.Center,
                Child = Glyph(glyph, 15, ThemeBrush("TextSecondary", scope)),
            };
            Grid.SetColumn(iconBox, 0);
            grid.Children.Add(iconBox);
        }
        else
        {
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        }

        var textCol = string.IsNullOrEmpty(glyph) ? 0 : 1;
        var trailingCol = string.IsNullOrEmpty(glyph) ? 1 : 2;

        var left = new StackPanel
        {
            Spacing = 2,
            VerticalAlignment = VerticalAlignment.Center,
        };
        left.Children.Add(Label(title, 13.5, secondary: false, semiBold: false, scope: scope));
        if (!string.IsNullOrWhiteSpace(help))
            left.Children.Add(Label(help, 12, secondary: true, semiBold: false, scope: scope, selectable: selectableHelp));

        Grid.SetColumn(left, textCol);
        grid.Children.Add(left);

        trailing.VerticalAlignment = VerticalAlignment.Center;
        Grid.SetColumn(trailing, trailingCol);
        grid.Children.Add(trailing);

        return grid;
    }

    public static StackPanel Section(string title, UIElement content, FrameworkElement? scope, string? footnote = null)
    {
        var section = new StackPanel { Spacing = 8 };
        section.Children.Add(Label(title, 13.5, secondary: false, semiBold: true, scope: scope));
        section.Children.Add(content);
        if (!string.IsNullOrWhiteSpace(footnote))
        {
            var note = Label(footnote, 12, secondary: true, scope: scope);
            note.Margin = new Thickness(2, 2, 0, 0);
            section.Children.Add(note);
        }
        return section;
    }

    public static ComboBox ResourceCombo(string path, object? value, Action<object?> onChanged)
    {
        var combo = new ComboBox
        {
            IsEditable = true,
            Width = 228,
            HorizontalAlignment = HorizontalAlignment.Right,
        };
        AutomationProperties.SetAutomationId(combo, path);

        var options = new List<string>();
        var raw = ManagerModelHelpers.FormatValue(value);
        string display = raw;

        if (path == "resources.cpus")
        {
            options.Add(S.T("All cores"));
            var coreCount = Math.Clamp(Environment.ProcessorCount, 1, 32);
            for (var i = 1; i <= coreCount; i++) options.Add(i.ToString());
            if (raw is "all" or "") display = S.T("All cores");
        }
        else if (path == "resources.memory")
        {
            options.Add(S.T("Automatic (shared with Windows)"));
            options.AddRange(["1GiB", "2GiB", "4GiB", "8GiB", "16GiB", "32GiB", "64GiB"]);
            if (raw is "auto" or "") display = options[0];
        }
        else
        {
            options.Add(S.T("No additional limit"));
            options.AddRange(["1GiB", "2GiB", "4GiB", "8GiB", "16GiB", "32GiB", "64GiB"]);
            if (string.IsNullOrEmpty(raw)) display = options[0];
        }

        foreach (var opt in options) combo.Items.Add(opt);
        combo.Text = display;
        var matchIndex = options.IndexOf(display);
        if (matchIndex >= 0) combo.SelectedIndex = matchIndex;

        object? ParseText(string text)
        {
            var trimmed = text.Trim();
            if (path == "resources.cpus")
            {
                if (string.IsNullOrEmpty(trimmed) || trimmed == S.T("All cores") ||
                    trimmed.Equals("all", StringComparison.OrdinalIgnoreCase))
                    return "all";
                if (int.TryParse(trimmed, out var count)) return count;
                return trimmed;
            }
            if (path == "resources.memory")
            {
                if (string.IsNullOrEmpty(trimmed) || trimmed == S.T("Automatic (shared with Windows)") ||
                    trimmed.Equals("auto", StringComparison.OrdinalIgnoreCase))
                    return "auto";
                return trimmed;
            }
            if (string.IsNullOrEmpty(trimmed) || trimmed == S.T("No additional limit"))
                return null;
            return trimmed;
        }

        var suppressing = false;
        combo.SelectionChanged += (_, _) =>
        {
            if (suppressing) return;
            if (combo.SelectedItem is string selected)
            {
                suppressing = true;
                combo.Text = selected;
                suppressing = false;
                onChanged(ParseText(selected));
            }
        };
        combo.TextSubmitted += (_, e) =>
        {
            onChanged(ParseText(e.Text));
        };
        combo.LostFocus += (_, _) =>
        {
            onChanged(ParseText(combo.Text));
        };

        return combo;
    }

    public static (Border Container, ScrollViewer Scroll, TextBlock Text) MonospaceScrollViewer(
        string text,
        FrameworkElement? scope,
        double height = 380,
        bool wrap = false,
        string? placeholder = null)
    {
        var isEmpty = string.IsNullOrEmpty(text);
        var block = new TextBlock
        {
            Text = isEmpty && !string.IsNullOrEmpty(placeholder) ? placeholder : text,
            Foreground = ThemeBrush(isEmpty && !string.IsNullOrEmpty(placeholder) ? "TextTertiary" : "TextPrimary", scope),
            IsTextSelectionEnabled = true,
            TextWrapping = wrap ? TextWrapping.Wrap : TextWrapping.NoWrap,
            FontFamily = new FontFamily("Cascadia Mono, Consolas, Courier New"),
            FontSize = 12.5,
            LineHeight = 19,
            Padding = new Thickness(14, 12, 14, 12),
        };

        var scroll = new ScrollViewer
        {
            Content = block,
            Height = height,
            VerticalScrollBarVisibility = ScrollBarVisibility.Visible,
            HorizontalScrollBarVisibility = wrap ? ScrollBarVisibility.Disabled : ScrollBarVisibility.Auto,
            VerticalScrollMode = ScrollMode.Enabled,
            HorizontalScrollMode = wrap ? ScrollMode.Disabled : ScrollMode.Auto,
        };

        var border = new Border
        {
            Background = ThemeBrush("LogBackground", scope),
            BorderBrush = ThemeBrush("CardBorder", scope),
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8),
            Child = scroll,
        };

        return (border, scroll, block);
    }

    public static string GlyphForField(string path) =>
        path switch
        {
            "resources.cpus" => "\uE950",         // Processing / CPU
            "resources.memory" => "\uE964",       // RAM / Memory
            "resources.memory_limit" => "\uE9D9", // Gauge / Limit
            "boot.mode" => "\uE7E8",              // Power / Boot
            "session.user" => "\uE77B",           // Contact / User
            "session.cwd" => "\uE8B7",            // Folder
            "display.windows" => "\uE737",        // AllApps / Window
            "components.vulkan" => "\uE7F4",      // TVMonitor / GPU
            "network.mode" => "\uE968",           // Globe / Network
            "network.bridge" => "\uE839",         // Ethernet
            _ => "\uE713",
        };
}
