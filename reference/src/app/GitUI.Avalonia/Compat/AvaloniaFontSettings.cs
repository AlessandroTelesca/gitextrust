using Avalonia;
using Avalonia.Media;
using GitCommands;
using WinFormsShims = GitExtensions.Shims.WinForms;

namespace GitUI.Compat;

/// <summary>
///  Bridges the point-based Git Extensions font settings to Avalonia typography resources.
/// </summary>
public static class AvaloniaFontSettings
{
    private const double DeviceIndependentPixelsPerPoint = 96d / 72d;
    private const float DefaultUiFontSizeInPoints = 9F;
    private const string WinFormsDefaultMonospaceFontName = "Consolas";
    private const string WinFormsDefaultUiFontName = "Segoe UI";

    /// <summary>Family name of the bundled default UI font (Selawik, metric-compatible with Segoe UI).</summary>
    public const string BundledUiFontName = "Selawik";

    /// <summary>Family name of the bundled default fixed-width font (Cascadia Mono, in place of Consolas).</summary>
    public const string BundledMonospaceFontName = "Cascadia Mono";

    private static readonly Uri BundledFontsSource = new("avares://GitUI.Avalonia/Resources/Fonts");

    /// <summary>
    ///  Font manager options that make the bundled Selawik and Cascadia Mono resolvable by their plain
    ///  family names, like installed fonts, so every <c>new FontFamily(name)</c> and every XAML font name
    ///  picks them up. Avalonia resolves bundled fonts only through a keyed family
    ///  (<c>avares://...#Family</c>), so the plain names, and the Windows design defaults "Segoe UI" and
    ///  "Consolas", are mapped to the keyed families. Pass the result to <c>AppBuilder.With</c>. Away from
    ///  Windows only; Windows has Segoe UI and Consolas itself.
    /// </summary>
    public static FontManagerOptions CreateFontManagerOptions()
    {
        FontManagerOptions options = new();
        if (OperatingSystem.IsWindows())
        {
            return options;
        }

        FontFamily ui = GetBundledFontFamily(BundledUiFontName);
        FontFamily monospace = GetBundledFontFamily(BundledMonospaceFontName);
        options.FontFamilyMappings = new Dictionary<string, FontFamily>(StringComparer.OrdinalIgnoreCase)
        {
            [BundledUiFontName] = ui,
            [WinFormsDefaultUiFontName] = ui,
            [BundledMonospaceFontName] = monospace,
            [WinFormsDefaultMonospaceFontName] = monospace,
        };
        return options;
    }

    private static FontFamily GetBundledFontFamily(string familyName)
        => new($"{BundledFontsSource.AbsoluteUri}#{familyName}");

    /// <summary>Replaces the Windows design-time font defaults before any view is created.</summary>
    public static void InstallPlatformDefaults(Application application)
    {
        if (OperatingSystem.IsWindows())
        {
            return;
        }

        FontFamily ui = GetBundledFontFamily(BundledUiFontName);
        FontFamily monospace = GetBundledFontFamily(BundledMonospaceFontName);
        application.Resources["GitExtensionsUiFontFamily"] = ui;
        application.Resources["ContentControlThemeFontFamily"] = ui;
        application.Resources["GitExtensionsCommitFontFamily"] = ui;
        application.Resources["GitExtensionsFixedWidthFontFamily"] = monospace;
        application.Resources["GitExtensionsMonospaceFontFamily"] = monospace;
        application.Resources["GitExtensionsGenericMonospaceFontFamily"] = monospace;
    }

    /// <summary>
    ///  Makes the platform's Avalonia font family the non-Windows equivalent of
    ///  <c>SystemFonts.MessageBoxFont</c> before <see cref="AppSettings"/> reads its defaults.
    /// </summary>
    public static void InstallSystemDefaults()
    {
        // Without a configured font the UI uses the bundled Selawik, the stand-in for Windows' Segoe UI.
        string defaultFontName = OperatingSystem.IsWindows() ? FontManager.Current.DefaultFontFamily.Name : BundledUiFontName;
        WinFormsShims.Font defaultFont = new(defaultFontName, DefaultUiFontSizeInPoints);
        WinFormsShims.SystemFonts.DefaultFont = defaultFont;
        WinFormsShims.SystemFonts.MessageBoxFont = defaultFont;
    }

    /// <summary>Publishes the loaded application fonts to the shared Avalonia styles.</summary>
    public static void ApplyAppSettings()
    {
        Application application = Application.Current
            ?? throw new InvalidOperationException("The Avalonia application was not created.");

        WinFormsGraphicsTextMeasurer.ClearCache();
        ApplyFont(application, "GitExtensionsUi", AppSettings.Font);
        ApplyFont(application, "GitExtensionsCommit", AppSettings.CommitFont);
        ApplyFont(application, "GitExtensionsFixedWidth", AppSettings.FixedWidthFont);
        ApplyFont(application, "GitExtensionsMonospace", AppSettings.MonospaceFont);
    }

    private static void ApplyFont(Application application, string resourcePrefix, WinFormsShims.Font font)
    {
        application.Resources[$"{resourcePrefix}FontFamily"] = IsMonospaceResource(resourcePrefix)
            ? GetMonospaceFontFamily(font.Name)
            : new FontFamily(font.Name);
        application.Resources[$"{resourcePrefix}FontSize"] = font.Size * DeviceIndependentPixelsPerPoint;
        application.Resources[$"{resourcePrefix}FontStyle"] = font.Italic ? FontStyle.Italic : FontStyle.Normal;
        application.Resources[$"{resourcePrefix}FontWeight"] = font.Bold ? FontWeight.Bold : FontWeight.Normal;
    }

    private static bool IsMonospaceResource(string resourcePrefix)
        => resourcePrefix is "GitExtensionsFixedWidth" or "GitExtensionsMonospace";

    internal static FontFamily GetMonospaceFontFamily(string fontName)
        => new(fontName);

    internal static double ToDeviceIndependentPixels(float points)
        => points * DeviceIndependentPixelsPerPoint;

    internal static float ToPoints(double deviceIndependentPixels)
        => (float)(deviceIndependentPixels / DeviceIndependentPixelsPerPoint);
}
