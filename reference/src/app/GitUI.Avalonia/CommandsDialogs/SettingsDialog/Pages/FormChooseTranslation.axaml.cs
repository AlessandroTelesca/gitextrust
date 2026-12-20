using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using GitCommands;
using GitExtensions.Extensibility.Translations;

namespace GitUI.CommandsDialogs.SettingsDialog.Pages;

public partial class FormChooseTranslation : GitExtensionsForm
{
    // Translation files named by language code carry no readable name of their own.
    private static readonly Dictionary<string, string> _languageNames = new(StringComparer.OrdinalIgnoreCase)
    {
        ["ar"] = "Arabic",
        ["fa"] = "Persian",
        ["fa_IR"] = "Persian (Iran)",
        ["fi"] = "Finnish",
        ["he"] = "Hebrew",
        ["hr"] = "Croatian",
        ["hu"] = "Hungarian",
        ["no"] = "Norwegian",
        ["sr"] = "Serbian",
        ["sv"] = "Swedish",
        ["th"] = "Thai",
        ["th_TH"] = "Thai (Thailand)",
        ["uk"] = "Ukrainian",
        ["ur"] = "Urdu",
        ["vi"] = "Vietnamese",
        ["vi_VN"] = "Vietnamese (Vietnam)",
    };

    private readonly List<Bitmap> _translationImages = [];
    private bool _translationsLoaded;

    public FormChooseTranslation()
    {
        InitializeComponent();
        Text = "Choose language";
        lvTranslations.KeyDown += lvTranslations_KeyDown;
        InitializeComplete();
    }

    protected override void OnLoad(EventArgs e)
    {
        base.OnLoad(e);
        LoadTranslations();
    }

    protected override void OnClosing(WindowClosingEventArgs e)
    {
        FormChooseTranslation_FormClosing(this, e);
        base.OnClosing(e);
    }

    protected override void OnClosed(EventArgs e)
    {
        foreach (Bitmap image in _translationImages)
        {
            image.Dispose();
        }

        base.OnClosed(e);
    }

    /// <summary>Gets the name shown under a translation's flag; the translation itself stays the settings value.</summary>
    internal static string GetDisplayName(string translation)
        => _languageNames.TryGetValue(translation, out string? name) ? name : translation;

    internal static string GetFlagPath(string translation)
        => Path.Join(Translator.GetTranslationDir(), translation + ".gif");

    private void LoadTranslations()
    {
        if (_translationsLoaded)
        {
            return;
        }

        _translationsLoaded = true;
        List<string> translations = [.. Translator.GetAllTranslations()];
        translations.Sort();
        translations.Insert(0, "English");

        List<ListBoxItem> items = [];
        foreach (string translation in translations)
        {
            Grid content = new()
            {
                Width = 190,
                Height = 98,
                RowDefinitions = new RowDefinitions("78,20"),
            };
            Border imageHost = new()
            {
                Width = 150,
                Height = 75,
                Margin = new Avalonia.Thickness(0, 3, 0, 0),
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Top,
            };
            string imagePath = GetFlagPath(translation);
            if (File.Exists(imagePath))
            {
                Bitmap image = new(imagePath);
                _translationImages.Add(image);
                imageHost.Child = new Image
                {
                    Width = 150,
                    Height = 75,

                    // The original image list scales every flag to 150x75.
                    Stretch = Stretch.Fill,
                    Source = image,
                };
            }

            content.Children.Add(imageHost);
            TextBlock label = new()
            {
                Text = GetDisplayName(translation),
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center,
            };
            Grid.SetRow(label, 1);
            content.Children.Add(label);

            ListBoxItem item = new()
            {
                Content = content,
                Tag = translation,
            };
            item.PointerEntered += lvTranslations_ItemPointerEntered;
            item.PointerReleased += lvTranslations_ItemActivate;
            items.Add(item);
        }

        lvTranslations.ItemsSource = items;
    }

    private void FormChooseTranslation_FormClosing(object? sender, WindowClosingEventArgs e)
    {
        if (string.IsNullOrEmpty(AppSettings.Translation))
        {
            AppSettings.Translation.Value = "English";
        }
    }

    private void lvTranslations_ItemActivate(object? sender, RoutedEventArgs e)
    {
        // Avalonia exposes the two input routes separately from the list's selected item.
        if (e is PointerReleasedEventArgs { InitialPressMouseButton: not MouseButton.Left })
        {
            return;
        }

        // take the selection if any, else see the fallback in FormChooseTranslation_FormClosing
        if (lvTranslations.SelectedItem is ListBoxItem { Tag: string translation })
        {
            AppSettings.Translation.Value = translation;
            Close();
        }

        e.Handled = true;
    }

    private void lvTranslations_ItemPointerEntered(object? sender, PointerEventArgs e)
    {
        if (sender is ListBoxItem item)
        {
            // Avalonia constraint: reproduce NativeListView.HoverSelection at the item boundary.
            lvTranslations.SelectedItem = item;
        }
    }

    private void lvTranslations_KeyDown(object? sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter)
        {
            lvTranslations_ItemActivate(sender, e);
        }
    }
}
