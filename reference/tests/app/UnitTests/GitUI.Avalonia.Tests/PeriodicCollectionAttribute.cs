using NUnit.Framework.Interfaces;

[assembly: GitExtensionsTests.PeriodicCollection]

namespace GitExtensionsTests;

/// <summary>
/// Runs a full garbage collection every <see cref="Interval"/> tests.
/// </summary>
/// <remarks>
/// Tests drop repositories, settings caches and their <see cref="FileSystemWatcher"/>s without disposing them. A collected
/// watcher closes its inotify instance, but without memory pressure the collection can come hundreds of tests late, and
/// a Linux desktop session allows only about 128 inotify instances per user.
/// </remarks>
[AttributeUsage(AttributeTargets.Assembly)]
public sealed class PeriodicCollectionAttribute : Attribute, ITestAction
{
    private const int Interval = 25;
    private static int _completed;

    public ActionTargets Targets => ActionTargets.Test;

    public void BeforeTest(ITest test)
    {
    }

    public void AfterTest(ITest test)
    {
        if (Interlocked.Increment(ref _completed) % Interval != 0)
        {
            return;
        }

        GC.Collect();
        GC.WaitForPendingFinalizers();
        GC.Collect();
    }
}
