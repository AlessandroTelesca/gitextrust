using System.Globalization;
using NUnit.Framework.Interfaces;

[assembly: GitExtensionsTests.FileDescriptorProbe]

namespace GitExtensionsTests;

/// <summary>
/// Diagnostic, off by default: when GITEXTENSIONS_FD_PROBE names a file, appends the process's inotify, socket and
/// total file-descriptor counts after every test, so a leak can be attributed to the test that introduced it.
/// </summary>
[AttributeUsage(AttributeTargets.Assembly)]
public sealed class FileDescriptorProbeAttribute : Attribute, ITestAction
{
    private static readonly string? ProbePath = Environment.GetEnvironmentVariable("GITEXTENSIONS_FD_PROBE");
    private static readonly object Gate = new();

    public ActionTargets Targets => ActionTargets.Test;

    public void BeforeTest(ITest test)
    {
    }

    public void AfterTest(ITest test)
    {
        if (string.IsNullOrEmpty(ProbePath) || !OperatingSystem.IsLinux())
        {
            return;
        }

        if (Environment.GetEnvironmentVariable("GITEXTENSIONS_FD_PROBE_GC") == "1")
        {
            // Tells garbage that merely awaits finalization apart from descriptors that something still roots.
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
        }

        (int inotify, int sockets, int total) = Count();
        lock (Gate)
        {
            File.AppendAllText(ProbePath, string.Create(CultureInfo.InvariantCulture, $"{inotify}\t{sockets}\t{total}\t{test.FullName}\n"));
        }
    }

    internal static (int Inotify, int Sockets, int Total) Count()
    {
        int inotify = 0;
        int sockets = 0;
        int total = 0;
        foreach (string fd in Directory.EnumerateFileSystemEntries("/proc/self/fd"))
        {
            string? target;
            try
            {
                target = new FileInfo(fd).LinkTarget;
            }
            catch (IOException)
            {
                continue;
            }

            total++;
            if (target is null)
            {
                continue;
            }

            if (target.Contains("inotify", StringComparison.Ordinal))
            {
                inotify++;
            }
            else if (target.StartsWith("socket:", StringComparison.Ordinal))
            {
                sockets++;
            }
        }

        return (inotify, sockets, total);
    }
}
