using System.Reflection;
using CommonTestUtils;
using GitCommands.Settings;
using GitCommands.Utils;
using NUnit.Framework.Interfaces;

[assembly: GitExtensionsTests.ReleaseRepositorySettings]

namespace GitExtensionsTests;

/// <summary>
/// Stops the settings-file watchers of repositories before their directories are deleted.
/// </summary>
/// <remarks>
/// Every repository a test opens creates cached settings files (<see cref="FileSettingsCache"/>), each with a
/// <see cref="FileSystemWatcher"/> on the repository directory. On Linux a watcher owns an inotify instance and a thread
/// blocked in <c>read</c>. When the watched directory is deleted the kernel removes the watch, no further event ever
/// wakes that thread, and the instance is never closed: not by <c>Dispose</c>, not by the finalizer. A test run
/// therefore piled up thousands of inotify instances (the per-user limit is 128 on a typical desktop). Disposing the
/// caches while the directory still exists releases the instance cleanly.
/// </remarks>
internal static class SettingsWatcherRelease
{
    private static readonly FieldInfo CacheMap = typeof(WeakRefCache).GetField("_weakMap", BindingFlags.Instance | BindingFlags.NonPublic)
        ?? throw new MissingFieldException(nameof(WeakRefCache), "_weakMap");

    private static readonly FieldInfo CacheLock = typeof(WeakRefCache).GetField("_weakMapLock", BindingFlags.Instance | BindingFlags.NonPublic)
        ?? throw new MissingFieldException(nameof(WeakRefCache), "_weakMapLock");

    /// <summary>Disposes the cached settings files inside <paramref name="directory"/>, before the test deletes it.</summary>
    public static void DisposeCachesUnder(string directory)
    {
        string prefix = Path.GetFullPath(directory).TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;
        Dispose(GetCaches().Where(cache => Path.GetFullPath(cache.SettingsFilePath).StartsWith(prefix, StringComparison.Ordinal)));
    }

    internal static HashSet<FileSettingsCache> Snapshot() => [.. GetCaches()];

    /// <summary>
    /// Disposes the settings files of repositories created since <paramref name="before"/>. Repository settings live in a
    /// <c>.git</c> directory or next to one; the shared application settings do not and stay untouched.
    /// </summary>
    internal static void DisposeRepositoryCachesCreatedSince(HashSet<FileSettingsCache> before)
        => Dispose(GetCaches().Where(cache => !before.Contains(cache) && IsRepositorySettingsFile(cache.SettingsFilePath)));

    private static bool IsRepositorySettingsFile(string settingsFilePath)
    {
        // A repository's settings sit in its git directory (.git, or .git/modules/<name> for a submodule) or next to a
        // .git entry, which is a file in a submodule's work tree.
        string? directory = Path.GetDirectoryName(settingsFilePath);
        return directory is not null
            && (directory.Contains(Path.DirectorySeparatorChar + ".git" + Path.DirectorySeparatorChar, StringComparison.Ordinal)
                || Path.GetFileName(directory) == ".git"
                || Path.Exists(Path.Combine(directory, ".git")));
    }

    private static List<FileSettingsCache> GetCaches()
    {
        List<FileSettingsCache> caches = [];
        Lock gate = (Lock)CacheLock.GetValue(WeakRefCache.Default)!;
        using (gate.EnterScope())
        {
            foreach (WeakReference reference in ((Dictionary<string, WeakReference>)CacheMap.GetValue(WeakRefCache.Default)!).Values)
            {
                if (reference.Target is FileSettingsCache cache)
                {
                    caches.Add(cache);
                }
            }
        }

        return caches;
    }

    private static void Dispose(IEnumerable<FileSettingsCache> caches)
    {
        if (!OperatingSystem.IsLinux())
        {
            return;
        }

        foreach (FileSettingsCache cache in caches.ToArray())
        {
            cache.Dispose();
        }
    }
}

/// <summary>
/// Releases the settings watchers of the repositories a test created, when the test ends.
/// </summary>
/// <remarks>
/// <see cref="GitModuleTestHelper"/> disposes only the top-level settings of its module, and its clean-up (registered with
/// <see cref="Epilogue"/>, which this assembly does not enable, so it never deletes anything) would leave the other settings
/// files of the repository watching a directory that is later deleted. Tests run one at a time, so no other test uses
/// the repositories this one created.
/// </remarks>
[AttributeUsage(AttributeTargets.Assembly)]
public sealed class ReleaseRepositorySettingsAttribute : Attribute, ITestAction
{
    private HashSet<FileSettingsCache> _before = [];

    public ActionTargets Targets => ActionTargets.Test;

    public void BeforeTest(ITest test) => _before = SettingsWatcherRelease.Snapshot();

    public void AfterTest(ITest test) => SettingsWatcherRelease.DisposeRepositoryCachesCreatedSince(_before);
}
