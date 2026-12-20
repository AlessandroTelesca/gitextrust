using System.Xml.Serialization;

namespace GitExtensions.Extensibility.Translations.Xliff;

public class TranslationBody
{
    public TranslationBody()
    {
        TranslationItems = [];
    }

    [XmlElement(ElementName = "trans-unit")]
    public List<TranslationItem> TranslationItems { get; set; }

    // Looking up an item used to scan the whole list (allocating trimmed names on the way) for every property of
    // every translated control. The index is built on first lookup and kept in step with the Add methods below; it
    // is rebuilt whenever the list instance or its length changed behind our back (deserialization, Sort keeps it).
    private readonly object _indexLock = new();
    private Dictionary<(string Name, string? Property), TranslationItem>? _index;
    private List<TranslationItem>? _indexedList;
    private int _indexedCount;

    public void AddTranslationItem(TranslationItem translationItem)
    {
        if (string.IsNullOrEmpty(translationItem.Name))
        {
            throw new InvalidOperationException($"Cannot add {nameof(TranslationItem)} without name");
        }

        AddToList(translationItem);
    }

    public void AddTranslationItemIfNotExist(TranslationItem translationItem)
    {
        if (string.IsNullOrEmpty(translationItem.Name))
        {
            throw new InvalidOperationException($"Cannot add {nameof(TranslationItem)} without name");
        }

        TranslationItem? ti = GetTranslationItem(translationItem.Name, translationItem.Property);
        if (ti is null)
        {
            if (translationItem.Property == "ToolTipText")
            {
                ti = GetTranslationItem(translationItem.Name, "Text");
                if (ti is null || translationItem.Source != ti.Source)
                {
                    AddToList(translationItem);
                }
            }
            else
            {
                AddToList(translationItem);
            }
        }
        else
        {
            DebugHelpers.Assert(ti.Value == translationItem.Value, "ti.Value == translationItem.Value");
        }
    }

    public TranslationItem? GetTranslationItem(string name, string? property)
    {
        string key = name.TrimStart('_');
        lock (_indexLock)
        {
            Dictionary<(string Name, string? Property), TranslationItem> index = GetIndex();
            if (index.TryGetValue((key, property), out TranslationItem? item)
                && item.Name is not null && item.Property == property && item.Name.TrimStart('_') == key)
            {
                return item;
            }

            // A miss is authoritative unless an item was renamed in place; that is not done after loading.
            return null;
        }
    }

    private void AddToList(TranslationItem translationItem)
    {
        lock (_indexLock)
        {
            bool indexIsCurrent = _index is not null && ReferenceEquals(_indexedList, TranslationItems) && _indexedCount == TranslationItems.Count;
            TranslationItems.Add(translationItem);
            if (indexIsCurrent)
            {
                _index!.TryAdd((translationItem.Name!.TrimStart('_'), translationItem.Property), translationItem);
                _indexedCount = TranslationItems.Count;
            }
        }
    }

    private Dictionary<(string Name, string? Property), TranslationItem> GetIndex()
    {
        if (_index is null || !ReferenceEquals(_indexedList, TranslationItems) || _indexedCount != TranslationItems.Count)
        {
            Dictionary<(string Name, string? Property), TranslationItem> index = new(TranslationItems.Count);
            foreach (TranslationItem item in TranslationItems)
            {
                if (item.Name is not null)
                {
                    // The first item wins, as it did with List.Find.
                    index.TryAdd((item.Name.TrimStart('_'), item.Property), item);
                }
            }

            _index = index;
            _indexedList = TranslationItems;
            _indexedCount = TranslationItems.Count;
        }

        return _index;
    }
}
