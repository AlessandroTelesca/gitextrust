using System.Diagnostics;
using System.Reflection;
using Avalonia.Controls;
using Avalonia.Headless.NUnit;
using Avalonia.LogicalTree;
using GitExtensions.Extensibility.Translations;
using GitExtensions.Extensibility.Translations.Xliff;
using GitUI;
using GitUI.CommandsDialogs;
using Microsoft.VisualStudio.Threading;

namespace GitExtensionsTests;

/// <summary>
///  Applying a language to the browse form's ~40 translated controls happens on the startup path, English included
///  (FormBrowse's own TranslateItems override is what installs its toolbar tooltips, so English cannot simply be
///  skipped). These tests pin the lookup structures that keep that cheap and print the timings.
/// </summary>
[TestFixture]
[NonParallelizable]
public sealed class TranslationStartupPerfTests
{
    private JoinableTaskContext? _previousContext;
    private JoinableTaskContext? _context;

    [SetUp]
    public void SetUp()
    {
        _previousContext = ThreadHelper.HasJoinableTaskContext ? ThreadHelper.JoinableTaskContext : null;
        _context = new JoinableTaskContext();
        ThreadHelper.JoinableTaskContext = _context;
    }

    [TearDown]
    public void TearDown()
    {
        ThreadHelper.JoinableTaskContext = _previousContext!;
        _context?.Dispose();
    }

    [Test]
    public void Category_and_item_lookup_should_follow_additions_and_ignore_leading_underscores()
    {
        TranslationFile file = new("en", "de");
        file.GetTranslationCategory("Form").Should().BeNull();

        file.AddTranslationItem("Form", "_field", "Text", "source");
        TranslationCategory category = file.GetTranslationCategory("_Form")!;
        category.Should().BeSameAs(file.GetTranslationCategory("Form"));
        category.Body.GetTranslationItem("field", "Text")!.Source.Should().Be("source");
        category.Body.GetTranslationItem("_field", "Text").Should().BeSameAs(category.Body.GetTranslationItem("field", "Text"));
        category.Body.GetTranslationItem("field", "ToolTipText").Should().BeNull();

        // Additions made after the first lookup must be visible, whether or not they went through the Add methods.
        file.AddTranslationItem("Form", "other", "Text", "other source");
        file.AddTranslationItem("Second", "x", "Text", "x source");
        category.Body.GetTranslationItem("other", "Text")!.Source.Should().Be("other source");
        file.GetTranslationCategory("Second")!.Body.GetTranslationItem("x", "Text")!.Source.Should().Be("x source");

        category.Body.TranslationItems.Add(new TranslationItem("direct", "Text", "direct source"));
        category.Body.GetTranslationItem("direct", "Text")!.Source.Should().Be("direct source");
        file.TranslationCategories.Add(new TranslationCategory("Direct", "en"));
        file.GetTranslationCategory("Direct").Should().NotBeNull();

        // The first entry wins, like List.Find did.
        category.Body.TranslationItems.Add(new TranslationItem("field", "Text", "duplicate"));
        category.Body.GetTranslationItem("field", "Text")!.Source.Should().Be("source");
    }

    [Test]
    public void Lookups_should_return_the_same_entries_as_a_linear_search_for_every_german_item()
    {
        IDictionary<string, TranslationFile> translation = Translator.GetTranslation("German");
        translation.Should().NotBeEmpty();
        int checkedItems = 0;
        foreach (TranslationFile file in translation.Values)
        {
            foreach (TranslationCategory category in file.TranslationCategories)
            {
                TranslationCategory expectedCategory = file.TranslationCategories.Find(c => c.Name!.TrimStart('_') == category.Name!.TrimStart('_'))!;
                file.GetTranslationCategory(category.Name).Should().BeSameAs(expectedCategory);
                foreach (TranslationItem item in category.Body.TranslationItems)
                {
                    TranslationItem expected = expectedCategory.Body.TranslationItems.Find(
                        t => t.Name!.TrimStart('_') == item.Name!.TrimStart('_') && t.Property == item.Property)!;
                    expectedCategory.Body.GetTranslationItem(item.Name!, item.Property).Should().BeSameAs(expected);
                    checkedItems++;
                }
            }
        }

        checkedItems.Should().BeGreaterThan(1000);
    }

    [Test]
    public void Translation_should_apply_per_type_property_rules_and_skip_values_that_are_already_current()
    {
        TranslationFile file = new("en", "de");
        file.AddTranslationItem("Host", "plain", "Text", "Plain");
        file.AddTranslationItem("Host", "plain", "Other", "Other");
        file.AddTranslationItem("Host", "restricted", "Text", "Restricted");
        file.AddTranslationItem("Host", "restricted", "Other", "Other restricted");
        file.GetTranslationCategory("Host")!.Body.GetTranslationItem("plain", "Text")!.Value = "Schlicht";
        file.GetTranslationCategory("Host")!.Body.GetTranslationItem("plain", "Other")!.Value = "Anderes";
        file.GetTranslationCategory("Host")!.Body.GetTranslationItem("restricted", "Text")!.Value = "Eingeschraenkt";
        file.GetTranslationCategory("Host")!.Body.GetTranslationItem("restricted", "Other")!.Value = "Anderes eingeschraenkt";

        // Two instances of each type, translated twice: the per-type cache must serve every instance.
        PlainItem[] plain = [new() { Text = "Plain", Other = "Other" }, new() { Text = "Plain", Other = "Other" }];
        RestrictedItem[] restricted = [new() { Text = "Restricted", Other = "Other restricted" }, new() { Text = "Restricted", Other = "Other restricted" }];
        for (int pass = 0; pass < 2; pass++)
        {
            foreach (PlainItem item in plain)
            {
                TranslationUtils.TranslateItemsFromList("Host", file, [("plain", item)]);
                item.Text.Should().Be("Schlicht");
                item.Other.Should().Be("Other", "only the default property names are translated");
            }

            foreach (RestrictedItem item in restricted)
            {
                TranslationUtils.TranslateItemsFromList("Host", file, [("restricted", item)]);
                item.Text.Should().Be("Restricted", "LocalizableProperties replaces the default property names");
                item.Other.Should().Be("Anderes eingeschraenkt");
            }
        }

        // A value that is already current is not written again: the object initializer wrote once, the first pass wrote
        // the translation, and the second pass wrote nothing.
        plain[0].TextWrites.Should().Be(2);
        restricted[0].OtherWrites.Should().Be(2);

        // English-like catalog (empty targets): the sources equal the current text, so nothing is written at all.
        TranslationFile english = new("en", null);
        english.AddTranslationItem("Host", "plain", "Text", "Plain");
        PlainItem untouched = new() { Text = "Plain" };
        TranslationUtils.TranslateItemsFromList("Host", english, [("plain", untouched)]);
        untouched.Text.Should().Be("Plain");
        untouched.TextWrites.Should().Be(1, "only the object initializer wrote");
    }

    private sealed class PlainItem
    {
        private string _text = string.Empty;

        public int TextWrites { get; private set; }

        public string Text
        {
            get => _text;
            set
            {
                _text = value;
                TextWrites++;
            }
        }

        public string Other { get; set; } = string.Empty;
    }

    [LocalizableProperties("Other")]
    private sealed class RestrictedItem
    {
        private string _other = string.Empty;

        public int OtherWrites { get; private set; }

        public string Text { get; set; } = string.Empty;

        public string Other
        {
            get => _other;
            set
            {
                _other = value;
                OtherWrites++;
            }
        }
    }

    [AvaloniaTest]
    public void Translate_timing_over_the_browse_startup_controls()
    {
        // No assertion on absolute time (machines differ): prints the first (catalog load included) and a second pass.
        FormBrowse form = CreateForm();
        List<ITranslate> controls = GetTranslatableControls(form);
        TestContext.Out.WriteLine($"Translatable controls in the browse form: {controls.Count}");
        controls.Should().HaveCountGreaterThan(20);

        foreach (string language in new[] { "English", "German" })
        {
            using TranslationTestScope scope = new(language);
            Stopwatch first = Stopwatch.StartNew();
            foreach (ITranslate control in controls)
            {
                Translator.Translate(control, language);
            }

            first.Stop();

            Stopwatch second = Stopwatch.StartNew();
            foreach (ITranslate control in controls)
            {
                Translator.Translate(control, language);
            }

            second.Stop();
            TestContext.Out.WriteLine($"{language}: first pass {first.Elapsed.TotalMilliseconds:F1} ms (includes loading the catalogs), second pass {second.Elapsed.TotalMilliseconds:F1} ms");
        }
    }

    // The form is intentionally not disposed: closing a browse form that was never given UICommands throws from its
    // revision grid's detach handler, which is unrelated to translation.
    private static FormBrowse CreateForm() => new();

    private static List<ITranslate> GetTranslatableControls(Window form)
    {
        List<ITranslate> controls = [(ITranslate)form];
        controls.AddRange(form.GetLogicalDescendants().OfType<ITranslate>());
        return controls;
    }

    /// <summary>Every string the translation walkers can write on the translated controls.</summary>
    private static List<string> Snapshot(List<ITranslate> hosts)
    {
        List<string> lines = [];
        HashSet<object> visited = new(ReferenceEqualityComparer.Instance);
        foreach (ITranslate host in hosts)
        {
            string hostName = host.GetType().Name;
            foreach ((string name, object item) in TranslationUtils.GetObjFields(host, "$this"))
            {
                if (item is not null && visited.Add(item))
                {
                    SnapshotItem(lines, hostName, name, item);
                }
            }
        }

        return lines;
    }

    private static void SnapshotItem(List<string> lines, string hostName, string name, object item)
    {
        foreach (PropertyInfo property in item.GetType().GetProperties(BindingFlags.Public | BindingFlags.Instance))
        {
            if (property.GetIndexParameters().Length != 0 || !property.CanRead)
            {
                continue;
            }

            object? value;
            try
            {
                value = property.GetValue(item);
            }
            catch
            {
                continue;
            }

            switch (value)
            {
                case string text when property.PropertyType == typeof(string) && property.Name != "Name":
                    lines.Add($"{hostName}.{name}.{property.Name}={text}");
                    break;
                case System.Collections.IList list when property.Name == "Items":
                    for (int i = 0; i < list.Count; i++)
                    {
                        if (list[i] is string listText)
                        {
                            lines.Add($"{hostName}.{name}.Item{i}={listText}");
                        }
                    }

                    break;
            }
        }

        if (item is Control control && ToolTip.GetTip(control) is { } tip)
        {
            lines.Add($"{hostName}.{name}.Tip={(tip is ToolTip { Content: { } content } ? content : tip)}");
        }
    }
}
