using System.Collections.Concurrent;
using System.ComponentModel.Design;
using System.Diagnostics;
using System.Text;
using Avalonia.Headless.NUnit;
using Avalonia.Threading;
using GitCommands;
using GitCommands.Git;
using GitExtensions.Extensibility;
using GitExtensions.Extensibility.Git;
using GitExtUtils;
using GitUI;
using GitUI.CommandsDialogs;
using GitUI.CommandsDialogs.BrowseDialog;
using GitUIPluginInterfaces;
using GitCall = GitExtensionsTests.StartupGitCallsTests.GitCall;
using RecordingExecutorProvider = GitExtensionsTests.StartupGitCallsTests.RecordingExecutorProvider;

namespace GitExtensionsTests;

/// <summary>
///  Counts the git processes that opening a repository in the browse window starts, so duplicated calls are noticed.
/// </summary>
[TestFixture]
[NonParallelizable]
public sealed class StartupGitCallsTests
{
    // Optional measuring mode: open this repository instead of a small generated one and write the report to the second path.
    private const string RepositoryVariable = "STARTUPPROBE_REPO";
    private const string ReportVariable = "STARTUPPROBE_REPORT";

    [Test]
    public async Task Browse_startup_should_not_repeat_the_same_git_query()
    {
        await DedicatedHeadlessTestSession.RunAsync(async () =>
        {
            using JoinableTaskContextTestScope context = new();
            using AppSettingsTestScope settings = new();
            using ServiceContainer services = new();
            GitExtensions.ServiceContainerRegistry.RegisterServices(services);
            AppSettings.CheckForUpdates.Value = false;
            AgeIsolatedGitConfigFiles();

            string? existing = Environment.GetEnvironmentVariable(RepositoryVariable);
            string directory = existing ?? Path.Combine(Path.GetTempPath(), $"GitExtensions.StartupGitCalls-{Guid.NewGuid():N}");
            try
            {
                if (existing is null)
                {
                    CreateRepository(services, directory);
                }

                List<GitCall> calls = await OpenBrowseAndCollectAsync(services, directory);

                string? report = Environment.GetEnvironmentVariable(ReportVariable);
                if (report is not null)
                {
                    File.WriteAllLines(report, calls.Select(call => $"{call.Milliseconds,6} ms  {(call.IsUiThread ? "UI  " : "pool")}  {call.Arguments}{call.Origin}"));
                }

                foreach (IGrouping<string, GitCall> group in calls.GroupBy(call => call.Arguments).OrderByDescending(group => group.Count()))
                {
                    await TestContext.Out.WriteLineAsync($"{group.Count(),3} x {group.Key}");
                }

                if (existing is null)
                {
                    calls.GroupBy(call => call.Arguments)
                        .Where(group => group.Count() > 1)
                        .Select(group => $"{group.Count()} x {group.Key}")
                        .Should().BeEmpty("opening a repository should not start the same git query twice");
                }
            }
            finally
            {
                if (existing is null)
                {
                    TestDirectory.Delete(directory);
                }
            }
        });
    }

    /// <summary>
    ///  The test isolation has just written the global and system config files, which an existing installation has not.
    /// </summary>
    internal static void AgeIsolatedGitConfigFiles()
    {
        foreach (string variable in new[] { "GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM" })
        {
            if (Environment.GetEnvironmentVariable(variable) is { Length: > 0 } path && File.Exists(path))
            {
                File.SetLastWriteTimeUtc(path, DateTime.UtcNow.AddMinutes(-5));
            }
        }
    }

    private static void CreateRepository(IServiceProvider services, string directory)
    {
        Directory.CreateDirectory(directory);
        GitModule repository = new(services.GetRequiredService<IGitExecutorProvider>(), directory);
        repository.GitExecutable.RunCommand(new GitArgumentBuilder("init") { "--quiet" }).Should().BeTrue();
        repository.SetSetting("user.name", "Avalonia Test");
        repository.SetSetting("user.email", "avalonia@example.com");
        repository.GitExecutable.RunCommand(new GitArgumentBuilder("remote") { "add", "origin", "https://example.invalid/repo.git" }).Should().BeTrue();
        for (int i = 0; i < 3; i++)
        {
            File.WriteAllText(Path.Combine(directory, "tracked.txt"), $"content {i}");
            repository.GitExecutable.RunCommand(new GitArgumentBuilder("add") { "--", "tracked.txt" }).Should().BeTrue();
            repository.GitExecutable.RunCommand(new GitArgumentBuilder("commit") { "--quiet", "-m", $"commit-{i}" }).Should().BeTrue();
        }

        // The state of files that were written moments ago is not remembered, an existing repository has older ones.
        File.SetLastWriteTimeUtc(Path.Combine(directory, ".git", "index"), DateTime.UtcNow.AddMinutes(-5));
        File.SetLastWriteTimeUtc(Path.Combine(directory, ".git", "config"), DateTime.UtcNow.AddMinutes(-5));
    }

    private static async Task<List<GitCall>> OpenBrowseAndCollectAsync(ServiceContainer services, string directory)
    {
        ConcurrentQueue<GitCall> calls = [];
        Stopwatch clock = Stopwatch.StartNew();
        bool captureOrigin = Environment.GetEnvironmentVariable(ReportVariable) is not null;

        // Every module of the window shares the provider, so replacing it records the calls of all of them.
        IGitExecutorProvider provider = services.GetRequiredService<IGitExecutorProvider>();
        services.RemoveService<IGitExecutorProvider>();
        services.AddService<IGitExecutorProvider>(new RecordingExecutorProvider(provider, calls, clock, captureOrigin));
        GitModule module = new(services.GetRequiredService<IGitExecutorProvider>(), directory);

        using FormBrowse form = new(new GitUICommands(services, module), new BrowseArguments());
        TaskCompletionSource loaded = new(TaskCreationOptions.RunContinuationsAsynchronously);
        form.RevisionGrid.RevisionsLoaded += (_, _) => loaded.TrySetResult();
        form.Show();
        using CancellationTokenSource deadline = new(TimeSpan.FromSeconds(90));
        await loaded.Task.WaitAsync(deadline.Token);
        await TestContext.Out.WriteLineAsync($"revisions loaded after {clock.ElapsedMilliseconds} ms");

        // Let the follow-up work (selection, commit info, status, ahead/behind) start.
        await Task.Delay(TimeSpan.FromSeconds(4));
        await TestContext.Out.WriteLineAsync($"settled after {clock.ElapsedMilliseconds} ms");
        form.Close();
        return [.. calls];
    }

    internal sealed record GitCall(long Milliseconds, bool IsUiThread, string Arguments, string Origin);

    internal sealed class RecordingExecutable(IExecutable inner, ConcurrentQueue<GitCall> calls, Stopwatch clock, bool captureOrigin) : IExecutable
    {
        public string WorkingDir => inner.WorkingDir;

        public string Command => inner.Command;

        public string PrefixArguments => inner.PrefixArguments;

        public IProcess Start(ArgumentString arguments = default, bool createWindow = false, bool redirectInput = false,
            bool redirectOutput = false, Encoding? outputEncoding = null, bool useShellExecute = false,
            bool throwOnErrorExit = true, CancellationToken cancellationToken = default)
        {
            string origin = captureOrigin
                ? Environment.NewLine + string.Join(Environment.NewLine, new StackTrace(1, false).GetFrames()
                    .Select(frame => frame.GetMethod())
                    .Where(method => method?.DeclaringType?.Namespace?.StartsWith("GitCommands", StringComparison.Ordinal) == true
                        || method?.DeclaringType?.Namespace?.StartsWith("GitUI", StringComparison.Ordinal) == true)
                    .Take(14)
                    .Select(method => $"        at {method!.DeclaringType!.Name}.{method.Name}"))
                : "";
            calls.Enqueue(new GitCall(clock.ElapsedMilliseconds, Dispatcher.UIThread.CheckAccess(), arguments.ToString(), origin));
            return inner.Start(arguments, createWindow, redirectInput, redirectOutput, outputEncoding, useShellExecute, throwOnErrorExit, cancellationToken);
        }
    }

    internal sealed class RecordingExecutor : IGitExecutor
    {
        private readonly IGitExecutor _inner;

        public RecordingExecutor(IGitExecutor inner, IExecutable recording)
        {
            _inner = inner;
            GitExecutable = recording;
            GitCommandRunner = new GitCommandRunner(recording, () => GitModule.SystemEncoding);
        }

        public bool IsReftableRepo { get => _inner.IsReftableRepo; set => _inner.IsReftableRepo = value; }

        public string WorkingDir => _inner.WorkingDir;

        public IExecutable GitExecutable { get; }

        public IGitCommandRunner GitCommandRunner { get; }

        public IExecutable GitWindowsExecutable => GitExecutable;

        public IGitCommandRunner GitWindowsCommandRunner => GitCommandRunner;

        public string WslDistro => _inner.WslDistro;

        public string GetGitDirectory() => _inner.GetGitDirectory();
    }

    internal sealed class RecordingExecutorProvider(IGitExecutorProvider inner, ConcurrentQueue<GitCall> calls, Stopwatch clock, bool captureOrigin) : IGitExecutorProvider
    {
        private readonly ConcurrentDictionary<string, IGitExecutor> _executors = new(StringComparer.Ordinal);

        public IGitExecutor GetExecutor(string repositoryPath)
            => _executors.GetOrAdd(repositoryPath, path => Wrap(inner.GetExecutor(path)));

        public IGitExecutor GetNewExecutor(string repositoryPath)
            => _executors[repositoryPath] = Wrap(inner.GetNewExecutor(repositoryPath));

        private IGitExecutor Wrap(IGitExecutor executor)
            => new RecordingExecutor(executor, new RecordingExecutable(executor.GitExecutable, calls, clock, captureOrigin));
    }
}

/// <summary>
///  The module answers repeated questions about the repository without starting git again, as long as the answer cannot have changed.
/// </summary>
[TestFixture]
[NonParallelizable]
public sealed class GitModuleCallCachingTests
{
    private ServiceContainer _services = null!;
    private IGitExecutorProvider _plainProvider = null!;
    private ConcurrentQueue<GitCall> _calls = null!;
    private string _directory = null!;
    private GitModule _module = null!;
    private JoinableTaskContextTestScope _context = null!;

    [SetUp]
    public void SetUp()
    {
        _context = new JoinableTaskContextTestScope();
        StartupGitCallsTests.AgeIsolatedGitConfigFiles();
        _services = new ServiceContainer();
        GitExtUtils.ServiceContainerRegistry.RegisterServices(_services);
        System.IO.Abstractions.FileSystem fileSystem = new();
        _services.AddService<System.IO.Abstractions.IFileSystem>(fileSystem);
        _services.AddService<IGitDirectoryResolver>(new GitDirectoryResolver(fileSystem));
        GitCommands.ServiceContainerRegistry.RegisterServices(_services);

        _directory = Path.Combine(Path.GetTempPath(), $"GitExtensions.CallCaching-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_directory);
        _plainProvider = _services.GetRequiredService<IGitExecutorProvider>();
        Git("init", "--quiet", "--initial-branch=main");
        Git("config", "user.name", "Avalonia Test");
        Git("config", "user.email", "avalonia@example.com");
        Git("remote", "add", "origin", "https://example.invalid/one.git");
        File.WriteAllText(Path.Combine(_directory, "tracked.txt"), "base\n");
        Git("add", "--", "tracked.txt");
        Git("commit", "--quiet", "-m", "base");

        _calls = [];
        RecordingExecutorProvider provider = new(_plainProvider, _calls, Stopwatch.StartNew(), captureOrigin: false);
        _module = new GitModule(provider, _directory);
    }

    [TearDown]
    public void TearDown()
    {
        _services.Dispose();
        TestDirectory.Delete(_directory);
        _context.Dispose();
    }

    [AvaloniaTest]
    public void GetRemoteNames_should_ask_git_once_while_the_config_stays_the_same()
    {
        // A config that has just been written is asked again every time, as the timestamp cannot tell two writes apart.
        _module.GetRemoteNames().Should().Equal("origin");
        _module.GetRemoteNames().Should().Equal("origin");
        Count("remote").Should().Be(2);

        SetConfigAge(TimeSpan.FromMinutes(5));
        _calls.Clear();
        _module.GetRemoteNames().Should().Equal("origin");
        _module.GetRemoteNames().Should().Equal("origin");
        _module.GetRemoteNames().Should().Equal("origin");
        Count("remote").Should().Be(1);

        // Changes of the config are seen at once, whoever makes them.
        Git("remote", "add", "second", "https://example.invalid/two.git");
        _module.GetRemoteNames().Should().BeEquivalentTo("origin", "second");
        _module.AddRemote("third", "https://example.invalid/three.git");
        _module.GetRemoteNames().Should().BeEquivalentTo("origin", "second", "third");
        _module.RemoveRemote("third");
        _module.GetRemoteNames().Should().BeEquivalentTo("origin", "second");
        _module.SetSetting("remote.fourth.url", "https://example.invalid/four.git");
        _module.GetRemoteNames().Should().BeEquivalentTo("origin", "second", "fourth");

        // Invalidating the git settings (as the window does when it is activated again) drops the names, too.
        SetConfigAge(TimeSpan.FromMinutes(5));
        _module.GetRemoteNames();
        _calls.Clear();
        _module.GetRemoteNames();
        Count("remote").Should().Be(0);
        _module.InvalidateGitSettings();
        _module.GetRemoteNames().Should().BeEquivalentTo("origin", "second", "fourth");
        Count("remote").Should().Be(1);
    }

    [AvaloniaTest]
    public async Task GetRemoteNames_should_let_concurrent_callers_share_one_git_call()
    {
        SetConfigAge(TimeSpan.FromMinutes(5));
        await Task.WhenAll(Enumerable.Range(0, 8).Select(_ => Task.Run(() => _module.GetRemoteNames())));

        Count("remote").Should().Be(1);
    }

    [AvaloniaTest]
    public void GitCommonDirectory_should_be_read_without_git_and_match_it_for_a_linked_worktree()
    {
        string expected = Path.GetFullPath(Path.Combine(_directory, ".git"));
        Path.TrimEndingDirectorySeparator(Path.GetFullPath(_module.GitCommonDirectory)).Should().Be(expected);

        string worktree = _directory + "-worktree";
        try
        {
            Git("worktree", "add", "--quiet", "-b", "linked", worktree);
            GitModule linked = new(new RecordingExecutorProvider(_plainProvider, _calls, Stopwatch.StartNew(), captureOrigin: false), worktree);

            string fromGit = Path.GetFullPath(_plainProvider.GetExecutor(worktree).GitExecutable
                .GetOutput(new GitArgumentBuilder("rev-parse") { "--git-common-dir" }).Trim(), worktree);
            Path.TrimEndingDirectorySeparator(Path.GetFullPath(linked.GitCommonDirectory)).Should().Be(Path.TrimEndingDirectorySeparator(fromGit)).And.Be(expected);
            Count("rev-parse --git-common-dir").Should().Be(0);
        }
        finally
        {
            TestDirectory.Delete(worktree);
        }
    }

    [AvaloniaTest]
    public void InTheMiddleOfConflictedMerge_should_ask_git_again_only_after_the_index_changed()
    {
        string file = Path.Combine(_directory, "tracked.txt");
        Git("checkout", "--quiet", "-b", "side");
        File.WriteAllText(file, "side\n");
        Git("commit", "--quiet", "-a", "-m", "side");
        Git("checkout", "--quiet", "main");
        File.WriteAllText(file, "main\n");
        Git("commit", "--quiet", "-a", "-m", "main");
        _plainProvider.GetExecutor(_directory).GitExecutable
            .Execute(new GitArgumentBuilder("merge") { "side" }, throwOnErrorExit: false).ExitedSuccessfully.Should().BeFalse();

        // An index that has just been written is asked again every time, as the timestamp cannot tell two writes apart.
        _module.InTheMiddleOfConflictedMerge().Should().BeTrue();
        _module.InTheMiddleOfConflictedMerge().Should().BeTrue();
        Count("ls-files -z --unmerged").Should().Be(2);

        SetIndexAge(TimeSpan.FromMinutes(5));
        _calls.Clear();
        _module.InTheMiddleOfConflictedMerge().Should().BeTrue();
        _module.InTheMiddleOfConflictedMerge().Should().BeTrue();
        _module.InTheMiddleOfConflictedMerge().Should().BeTrue();
        Count("ls-files -z --unmerged").Should().Be(1);

        File.WriteAllText(file, "resolved\n");
        Git("add", "--", "tracked.txt");
        _module.InTheMiddleOfConflictedMerge().Should().BeFalse();

        SetIndexAge(TimeSpan.FromMinutes(5));
        _calls.Clear();
        _module.InTheMiddleOfConflictedMerge().Should().BeFalse();
        _module.InTheMiddleOfConflictedMerge().Should().BeFalse();
        Count("ls-files -z --unmerged").Should().Be(1);

        // The same size and time stamp are not enough if the file is a different one: the next change is seen.
        Git("merge", "--abort");
        _module.InTheMiddleOfConflictedMerge().Should().BeFalse();
    }

    [AvaloniaTest]
    public async Task InitiateDelayedLoadingOfDetails_should_not_look_up_notes_which_are_not_shown()
    {
        using AppSettingsTestScope settings = new();
        AppSettings.ShowGitNotes.Value = false;
        AppSettings.ShowGitNotesColumn.Value = false;
        CommitDataManager manager = new(() => _module);
        GitRevision single = ReadHead();
        single.Body.Should().Be(single.Subject);
        single.Notes.Should().BeNull();

        manager.InitiateDelayedLoadingOfDetails(single);
        await Task.Delay(TimeSpan.FromMilliseconds(600));

        _calls.Where(call => call.Arguments.Contains("%N", StringComparison.Ordinal)).Should().BeEmpty();
        single.Notes.Should().BeNull();

        AppSettings.ShowGitNotes.Value = true;
        manager.InitiateDelayedLoadingOfDetails(single);
        using CancellationTokenSource timeout = new(TimeSpan.FromSeconds(20));
        while (single.Notes is null)
        {
            await Task.Delay(50, timeout.Token);
        }

        single.Notes.Should().BeEmpty();
        _calls.Count(call => call.Arguments.Contains("%N", StringComparison.Ordinal)).Should().Be(1);
    }

    [AvaloniaTest]
    public void GetSubmodule_should_share_the_module_only_for_the_repository_itself()
    {
        _module.GetSubmodule(_directory).Should().BeSameAs(_module);
        _module.GetSubmodule(".").Should().BeSameAs(_module);

        IGitModule other = _module.GetSubmodule("nested");
        other.Should().NotBeSameAs(_module);
        Path.TrimEndingDirectorySeparator(other.WorkingDir).Should().Be(Path.Combine(Path.TrimEndingDirectorySeparator(_module.WorkingDir), "nested"));
    }

    private GitRevision ReadHead()
        => new RevisionReader(_module, allBodies: true).GetRevision("HEAD", hasNotes: false, throwOnError: true, CancellationToken.None)!;

    private int Count(string arguments)
        => _calls.Count(call => call.Arguments == arguments);

    private void SetConfigAge(TimeSpan age)
        => File.SetLastWriteTimeUtc(Path.Combine(_directory, ".git", "config"), DateTime.UtcNow - age);

    private void SetIndexAge(TimeSpan age)
        => File.SetLastWriteTimeUtc(Path.Combine(_directory, ".git", "index"), DateTime.UtcNow - age);

    private void Git(params string[] arguments)
    {
        GitArgumentBuilder builder = new(arguments[0]);
        foreach (string argument in arguments.Skip(1))
        {
            builder.Add(argument.Contains(' ') ? $"\"{argument}\"" : argument);
        }

        _plainProvider.GetExecutor(_directory).GitExecutable.GetOutput(builder);
    }
}
