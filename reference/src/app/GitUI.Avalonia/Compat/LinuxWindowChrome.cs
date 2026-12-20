using Avalonia;
using Avalonia.Markup.Xaml.Styling;
using Avalonia.Threading;
using Tmds.DBus.Protocol;

namespace GitUI.Compat;

/// <summary>
///  Installs the desktop appearance for Linux windows with framework-drawn decorations.
/// </summary>
public static class LinuxWindowChrome
{
    private const string FreedesktopAppearance = "org.freedesktop.appearance";
    private const string GnomeAppearance = "org.gnome.desktop.wm.preferences";
    internal const string CaptionThemeVariantKey = "LinuxCaptionThemeVariant";

    public static void Install(Application application)
    {
        if (!OperatingSystem.IsLinux())
        {
            return;
        }

        application.Styles.Add(new StyleInclude(baseUri: null)
        {
            Source = new Uri("avares://GitUI.Avalonia/Styles/LinuxWindowChrome.axaml"),
        });
        PinCaptionToAppTheme(application);
        _ = ApplyDesktopSettingsAsync(application);
    }

    /// <summary>
    ///  Keeps the client-drawn caption in the application's own theme variant. The desktop's dark
    ///  preference (portal <c>color-scheme</c>) must not recolour the caption of a light application
    ///  (and the reverse): the caption belongs to the window, so it follows what the window shows.
    /// </summary>
    internal static void PinCaptionToAppTheme(Application application)
    {
        application.Resources[CaptionThemeVariantKey] = application.ActualThemeVariant;
        application.ActualThemeVariantChanged += (_, _) => application.Resources[CaptionThemeVariantKey] = application.ActualThemeVariant;
    }

    private static async Task ApplyDesktopSettingsAsync(Application application)
    {
        try
        {
            Dictionary<string, Dictionary<string, VariantValue>> settings = await XdgDesktopPortal.ReadSettingsAsync(
                [FreedesktopAppearance, GnomeAppearance]);
            await Dispatcher.UIThread.InvokeAsync(() => ApplyDesktopSettings(application, settings));
        }
        catch (Exception error) when (error is DBusExceptionBase or TimeoutException or IOException or InvalidOperationException)
        {
            // A compositor can supply client decorations even when no settings portal is installed.
        }
    }

    /// <summary>Applies what the desktop says about the caption; only the button layout, never the colours.</summary>
    internal static void ApplyDesktopSettings(Application application, Dictionary<string, Dictionary<string, VariantValue>> settings)
        => application.Resources["LinuxCaptionButtonLayout"] = GetButtonLayout(settings);

    internal static string GetButtonLayout(Dictionary<string, Dictionary<string, VariantValue>> settings)
    {
        if (settings.TryGetValue(FreedesktopAppearance, out Dictionary<string, VariantValue>? appearance)
            && appearance.TryGetValue("button-placement", out VariantValue placement)
            && placement.Type == VariantValueType.Struct
            && placement.Count == 2
            && placement.GetItem(0).Type == VariantValueType.Array
            && placement.GetItem(1).Type == VariantValueType.Array)
        {
            return string.Join(',', placement.GetItem(0).GetArray<string>()) + ":" + string.Join(',', placement.GetItem(1).GetArray<string>());
        }

        return settings.TryGetValue(GnomeAppearance, out Dictionary<string, VariantValue>? gnome)
               && gnome.TryGetValue("button-layout", out VariantValue layout)
               && layout.Type == VariantValueType.String
            ? layout.GetString()
            : LinuxCaptionPanel.DefaultButtonLayout;
    }
}
