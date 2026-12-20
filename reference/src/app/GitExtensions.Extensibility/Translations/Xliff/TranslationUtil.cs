using System.Collections;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.Diagnostics.CodeAnalysis;
using System.Reflection;

namespace GitExtensions.Extensibility.Translations.Xliff;

public static class TranslationUtil
{
    private const BindingFlags _propertyFlags
        = BindingFlags.Public | BindingFlags.Instance | BindingFlags.Static |
          BindingFlags.NonPublic | BindingFlags.SetProperty;
    private const BindingFlags _fieldFlags
        = BindingFlags.Public | BindingFlags.Instance | BindingFlags.Static |
          BindingFlags.NonPublic | BindingFlags.SetField;

    private static readonly HashSet<string> _processedAssemblies = [];

    private static readonly string[] _translatableItemInComponentNames =
    [
        "AccessibleDescription",
        "AccessibleName",
        "Caption",
        "Text",
        "ToolTipText",
        "Title"
    ];

    // Walking a control's properties with reflection (and looking up its LocalizableProperties attribute for each of
    // them) used to be repeated for every control instance on every Translate call. What is translatable depends only
    // on the type, so it is computed once per type. Only the checks that look at an instance stay per instance.
    private static readonly ConcurrentDictionary<Type, FieldInfo[]> _fieldsByType = new();
    private static readonly ConcurrentDictionary<Type, PropertyInfo[]> _componentPropertiesByType = new();
    private static readonly ConcurrentDictionary<Type, PropertyInfo[]> _headerTextPropertiesByType = new();
    private static readonly ConcurrentDictionary<Type, (PropertyInfo Property, bool IsComponentProperty)[]> _boxPropertiesByType = new();

    private static bool IsTranslatableItemInComponent(PropertyInfo property, string[]? localizableItemNames)
    {
        return property.PropertyType == typeof(string)
            && (localizableItemNames ?? _translatableItemInComponentNames).Contains(property.Name, StringComparer.Ordinal);
    }

    private static readonly string[] UnTranslatableDLLs =
    [
        "mscorlib",
        "Microsoft",
        "Presentation",
        "WindowsBase",
        "ICSharpCode",
        "access",
        "SMDiag",
        "System",
        "vshost",
        "RestSharp",
        "EnvDTE",
        "Newtonsoft",
        "ConEmuWinForms",
        "TranslationApp",
        "netstandard",
    ];

    private static bool AllowTranslateProperty([NotNullWhen(returnValue: true)] string? text)
    {
        if (text is null)
        {
            return false;
        }

        return text.Any(char.IsLetter);
    }

    public static IEnumerable<(string Name, object Item)> GetObjFields(object obj, string? objName)
    {
        if (objName is not null)
        {
            yield return (objName, obj);
        }

        foreach (FieldInfo field in _fieldsByType.GetOrAdd(obj.GetType(), GetTranslatableFields))
        {
            yield return (field.Name, field.GetValue(obj)!);
        }
    }

    private static FieldInfo[] GetTranslatableFields(Type type)
    {
        // Public AND modifiable (NOT readonly) fields are skipped.
        return type.GetFields(_fieldFlags).Where(field => !field.IsPublic || field.IsInitOnly).ToArray();
    }

    public static void AddTranslationItem(string category, object obj, string propName, ITranslation translation)
    {
        PropertyInfo? property = obj?.GetType().GetProperty(propName, _propertyFlags);

        if (property?.GetValue(obj, null) is string value && AllowTranslateProperty(value))
        {
            translation.AddTranslationItem(category, propName, "Text", value);
        }
    }

    public static void AddTranslationItemsFromFields(string category, object obj, ITranslation translation)
    {
        if (obj is null)
        {
            return;
        }

        AddTranslationItemsFromList(category, translation, GetObjFields(obj, "$this"));
    }

    private static IEnumerable<PropertyInfo> GetItemPropertiesEnumerator(string name, object? item)
    {
        if (item is null)
        {
            yield break;
        }

        // Skip controls with a name started with "_NO_TRANSLATE_"
        // this is a naming convention, these are not translated
        if (name.StartsWith("_NO_TRANSLATE_"))
        {
            yield break;
        }

        Type type = item.GetType();
        if (item is DataGridViewColumn column)
        {
            if (column.Visible)
            {
                foreach (PropertyInfo property in _headerTextPropertiesByType.GetOrAdd(type, GetHeaderTextProperties))
                {
                    yield return property;
                }
            }
        }
        else if (item is ComboBox || item is ListBox)
        {
            foreach ((PropertyInfo property, bool isComponentProperty) in _boxPropertiesByType.GetOrAdd(type, GetBoxProperties))
            {
                if (isComponentProperty || (property.GetValue(item, null) is IList items && items.Count != 0))
                {
                    yield return property;
                }
            }
        }
        else
        {
            foreach (PropertyInfo property in _componentPropertiesByType.GetOrAdd(type, GetComponentProperties))
            {
                yield return property;
            }
        }
    }

    private static PropertyInfo[] GetComponentProperties(Type type)
    {
        string[]? localizableItemNames = GetLocalizablePropertiesFromAttribute(type);
        return type.GetProperties(_fieldFlags).Where(property => IsTranslatableItemInComponent(property, localizableItemNames)).ToArray();
    }

    private static PropertyInfo[] GetHeaderTextProperties(Type type)
    {
        return type.GetProperties(_fieldFlags)
            .Where(property => property.Name.Equals("HeaderText", StringComparison.CurrentCulture))
            .ToArray();
    }

    private static (PropertyInfo Property, bool IsComponentProperty)[] GetBoxProperties(Type type)
    {
        string[]? localizableItemNames = GetLocalizablePropertiesFromAttribute(type);
        string[] boxItemNames = localizableItemNames ?? ["Items"];
        List<(PropertyInfo, bool)> properties = [];
        foreach (PropertyInfo property in type.GetProperties(_fieldFlags))
        {
            if (IsTranslatableItemInComponent(property, localizableItemNames))
            {
                properties.Add((property, true));
            }
            else if (boxItemNames.Contains(property.Name, StringComparer.Ordinal))
            {
                // Translatable only while the instance has items.
                properties.Add((property, false));
            }
        }

        return [.. properties];
    }

    public static void AddTranslationItemsFromList(string category, ITranslation translation, IEnumerable<(string Name, object Item)> items)
    {
        foreach ((string itemName, object itemObj) in items)
        {
            if (itemObj is ToolTip tooltip)
            {
                string toolTipTitle = tooltip.ToolTipTitle;

                if (!string.IsNullOrEmpty(toolTipTitle))
                {
                    translation.AddTranslationItem(category, itemName, "ToolTipTitle", toolTipTitle);
                }

                foreach ((string itemNameForTooltip, object itemObjForTooltip) in items)
                {
                    if (itemObjForTooltip is Control control)
                    {
                        string? tooltipString = tooltip.GetToolTip(control);
                        if (!string.IsNullOrEmpty(tooltipString))
                        {
                            // Will add an entry in the xlf file with id `NameOfControl.NameOfTooltipControl` ex: "PushToRemote.toolTip1"
                            translation.AddTranslationItem(category, itemNameForTooltip, itemName, tooltipString);
                        }
                    }
                }

                continue;
            }

            foreach (PropertyInfo property in GetItemPropertiesEnumerator(itemName, itemObj))
            {
                object? value = property.GetValue(itemObj, null);

                if (value is null)
                {
                    continue;
                }

                if (value is string valueStr)
                {
                    if (AllowTranslateProperty(valueStr))
                    {
                        translation.AddTranslationItem(category, itemName, property.Name, valueStr);
                    }

                    continue;
                }

                if (value is IList listItems)
                {
                    for (int index = 0; index < listItems.Count; index++)
                    {
                        string? listItem = listItems[index] as string;

                        if (AllowTranslateProperty(listItem))
                        {
                            translation.AddTranslationItem(category, itemName, "Item" + index, listItem);
                        }
                    }
                }
            }
        }
    }

    public static void TranslateItemsFromList(string category, ITranslation translation, IEnumerable<(string Name, object Item)> items)
    {
        foreach ((string itemName, object itemObj) in items)
        {
            // If a user control is being translated through its host control (e.g. FilterToolBar is hosted on FormBrowse,
            // and its translations are recorded under 'FormBrowse' node) then the host's "$this.Text" will be applied to
            // the user control's "Text" property as well.
            // Which is obviously incorrect, so skip any "$this" for types other than the host's type.
            if (itemName == "$this" && itemObj.GetType().Name != category)
            {
                Debug.WriteLine($"TRANSLATION: [{category}]: Skip '$this' for {itemObj.GetType().Name}");
                continue;
            }

            if (itemObj is ToolTip tooltip)
            {
                static string? ProvideDefaultValue() => null;

                string? toolTipTitle = translation.TranslateItem(category, itemName, "ToolTipTitle", ProvideDefaultValue);

                if (!string.IsNullOrEmpty(toolTipTitle))
                {
                    tooltip.ToolTipTitle = toolTipTitle;
                }

                foreach ((string itemNameForTooltip, object itemObjForTooltip) in items)
                {
                    if (itemObjForTooltip is Control control)
                    {
                        string? tooltipString = translation.TranslateItem(category, itemNameForTooltip, itemName, ProvideDefaultValue);

                        if (!string.IsNullOrEmpty(tooltipString))
                        {
                            tooltip.SetToolTip(control, tooltipString);
                        }
                    }
                }

                continue;
            }

            foreach (PropertyInfo propertyInfo in GetItemPropertiesEnumerator(itemName, itemObj))
            {
                PropertyInfo property = propertyInfo; // copy for lambda

                if (property.Name == "Items" && typeof(IList).IsAssignableFrom(property.PropertyType))
                {
                    IList list = (IList)property.GetValue(itemObj, null)!;
                    for (int index = 0; index < list.Count; index++)
                    {
                        if (list[index] is string listValue)
                        {
                            string ProvideDefaultValue() => listValue;
                            string? value = translation.TranslateItem(category, itemName, "Item" + index,
                                ProvideDefaultValue);

                            if (!string.IsNullOrEmpty(value) && !string.Equals(value, listValue, StringComparison.Ordinal))
                            {
                                list[index] = value;
                            }
                        }
                    }
                }
                else if (property.PropertyType.IsEquivalentTo(typeof(string)))
                {
                    string ProvideDefaultValue() => (string)property.GetValue(itemObj, null)!;
                    string? value = translation.TranslateItem(category, itemName, property.Name, ProvideDefaultValue);

                    if (!string.IsNullOrEmpty(value))
                    {
                        SetIfChanged(property, itemObj, value);
                    }
                    else if (property.Name == "ToolTipText" &&
                             !string.IsNullOrEmpty((string?)property.GetValue(itemObj, null)))
                    {
                        value = translation.TranslateItem(category, itemName, "Text", ProvideDefaultValue);
                        if (!string.IsNullOrEmpty(value))
                        {
                            SetIfChanged(property, itemObj, value);
                        }
                    }
                }
            }
        }
    }

    /// <summary>Writes <paramref name="value"/> unless the property already has it: English (and every string the
    /// catalog leaves untouched) is applied to controls that already show it, and a setter is not free.</summary>
    private static void SetIfChanged(PropertyInfo property, object item, string value)
    {
        if (!property.CanWrite)
        {
            return;
        }

        if (string.Equals((string?)property.GetValue(item, null), value, StringComparison.Ordinal))
        {
            return;
        }

        property.SetValue(item, value, null);
    }

    public static void TranslateProperty(string category, object obj, string propName, ITranslation translation)
    {
        PropertyInfo? property = obj?.GetType().GetProperty(propName, _propertyFlags);

        if (property is null)
        {
            return;
        }

        string? value = translation.TranslateItem(category, propName, "Text", ProvideDefaultValue);

        if (!string.IsNullOrEmpty(value) && property.CanWrite)
        {
            property.SetValue(obj, value, null);
        }

        static string ProvideDefaultValue() => "";
    }

    public static void TranslateItemsFromFields(string category, object obj, ITranslation translation)
    {
        if (obj is null)
        {
            return;
        }

        TranslateItemsFromList(category, translation, GetObjFields(obj, "$this"));
    }

    /// <summary>true if the specified <see cref="Assembly"/> may be translatable.</summary>
    private static bool IsTranslatable(this Assembly assembly)
    {
        bool isInvalid = UnTranslatableDLLs.Any(
            asm => assembly.FullName!.StartsWith(asm, StringComparison.OrdinalIgnoreCase));

        return !isInvalid;
    }

    public static Dictionary<string, List<Type>> GetTranslatableTypes()
    {
        Dictionary<string, List<Type>> dictionary = [];
        foreach (Assembly assembly in AppDomain.CurrentDomain.GetAssemblies().Where(p => !p.IsDynamic))
        {
            if (_processedAssemblies.Contains(assembly.FullName!))
            {
                continue;
            }

            _processedAssemblies.Add(assembly.FullName!);

            if (!assembly.IsTranslatable())
            {
                continue;
            }

            bool isPlugin = assembly.Location.ToPosixPath().Contains("/Plugins/", StringComparison.OrdinalIgnoreCase);
            string key = isPlugin ? ".Plugins" : "";

            if (!dictionary.TryGetValue(key, out List<Type>? list))
            {
                list = [];
                dictionary.Add(key, list);
            }

            foreach (Type type in GetLoadableTypes(assembly))
            {
                if (type.IsClass && typeof(ITranslate).IsAssignableFrom(type) && !type.IsAbstract)
                {
                    list.Add(type);
                }
            }
        }

        return dictionary;
    }

    public static object? CreateInstanceOfClass(Type type)
    {
        const BindingFlags constructorFlags = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance;

        object? obj = null;

        ConstructorInfo[] constructors = type.GetConstructors(constructorFlags);

        // try to find parameterless constructor first
        foreach (ConstructorInfo constructor in constructors)
        {
            if (constructor.GetParameters().Length == 0)
            {
                obj = Activator.CreateInstance(type, true);
            }
        }

        if (obj is null && constructors.Length != 0)
        {
            ConstructorInfo parameterConstructor = constructors[0];
            ParameterInfo[] parameters = parameterConstructor.GetParameters();
            obj = parameterConstructor.Invoke(new object[parameters.Length]);
        }

        return obj;
    }

    private static IEnumerable<Type> GetLoadableTypes(Assembly assembly)
    {
        try
        {
            return assembly.GetTypes();
        }
        catch (ReflectionTypeLoadException e)
        {
            Console.WriteLine($"ERROR getting types of {assembly.Location}:");
            Console.WriteLine(e);
            Console.WriteLine("Processing the following types anyway:");
            foreach (Type? type in e.Types.Where(t => t != null)!)
            {
                Console.WriteLine(type?.FullName);
            }

            return e.Types.Where(t => t != null)!;
        }
    }

    private static string[]? GetLocalizablePropertiesFromAttribute(Type type)
    {
        return type
            .GetCustomAttribute<LocalizablePropertiesAttribute>()
            ?.TranslatableProperties;
    }

    private static readonly char PosixDirectorySeparatorChar = '/';
    private static readonly char NativeDirectorySeparatorChar = Path.DirectorySeparatorChar;

    /// <summary>
    ///  Replaces native path separator with POSIX path separator (/).
    /// </summary>
    [return: NotNullIfNotNull(nameof(path))]
    private static string? ToPosixPath(this string? path)
    {
        return path?.Replace(NativeDirectorySeparatorChar, PosixDirectorySeparatorChar);
    }
}
