using System.Xml.Serialization;

namespace GitExtensions.Extensibility.Translations.Xliff;

/// <summary>Provides a translation for a specific language.</summary>
[XmlRoot("xliff")]
public class TranslationFile : ITranslation
{
    public TranslationFile()
    {
        Version = "1.0";
        TranslationCategories = [];
    }

    public TranslationFile(string sourceLanguage, string? targetLanguage)
        : this()
    {
        GitExVersion = "";
        SourceLanguage = sourceLanguage;
        TargetLanguage = targetLanguage;
    }

    [XmlAttribute("version")]
    public string Version { get; set; }

    [XmlAttribute("GitExVersion")]
    public string? GitExVersion { get; set; }

    [XmlIgnore]
    public string? SourceLanguage { get; set; }

    [XmlIgnore]
    public string? TargetLanguage { get; set; }

    [XmlElement(ElementName = "file")]
    public List<TranslationCategory> TranslationCategories { get; set; }

    public TranslationCategory FindOrAddTranslationCategory(string? translationCategory)
    {
        TranslationCategory? tc = GetTranslationCategory(translationCategory);
        if (tc is null)
        {
            tc = new TranslationCategory(translationCategory, SourceLanguage, TargetLanguage);
            AddTranslationCategory(tc);
        }

        return tc;
    }

    // See TranslationBody: an index replaces the linear scan over every category done for every translated property.
    private readonly object _indexLock = new();
    private Dictionary<string, TranslationCategory>? _categoryIndex;
    private List<TranslationCategory>? _indexedCategories;
    private int _indexedCount;

    public void AddTranslationCategory(TranslationCategory translationCategory)
    {
        if (string.IsNullOrEmpty(translationCategory.Name))
        {
            throw new InvalidOperationException("Cannot add translationCategory without name");
        }

        lock (_indexLock)
        {
            bool indexIsCurrent = _categoryIndex is not null && ReferenceEquals(_indexedCategories, TranslationCategories) && _indexedCount == TranslationCategories.Count;
            TranslationCategories.Add(translationCategory);
            if (indexIsCurrent)
            {
                _categoryIndex!.TryAdd(translationCategory.Name.TrimStart('_'), translationCategory);
                _indexedCount = TranslationCategories.Count;
            }
        }
    }

    public TranslationCategory? GetTranslationCategory(string? name)
    {
        if (name is null)
        {
            return null;
        }

        string key = name.TrimStart('_');
        lock (_indexLock)
        {
            if (_categoryIndex is null || !ReferenceEquals(_indexedCategories, TranslationCategories) || _indexedCount != TranslationCategories.Count)
            {
                Dictionary<string, TranslationCategory> index = new(TranslationCategories.Count);
                foreach (TranslationCategory category in TranslationCategories)
                {
                    if (category.Name is not null)
                    {
                        // The first category wins, as it did with List.Find.
                        index.TryAdd(category.Name.TrimStart('_'), category);
                    }
                }

                _categoryIndex = index;
                _indexedCategories = TranslationCategories;
                _indexedCount = TranslationCategories.Count;
            }

            return _categoryIndex.TryGetValue(key, out TranslationCategory? found)
                && found.Name is not null && found.Name.TrimStart('_') == key
                ? found
                : null;
        }
    }

    public void Sort()
    {
        TranslationCategories.Sort();
        foreach (TranslationCategory tc in TranslationCategories)
        {
            tc.Body.TranslationItems.Sort();
        }
    }

    public void AddTranslationItem(string category, string item, string property, string neutralValue)
    {
        FindOrAddTranslationCategory(category).Body.AddTranslationItemIfNotExist(new TranslationItem(item, property, neutralValue));
    }

    public string? TranslateItem(string category, string item, string property, Func<string?> provideDefaultValue)
    {
        TranslationCategory tc = FindOrAddTranslationCategory(category);

        TranslationItem? ti = tc.Body.GetTranslationItem(item, property);

        if (ti is null)
        {
            // if an item is not translated, then store its default value
            // to be able to retrieve it later (eg. when to a caption
            // is added an additional information like 'Commit (<number of changes>)',
            // and then the caption needs to be refreshed)
            string? defaultValue = provideDefaultValue();
            tc.Body.AddTranslationItemIfNotExist(new TranslationItem(item, property, defaultValue));
            return defaultValue;
        }

        if (string.IsNullOrEmpty(ti.Value))
        {
            return ti.Source;
        }

        return ti.Value;
    }
}
