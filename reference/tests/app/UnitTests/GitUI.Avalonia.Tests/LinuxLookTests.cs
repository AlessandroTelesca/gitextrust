using System.ComponentModel.Design;
using System.Reflection;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Headless;
using Avalonia.Headless.NUnit;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using Avalonia.Media.TextFormatting;
using Avalonia.Styling;
using Avalonia.Threading;
using Avalonia.VisualTree;
using AvaloniaEdit.Rendering;
using CommonTestUtils;
using GitCommands;
using GitCommands.Git;
using GitCommands.UserRepositoryHistory;
using GitExtensions.Extensibility;
using GitExtensions.Extensibility.Git;
using GitExtensions.Extensibility.Translations;
using GitExtUtils;
using GitUI;
using GitUI.CommandsDialogs;
using GitUI.CommandsDialogs.SettingsDialog.Pages;
using GitUI.Compat;
using GitUI.Editor;
using GitUI.UserControls.RevisionGrid;
using GitUI.UserControls.RevisionGrid.Graph;
using GitUIPluginInterfaces;
using Microsoft.VisualStudio.Threading;
using NSubstitute;
using SkiaSharp;
using Tmds.DBus.Protocol;
using WinFormsShims = GitExtensions.Shims.WinForms;

namespace GitExtensionsTests;

/// <summary>
///  Locks in the look fixes that make the Linux build resemble Git Extensions on Windows (decision D15):
///  bundled open fonts, monospace diff, light caption, full-width diff background, unclipped commit
///  dialog labels and a complete language dialog.
/// </summary>
[TestFixture]
[NonParallelizable]
public sealed class LinuxLookTests
{
    private const string BundledUi = "Selawik";
    private const string BundledMonospace = "Cascadia Mono";

    // ---- fonts ----------------------------------------------------------------------------------------

    [AvaloniaTest]
    public void Bundled_fonts_should_resolve_by_their_family_names()
    {
        ResolveFamilyName(new FontFamily(BundledUi)).Should().Be(BundledUi);
        ResolveFamilyName(new FontFamily(BundledMonospace)).Should().Be(BundledMonospace);

        // The Windows design defaults stand for the bundled fonts away from Windows.
        ResolveFamilyName(new FontFamily("Segoe UI")).Should().Be(BundledUi);
        ResolveFamilyName(new FontFamily("Consolas")).Should().Be(BundledMonospace);

        // Only those names are mapped: any other font still comes from the system.
        ResolveFamilyName(new FontFamily("DejaVu Serif")).Should().Be("DejaVu Serif");
        ResolveFamilyName(new FontFamily("DejaVu Sans Mono")).Should().Be("DejaVu Sans Mono");
        ResolveFamilyName(new FontFamily("No Such Font 123")).Should().Be(ResolveFamilyName(FontFamily.Default));

        // Cascadia Mono is fixed width, Selawik is proportional.
        MeasureWidth("i", new FontFamily(BundledMonospace)).Should().BeApproximately(MeasureWidth("W", new FontFamily(BundledMonospace)), 0.01);
        MeasureWidth("i", new FontFamily(BundledUi)).Should().BeLessThan(MeasureWidth("W", new FontFamily(BundledUi)) - 3);
    }

    [AvaloniaTest]
    public void Default_ui_font_should_be_the_bundled_Selawik_and_a_configured_font_should_win()
    {
        using AppSettingsTestScope settings = new();
        WinFormsShims.Font? previousDefault = WinFormsShims.SystemFonts.DefaultFont;
        WinFormsShims.Font? previousMessageBox = WinFormsShims.SystemFonts.MessageBoxFont;
        try
        {
            AvaloniaFontSettings.InstallSystemDefaults();
            AppSettings.Font.Name.Should().Be(BundledUi);
            AppSettings.CommitFont.Name.Should().Be(BundledUi);
            AppSettings.FixedWidthFont.Name.Should().Be("Consolas", "the stored default is the Windows one; the platform maps it");

            AvaloniaFontSettings.ApplyAppSettings();
            AssertApplicationFont("GitExtensionsUiFontFamily", BundledUi);
            AssertApplicationFont("GitExtensionsCommitFontFamily", BundledUi);
            AssertApplicationFont("GitExtensionsFixedWidthFontFamily", BundledMonospace);
            AssertApplicationFont("GitExtensionsMonospaceFontFamily", BundledMonospace);

            // A font the user configured is used as is, whether it is installed ("DejaVu Serif") or not.
            AppSettings.Font = new WinFormsShims.Font("DejaVu Serif", 10F);
            AppSettings.FixedWidthFont = new WinFormsShims.Font("DejaVu Sans Mono", 11F);
            AppSettings.MonospaceFont = new WinFormsShims.Font("DejaVu Sans Mono", 9F);
            AvaloniaFontSettings.ApplyAppSettings();
            AssertApplicationFont("GitExtensionsUiFontFamily", "DejaVu Serif");
            AssertApplicationFont("GitExtensionsFixedWidthFontFamily", "DejaVu Sans Mono");
            AssertApplicationFont("GitExtensionsMonospaceFontFamily", "DejaVu Sans Mono");

            FileViewer viewer = new();
            Window window = new() { Width = 400, Height = 200, Content = viewer };
            try
            {
                window.Show();
                Dispatcher.UIThread.RunJobs();
                ResolveFamilyName(viewer.TextEditor.FontFamily).Should().Be("DejaVu Sans Mono");
            }
            finally
            {
                window.Close();
            }
        }
        finally
        {
            WinFormsShims.SystemFonts.DefaultFont = previousDefault;
            WinFormsShims.SystemFonts.MessageBoxFont = previousMessageBox;
            settings.Dispose();
            AvaloniaFontSettings.ApplyAppSettings();
        }
    }

    [AvaloniaTest]
    public void Diff_editor_should_use_the_bundled_monospace_font()
    {
        using AppSettingsTestScope settings = new();
        FileViewer viewer = new();
        Window window = new() { Width = 600, Height = 240, Content = viewer };
        try
        {
            viewer.ViewPatch("@@ -1,2 +1,3 @@\n context line\n-old\n+# logging later\n");
            window.Show();
            Dispatcher.UIThread.RunJobs();

            AssertMonospace(viewer.TextEditor.FontFamily, viewer.TextEditor.FontSize);
            ResolveFamilyName(viewer.TextEditor.FontFamily).Should().Be(BundledMonospace);
        }
        finally
        {
            window.Close();
        }
    }

    [AvaloniaTest]
    public async Task Commit_dialog_should_use_the_bundled_fonts()
    {
        using CommitFixture fixture = new();
        using FormCommit form = new(new GitUICommands(fixture.Services, fixture.Module));
        form.Width = 1280;
        form.Height = 800;
        form.Show();
        try
        {
            await fixture.WaitUntilAsync(() => form.GetTestAccessor().Message.TextBox.IsLoaded);
            form.UpdateLayout();

            FileViewer diff = form.FindControl<FileViewer>("SelectedDiff")!;
            ResolveFamilyName(diff.TextEditor.FontFamily).Should().Be(BundledMonospace);
            AssertMonospace(diff.TextEditor.FontFamily, diff.TextEditor.FontSize);

            // As in Git Extensions the message uses the commit font, which defaults to the UI font.
            ResolveFamilyName(form.GetTestAccessor().Message.TextBox.FontFamily).Should().Be(BundledUi);
            ResolveFamilyName(form.FontFamily).Should().Be(BundledUi);
        }
        finally
        {
            form.Close();
            await form.WaitForClosePersistenceAsync();
        }
    }

    // ---- caption --------------------------------------------------------------------------------------

    [AvaloniaTest]
    public void Linux_caption_should_follow_the_application_theme_not_the_desktop_dark_preference()
    {
        Assume.That(OperatingSystem.IsLinux());
        Application application = Application.Current!;
        ThemeVariant previous = application.RequestedThemeVariant ?? ThemeVariant.Default;
        Dictionary<string, Dictionary<string, VariantValue>> darkDesktop = new()
        {
            ["org.gnome.desktop.wm.preferences"] = new() { ["button-layout"] = "close:minimize,maximize" },
            ["org.freedesktop.appearance"] = new() { ["color-scheme"] = 1u },
        };
        try
        {
            application.RequestedThemeVariant = ThemeVariant.Light;
            LinuxWindowChrome.ApplyDesktopSettings(application, darkDesktop);
            application.Resources["LinuxCaptionButtonLayout"].Should().Be("close:minimize,maximize", "the desktop still decides the buttons");
            application.Resources[LinuxWindowChrome.CaptionThemeVariantKey].Should().Be(ThemeVariant.Light);
            CaptionBackground(application).Should().Be(Color.Parse("#FAFAFA"));

            // A dark application gets the dark caption, whatever the desktop prefers.
            application.RequestedThemeVariant = ThemeVariant.Dark;
            LinuxWindowChrome.ApplyDesktopSettings(application, darkDesktop);
            application.Resources[LinuxWindowChrome.CaptionThemeVariantKey].Should().Be(ThemeVariant.Dark);
            CaptionBackground(application).Should().Be(Color.Parse("#303036"));

            application.RequestedThemeVariant = ThemeVariant.Light;
            application.Resources[LinuxWindowChrome.CaptionThemeVariantKey].Should().Be(ThemeVariant.Light);
        }
        finally
        {
            application.RequestedThemeVariant = previous;
        }

        static Color CaptionBackground(Application application)
        {
            ThemeVariant variant = (ThemeVariant)application.Resources[LinuxWindowChrome.CaptionThemeVariantKey]!;
            application.TryFindResource("LinuxCaptionBackground", variant, out object? brush).Should().BeTrue();
            return ((ISolidColorBrush)brush!).Color;
        }
    }

    [AvaloniaTest]
    public void Caption_template_should_take_its_theme_only_from_the_pinned_resource()
    {
        Assume.That(OperatingSystem.IsLinux());
        string xaml = File.ReadAllText(SourcePath("Styles", "LinuxWindowChrome.axaml"));

        // Underlay, overlay and fullscreen popover each sit in a scope pinned to the application theme resource.
        System.Text.RegularExpressions.Regex.Matches(xaml, "<ThemeVariantScope RequestedThemeVariant=\"\\{DynamicResource LinuxCaptionThemeVariant\\}\"")
            .Count.Should().Be(3);
        xaml.Should().NotContain("color-scheme", "the caption must not read the desktop's dark preference");
        Application.Current!.Resources.ContainsKey(LinuxWindowChrome.CaptionThemeVariantKey).Should().BeTrue();
    }

    // ---- diff background ------------------------------------------------------------------------------

    [AvaloniaTest]
    [TestCase(false)]
    [TestCase(true)]
    public void Diff_background_should_span_the_full_row(bool useGitColoring)
    {
        using AppSettingsTestScope settings = new();
        AppSettings.ReverseGitColoring.Value = true;
        FileViewer viewer = new();
        Window window = new() { Width = 700, Height = 240, Content = viewer };
        try
        {
            string patch = useGitColoring
                ? "\x1b[36m@@ -1,2 +1,2 @@\x1b[0m\n context\n\x1b[7;31m-x\x1b[0m\n\x1b[7;32m+y\x1b[0m\n"
                : "@@ -1,2 +1,2 @@\n context\n-x\n+y\n";
            viewer.ViewPatch(patch, useGitColoring: useGitColoring);
            window.Show();
            Dispatcher.UIThread.RunJobs();
            using WriteableBitmap frame = window.CaptureRenderedFrame() ?? throw new AssertionException("The diff editor did not render.");
            using MemoryStream encoded = new();
            frame.Save(encoded, PngBitmapEncoderOptions.Default);
            encoded.Position = 0;
            using SKBitmap pixels = SKBitmap.Decode(encoded);
            TextView textView = viewer.TextEditor.TextArea.TextView;

            // "+y" and "-x" are far shorter than the viewport; the colour still reaches its right edge.
            SamplePixel(4, textView.Bounds.Width - 12).Should().Be(new SKColor(0xC8, 0xFF, 0xC8), "an added line is #C8FFC8 across the row");
            SamplePixel(3, textView.Bounds.Width - 12).Should().Be(new SKColor(0xFF, 0xC8, 0xC8), "a removed line is #FFC8C8 across the row");
            SamplePixel(2, textView.Bounds.Width - 12).Should().Be(new SKColor(255, 255, 255), "context lines stay uncoloured");

            SKColor SamplePixel(int lineNumber, double x)
            {
                VisualLine line = textView.VisualLines.Single(candidate => candidate.FirstDocumentLine.LineNumber == lineNumber);
                Point sample = textView.TranslatePoint(new Point(x, line.VisualTop - textView.ScrollOffset.Y + (line.Height / 2)), window)!.Value;
                return pixels.GetPixel((int)sample.X, (int)sample.Y);
            }
        }
        finally
        {
            window.Close();
        }
    }

    // ---- commit dialog labels -------------------------------------------------------------------------

    [AvaloniaTest]
    [TestCase(BundledUi)]
    [TestCase("DejaVu Sans")]
    public async Task Commit_dialog_labels_should_not_be_clipped(string uiFont)
    {
        using CommitFixture fixture = new();
        AppSettings.Font = new WinFormsShims.Font(uiFont, 9F);
        AvaloniaFontSettings.ApplyAppSettings();
        using FormCommit form = new(new GitUICommands(fixture.Services, fixture.Module));
        form.Width = 1280;
        form.Height = 800;
        form.Show();
        try
        {
            await fixture.WaitUntilAsync(() => form.GetTestAccessor().Message.TextBox.IsLoaded);
            form.UpdateLayout();
            Dispatcher.UIThread.RunJobs();

            foreach (string name in new[] { "toolUnstageItem", "toolStageItem", "btnResetUnstagedChanges", "btnResetAllChanges", "Commit", "CommitAndPush", "createBranchToolStripButton" })
            {
                Button button = form.FindControl<Button>(name)!;
                button.IsVisible.Should().BeTrue(name);
                AccessText label = button.GetVisualDescendants().OfType<AccessText>().Single();
                using TextLayout layout = new(
                    label.Text!.Replace("_", string.Empty, StringComparison.Ordinal),
                    new Typeface(label.FontFamily, label.FontStyle, label.FontWeight),
                    label.FontSize,
                    Brushes.Black);
                double right = label.TranslatePoint(new Point(layout.WidthIncludingTrailingWhitespace, 0), button)!.Value.X;
                right.Should().BeLessThanOrEqualTo(button.Bounds.Width, $"the text of {name} ({label.Text}) must fit inside the button");
                label.Bounds.Width.Should().BeGreaterThanOrEqualTo(layout.WidthIncludingTrailingWhitespace - 0.5, $"{name} must not squeeze its text");
                button.DesiredSize.Width.Should().BeLessThanOrEqualTo(button.Bounds.Width + 0.5, name);
            }

            // Each command button keeps its icon clear of the border and its text clear of both the icon and the right
            // edge, untrimmed; the text stays roughly centred (shifted only as far as the icon requires).
            form.FindControl<Button>("StashStaged")!.IsVisible = true;
            form.UpdateLayout();
            foreach (string name in new[] { "Commit", "CommitAndPush", "StashStaged", "btnResetAllChanges", "btnResetUnstagedChanges" })
            {
                Button button = form.FindControl<Button>(name)!;
                Image icon = button.GetVisualDescendants().OfType<Image>().Single();
                AccessText label = button.GetVisualDescendants().OfType<AccessText>().Single();
                using TextLayout layout = new(
                    label.Text!.Replace("_", string.Empty, StringComparison.Ordinal),
                    new Typeface(label.FontFamily, label.FontStyle, label.FontWeight),
                    label.FontSize,
                    Brushes.Black);
                Rect iconBounds = new(icon.TranslatePoint(default, button)!.Value, icon.Bounds.Size);
                double labelLeft = label.TranslatePoint(default, button)!.Value.X;
                double labelRight = label.TranslatePoint(new Point(layout.WidthIncludingTrailingWhitespace, 0), button)!.Value.X;
                iconBounds.Left.Should().BeGreaterThanOrEqualTo(4, $"the icon of {name} must not touch the left border");
                labelLeft.Should().BeGreaterThanOrEqualTo(iconBounds.Right + 3, $"the text of {name} must keep a gap after its icon");
                labelRight.Should().BeLessThanOrEqualTo(button.Bounds.Width - 3, $"the text of {name} must keep a gap before the right border");
                label.Bounds.Width.Should().BeGreaterThanOrEqualTo(layout.WidthIncludingTrailingWhitespace - 0.5, $"{name} must not trim its text");
                label.TextTrimming.Should().Be(TextTrimming.None, name);
                double labelCentre = (labelLeft + labelRight) / 2;
                labelCentre.Should().BeApproximately(button.Bounds.Width / 2, 6, $"the text of {name} stays roughly centred");
            }

            // The commit buttons share one width and centre their text, as in Git Extensions.
            Button commit = form.FindControl<Button>("Commit")!;
            Button reset = form.FindControl<Button>("btnResetUnstagedChanges")!;
            reset.Bounds.Width.Should().BeApproximately(commit.Bounds.Width, 0.5);
            AccessText commitLabel = commit.GetVisualDescendants().OfType<AccessText>().Single();
            double centre = commitLabel.TranslatePoint(new Point(commitLabel.Bounds.Width / 2, 0), commit)!.Value.X;
            centre.Should().BeApproximately(commit.Bounds.Width / 2, 5);
        }
        finally
        {
            form.Close();
            await form.WaitForClosePersistenceAsync();
            AppSettings.Font = new WinFormsShims.Font(BundledUi, 9F);
            AvaloniaFontSettings.ApplyAppSettings();
        }
    }

    // ---- revision grid columns ------------------------------------------------------------------------

    [AvaloniaTest]
    [TestCase(BundledUi)]
    [TestCase("DejaVu Sans")]
    public void Revision_grid_date_should_fit_and_keep_a_gap_before_the_commit_hash(string uiFont)
    {
        using AppSettingsTestScope settings = new();
        AvaloniaSynchronizationContext.InstallIfNeeded();
        ThreadHelper.JoinableTaskContext = new JoinableTaskContext();
        AppSettings.Font = new WinFormsShims.Font(uiFont, 9F);
        AvaloniaFontSettings.ApplyAppSettings();
        AppSettings.RelativeDate.Value = false;
        AppSettings.ShowDateColumn.Value = true;
        AppSettings.ShowObjectIdColumn.Value = true;

        IGitModule module = Substitute.For<IGitModule>();
        IGitUICommands commands = Substitute.For<IGitUICommands>();
        commands.Module.Returns(module);
        commands.BrowseRepo.Returns(Substitute.For<IBrowseRepo>());
        commands.GetService(typeof(ResourceManager.IHotkeySettingsLoader)).Returns(Substitute.For<ResourceManager.IHotkeySettingsLoader>());
        IGitUICommandsSource source = Substitute.For<IGitUICommandsSource>();
        source.UICommands.Returns(commands);
        RevisionGridControl grid = new(Substitute.For<ICommitDataManager>()) { UICommandsSource = source };
        RevisionGraph graph = (RevisionGraph)typeof(RevisionGridControl).GetField("_revisionGraph", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(grid)!;

        // The widest times of day: two-digit hour, AM and PM.
        DateTime[] dates = [new(2026, 11, 28, 11, 28, 28, DateTimeKind.Local), new(2026, 11, 29, 23, 28, 28, DateTimeKind.Local)];
        ObjectId[] ids = [ObjectId.Parse("75ded5" + new string('a', 34)), ObjectId.Parse("898ab4" + new string('b', 34))];
        List<GitRevision> revisions = [];
        for (int index = 0; index < dates.Length; index++)
        {
            long unixTime = new DateTimeOffset(dates[index]).ToUnixTimeSeconds();
            revisions.Add(new GitRevision(ids[index])
            {
                ParentIds = index + 1 < ids.Length ? [ids[index + 1]] : [],
                Subject = $"Revision {index}",
                Author = "Ada Example",
                Committer = "Ada Example",
                AuthorUnixTime = unixTime,
                CommitUnixTime = unixTime,
            });
        }

        graph.Clear();
        graph.HeadId = ids[0];
        typeof(RevisionGridControl).GetField("_headId", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(grid, ids[0]);
        foreach (GitRevision revision in revisions)
        {
            graph.Add(revision);
        }

        graph.HighlightBranch(ids[0]);
        graph.LoadingCompleted();
        graph.CacheTo(graph.Count - 1, graph.Count - 1);
        grid.GetNativeTestAccessor().SetRevisions(revisions);
        Window window = new() { Width = 1280, Height = 300, Content = grid };
        try
        {
            window.Show();
            Dispatcher.UIThread.RunJobs();
            window.UpdateLayout();

            foreach (GitRevision revision in revisions)
            {
                Control row = grid.GetVisualDescendants().OfType<Control>().Single(control => control.Classes.Contains("revision-row")
                    && ReferenceEquals(control.DataContext, revision));
                TextBlock date = row.GetVisualDescendants().OfType<TextBlock>().Single(text => text.Classes.Contains("revision-date-cell"));
                TextBlock hash = row.GetVisualDescendants().OfType<TextBlock>().Single(text => text.Classes.Contains("revision-object-id-cell"));
                string expectedDate = revision.CommitDate.ToString("G");
                date.Text.Should().Be(expectedDate);
                hash.Text.Should().NotBeNullOrEmpty();

                // The date is shown whole at the default column width, in the font actually used for the grid.
                date.TextLayout.TextLines.Should().NotContain(line => line.HasCollapsed, $"'{expectedDate}' must not be ellipsized");
                using TextLayout layout = new(
                    date.Text!, new Typeface(date.FontFamily, date.FontStyle, date.FontWeight), date.FontSize, Brushes.Black);
                date.Bounds.Width.Should().BeGreaterThanOrEqualTo(layout.WidthIncludingTrailingWhitespace - 0.5, $"{uiFont}: '{expectedDate}' must fit its column");

                // And ends well before the hash starts.
                double dateInkEnd = date.TranslatePoint(new Point(layout.WidthIncludingTrailingWhitespace, 0), window)!.Value.X;
                double hashStart = hash.TranslatePoint(default, window)!.Value.X;
                (hashStart - dateInkEnd).Should().BeGreaterThanOrEqualTo(4, $"{uiFont}: the date text must not run into the hash");
            }
        }
        finally
        {
            window.Close();
            grid.CancelBackgroundTasks();
            grid.GetNativeTestAccessor().SetRevisions([]);
            Dispatcher.UIThread.RunJobs();
            AppSettings.Font = new WinFormsShims.Font(BundledUi, 9F);
            AvaloniaFontSettings.ApplyAppSettings();
        }
    }

    // ---- language dialog ------------------------------------------------------------------------------

    [AvaloniaTest]
    public void Language_dialog_should_have_a_flag_and_a_readable_name_for_every_language()
    {
        string[] translations = ["English", .. Translator.GetAllTranslations()];
        translations.Length.Should().BeGreaterThan(20);
        foreach (string translation in translations)
        {
            File.Exists(FormChooseTranslation.GetFlagPath(translation)).Should().BeTrue($"{translation} needs a flag");
            string name = FormChooseTranslation.GetDisplayName(translation);
            char.IsUpper(name[0]).Should().BeTrue($"{translation} is shown as a language name, not as the code '{name}'");
            if (char.IsLower(translation[0]))
            {
                name.Should().NotBe(translation);
            }
        }

        foreach (string code in new[] { "ar", "fa", "fi", "he", "hr", "hu" })
        {
            FormChooseTranslation.GetDisplayName(code).Should().NotBe(code);
        }

        // Every flag is a real picture, not the blank placeholder some languages used to share.
        foreach (string code in new[] { "ar", "fa", "he", "hr" })
        {
            using Bitmap flag = new(FormChooseTranslation.GetFlagPath(code));
            flag.PixelSize.Width.Should().BeGreaterThan(100);
            new FileInfo(FormChooseTranslation.GetFlagPath(code)).Length.Should().BeGreaterThan(1500, $"{code}.gif must not be the blank placeholder");
        }
    }

    [AvaloniaTest]
    public void Language_dialog_should_show_names_flags_and_three_filled_columns_without_clipped_text()
    {
        using AppSettingsTestScope settings = new();
        FormChooseTranslation dialog = new();
        try
        {
            dialog.Show();
            Dispatcher.UIThread.RunJobs();
            ListBox list = dialog.FindControl<ListBox>("lvTranslations")!;
            ListBoxItem[] items = [.. list.GetVisualDescendants().OfType<ListBoxItem>()];
            items.Should().NotBeEmpty();
            foreach (ListBoxItem item in list.Items.Cast<ListBoxItem>())
            {
                string translation = (string)item.Tag!;
                item.GetVisualDescendants().OfType<TextBlock>().Single().Text.Should().Be(FormChooseTranslation.GetDisplayName(translation));
                item.GetVisualDescendants().OfType<Image>().Should().ContainSingle($"{translation} has a flag");
            }

            // The original three-column shape fills the window: three tiles per row and no room for a fourth.
            double firstRowY = items[0].TranslatePoint(default, list)!.Value.Y;
            ListBoxItem[] firstRow = [.. items.Where(item => Math.Abs(item.TranslatePoint(default, list)!.Value.Y - firstRowY) < 1)];
            firstRow.Length.Should().Be(3, "three flags per row");
            double freeWidth = list.Bounds.Width - firstRow.Max(item => item.TranslatePoint(new Point(item.Bounds.Width, 0), list)!.Value.X);
            freeWidth.Should().BeLessThan(items[0].Bounds.Width, "no empty fourth column is left on the right");

            // The header labels are tall enough for their text, descenders included.
            foreach (string name in new[] { "label1", "label2" })
            {
                TextBlock label = dialog.FindControl<TextBlock>(name)!;
                label.Bounds.Height.Should().BeGreaterThanOrEqualTo(label.DesiredSize.Height - 0.5, name);
                label.Bounds.Width.Should().BeGreaterThanOrEqualTo(label.DesiredSize.Width - 0.5, name);
                label.Bounds.Height.Should().BeGreaterThan(label.FontSize, $"{name} keeps the descenders of its font");
            }
        }
        finally
        {
            dialog.Close();
        }
    }

    // ---- helpers --------------------------------------------------------------------------------------

    private static string SourcePath(string directory, string file, [System.Runtime.CompilerServices.CallerFilePath] string testFile = "")
        => Path.GetFullPath(Path.Combine(
            Path.GetDirectoryName(testFile)!, "..", "..", "..", "..", "src", "app", "GitUI.Avalonia", directory, file));

    private static string ResolveFamilyName(FontFamily family)
    {
        FontManager.Current.TryGetGlyphTypeface(new Typeface(family), out GlyphTypeface? glyphs).Should().BeTrue();
        return glyphs!.FamilyName;
    }

    private static double MeasureWidth(string text, FontFamily family, double size = 14)
    {
        using TextLayout layout = new(text, new Typeface(family), size, Brushes.Black);
        return layout.WidthIncludingTrailingWhitespace;
    }

    private static void AssertMonospace(FontFamily family, double size)
    {
        double i = MeasureWidth("iiii", family, size);
        double w = MeasureWidth("WWWW", family, size);
        i.Should().BeApproximately(w, 0.01, "'i' and 'W' have the same advance in a fixed-width font");
    }

    private static void AssertApplicationFont(string resourceKey, string expectedFamilyName)
    {
        FontFamily family = (FontFamily)Application.Current!.Resources[resourceKey]!;
        ResolveFamilyName(family).Should().Be(expectedFamilyName, resourceKey);
    }

    private sealed class CommitFixture : IDisposable
    {
        private readonly AppSettingsTestScope _settings = new();
        private readonly string _workingDirectory = Path.Combine(Path.GetTempPath(), $"GitExtensions.Avalonia.LookTests-{Guid.NewGuid():N}");
        private readonly string _originalDirectory = Directory.GetCurrentDirectory();
        private readonly string _originalExecutablePath;
        private readonly WinFormsShims.IMessageBoxHost? _previousMessageBoxHost;

        public CommitFixture()
        {
            AvaloniaSynchronizationContext.InstallIfNeeded();
            ThreadHelper.JoinableTaskContext = new JoinableTaskContext();
            AppSettings.TestAccessor accessor = AppSettings.GetTestAccessor();
            _originalExecutablePath = accessor.ApplicationExecutablePath;
            accessor.ApplicationExecutablePath = Path.Combine(TestContext.CurrentContext.WorkDirectory, "GitExtensions.Avalonia.exe");

            Services = new ServiceContainer();
            GitExtUtils.ServiceContainerRegistry.RegisterServices(Services);
            System.IO.Abstractions.FileSystem fileSystem = new();
            GitDirectoryResolver gitDirectoryResolver = new(fileSystem);
            RepositoryDescriptionProvider repositoryDescriptionProvider = new(gitDirectoryResolver);
            Services.AddService<System.IO.Abstractions.IFileSystem>(fileSystem);
            Services.AddService<IGitDirectoryResolver>(gitDirectoryResolver);
            Services.AddService<IRepositoryDescriptionProvider>(repositoryDescriptionProvider);
            GitCommands.ServiceContainerRegistry.RegisterServices(Services);
            GitUI.ServiceContainerRegistry.RegisterServices(Services);
            try
            {
                _previousMessageBoxHost = WinFormsShims.ShimHost.MessageBoxHost;
            }
            catch (InvalidOperationException)
            {
                _previousMessageBoxHost = null;
            }

            WinFormsShims.ShimHost.MessageBoxHost = new YesMessageBoxHost();

            Directory.CreateDirectory(_workingDirectory);
            Module = new GitModule(Services.GetRequiredService<IGitExecutorProvider>(), _workingDirectory);
            Module.GitExecutable.RunCommand(new GitArgumentBuilder("init") { "--quiet" });
            Module.SetSetting("user.name", "Avalonia Test");
            Module.SetSetting("user.email", "avalonia@example.com");
            Module.SetSetting("commit.gpgsign", "false");
            File.WriteAllText(Path.Combine(_workingDirectory, "tracked.txt"), "initial line\n");
            Module.GitExecutable.RunCommand(new GitArgumentBuilder("add") { "--", "tracked.txt" });
            Module.GitExecutable.RunCommand(new GitArgumentBuilder("commit") { "--quiet", "-m", "initial" });
            File.AppendAllText(Path.Combine(_workingDirectory, "tracked.txt"), "modified line\n");
            File.WriteAllText(Path.Combine(_workingDirectory, "untracked.txt"), "new line\n");
        }

        public ServiceContainer Services { get; }

        public GitModule Module { get; }

        public async Task WaitUntilAsync(Func<bool> condition)
        {
            for (int attempt = 0; attempt < 200 && !condition(); attempt++)
            {
                Dispatcher.UIThread.RunJobs();
                await Task.Delay(25);
            }

            condition().Should().BeTrue();
        }

        public void Dispose()
        {
            try
            {
                AppSettings.GetTestAccessor().ApplicationExecutablePath = _originalExecutablePath;
                if (_previousMessageBoxHost is not null)
                {
                    WinFormsShims.ShimHost.MessageBoxHost = _previousMessageBoxHost;
                }

                Services.Dispose();
                Directory.SetCurrentDirectory(_originalDirectory);
                TestDirectory.Delete(_workingDirectory);
            }
            finally
            {
                _settings.Dispose();
            }
        }
    }

    private sealed class YesMessageBoxHost : WinFormsShims.IMessageBoxHost
    {
        public WinFormsShims.DialogResult Show(
            WinFormsShims.IWin32Window? owner,
            string? text,
            string? caption,
            WinFormsShims.MessageBoxButtons buttons,
            WinFormsShims.MessageBoxIcon icon,
            WinFormsShims.MessageBoxDefaultButton defaultButton)
            => WinFormsShims.DialogResult.Yes;
    }
}
