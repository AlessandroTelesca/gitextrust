using System.ComponentModel.Design;
using System.IO.Abstractions;
using Avalonia.Headless.NUnit;
using Avalonia.Threading;
using CommonTestUtils;
using GitCommands;
using GitCommands.Git;
using GitCommands.Settings;
using GitCommands.UserRepositoryHistory;
using GitExtensions.Extensibility;
using GitExtensions.Extensibility.Git;
using GitExtUtils;
using GitUI;
using GitUI.Editor;
using GitUI.UserControls;
using GitUIPluginInterfaces;
using Microsoft.VisualStudio.Threading;
using NSubstitute;
using ResourceManager;
using WinFormsShims = GitExtensions.Shims.WinForms;

namespace GitExtensionsTests;

/// <summary>
///  Drives line and hunk staging through the real FileViewer -> PatchManager -> "git apply --cached --index" path
///  against a real temporary repository on Linux, and asserts on git's own output.
/// </summary>
[TestFixture]
[NonParallelizable]
public sealed class LinuxLineStagingTests
{
    private GitUICommands _commands = null!;
    private GitModule _module = null!;
    private ServiceContainer _serviceContainer = null!;
    private IGitUICommandsSource _source = null!;
    private string _workingDirectory = null!;
    private AppSettingsTestScope _settings = null!;
    private WinFormsShims.IMessageBoxHost? _originalMessageBoxHost;
    private List<string> _messages = null!;

    [SetUp]
    public void SetUp()
    {
        AvaloniaSynchronizationContext.InstallIfNeeded();
        ThreadHelper.JoinableTaskContext = new JoinableTaskContext();
        _settings = new AppSettingsTestScope();
        _messages = [];
        try
        {
            _originalMessageBoxHost = WinFormsShims.ShimHost.MessageBoxHost;
        }
        catch (InvalidOperationException)
        {
            _originalMessageBoxHost = null;
        }

        WinFormsShims.IMessageBoxHost messageBoxHost = Substitute.For<WinFormsShims.IMessageBoxHost>();
        messageBoxHost.Show(
                Arg.Any<WinFormsShims.IWin32Window?>(), Arg.Any<string?>(), Arg.Any<string?>(),
                Arg.Any<WinFormsShims.MessageBoxButtons>(), Arg.Any<WinFormsShims.MessageBoxIcon>(), Arg.Any<WinFormsShims.MessageBoxDefaultButton>())
            .Returns(call =>
            {
                _messages.Add(call.ArgAt<string?>(1) ?? string.Empty);
                return WinFormsShims.DialogResult.OK;
            });
        WinFormsShims.ShimHost.MessageBoxHost = messageBoxHost;
        AppSettings.DiffDisplayAppearance.Value = DiffDisplayAppearance.Patch;

        _serviceContainer = new ServiceContainer();
        GitExtUtils.ServiceContainerRegistry.RegisterServices(_serviceContainer);
        System.IO.Abstractions.FileSystem fileSystem = new();
        GitDirectoryResolver gitDirectoryResolver = new(fileSystem);
        RepositoryDescriptionProvider repositoryDescriptionProvider = new(gitDirectoryResolver);
        _serviceContainer.AddService<IFileSystem>(fileSystem);
        _serviceContainer.AddService<IGitDirectoryResolver>(gitDirectoryResolver);
        _serviceContainer.AddService<IRepositoryDescriptionProvider>(repositoryDescriptionProvider);
        _serviceContainer.AddService<IAppTitleGenerator>(new AppTitleGenerator(repositoryDescriptionProvider));
        _serviceContainer.AddService<ILinkFactory>(new LinkFactory());
        GitCommands.ServiceContainerRegistry.RegisterServices(_serviceContainer);
        GitUI.ServiceContainerRegistry.RegisterServices(_serviceContainer);

        _workingDirectory = Path.Combine(Path.GetTempPath(), $"GitExtensions.LineStaging-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_workingDirectory);
        _module = new GitModule(_serviceContainer.GetRequiredService<IGitExecutorProvider>(), _workingDirectory);
        _module.GitExecutable.RunCommand(new GitArgumentBuilder("init") { "--quiet" }).Should().BeTrue();
        _module.SetSetting("user.name", "Avalonia Test");
        _module.SetSetting("user.email", "avalonia@example.com");
        _module.SetSetting("core.autocrlf", "false");
        _module.SetSetting("core.safecrlf", "false");

        _commands = new GitUICommands(_serviceContainer, _module);
        _source = Substitute.For<IGitUICommandsSource>();
        _source.UICommands.Returns(_commands);
    }

    [TearDown]
    public void TearDown()
    {
        if (_originalMessageBoxHost is not null)
        {
            WinFormsShims.ShimHost.MessageBoxHost = _originalMessageBoxHost;
        }

        _serviceContainer.Dispose();
        _settings.Dispose();
        TestDirectory.Delete(_workingDirectory);
    }

    [AvaloniaTest]
    public async Task Selected_lines_of_a_modified_file_should_stage_unstage_and_reset_in_the_real_repository()
    {
        CommitFile("lines.txt", "one\ntwo\nthree\nfour\n");
        ObjectId head = _module.GetCurrentCheckout();
        File.WriteAllText(PathOf("lines.txt"), "ONE\ntwo\nTHREE\nfour\n");
        using FileViewer viewer = CreateViewer();

        // Stage only the first change.
        await viewer.ViewChangesAsync(WorkTreeItem("lines.txt", head), CancellationToken.None);
        viewer.SupportLinePatching.Should().BeTrue();
        SelectBlock(viewer, "-one", "+ONE");
        Stage(viewer, true);

        ChangedLines(Git("diff", "--cached")).Should().Equal("-one", "+ONE");
        ChangedLines(Git("diff")).Should().Equal("-three", "+THREE");
        Git("show", ":lines.txt").Should().Be("ONE\ntwo\nthree\nfour\n");
        File.ReadAllText(PathOf("lines.txt")).Should().Be("ONE\ntwo\nTHREE\nfour\n");

        // Unstage them again.
        await viewer.ViewChangesAsync(IndexItem("lines.txt", head), CancellationToken.None);
        SelectBlock(viewer, "-one", "+ONE");
        Stage(viewer, false);

        Git("diff", "--cached").Should().BeEmpty();
        ChangedLines(Git("diff")).Should().Equal("-one", "+ONE", "-three", "+THREE");
        File.ReadAllText(PathOf("lines.txt")).Should().Be("ONE\ntwo\nTHREE\nfour\n");

        // Reset (discard) only the selected unstaged change in the worktree.
        await viewer.ViewChangesAsync(WorkTreeItem("lines.txt", head), CancellationToken.None);
        SelectBlock(viewer, "-three", "+THREE");
        ResetSelectionConfirmingWith(viewer, "Yes");

        File.ReadAllText(PathOf("lines.txt")).Should().Be("ONE\ntwo\nthree\nfour\n");
        ChangedLines(Git("diff")).Should().Equal("-one", "+ONE");
        Git("diff", "--cached").Should().BeEmpty();
    }

    [AvaloniaTest]
    public async Task Declining_the_reset_confirmation_should_leave_the_worktree_untouched()
    {
        CommitFile("decline.txt", "one\ntwo\n");
        ObjectId head = _module.GetCurrentCheckout();
        File.WriteAllText(PathOf("decline.txt"), "ONE\ntwo\n");
        using FileViewer viewer = CreateViewer();

        await viewer.ViewChangesAsync(WorkTreeItem("decline.txt", head), CancellationToken.None);
        SelectBlock(viewer, "-one", "+ONE");
        ResetSelectionConfirmingWith(viewer, "No");

        File.ReadAllText(PathOf("decline.txt")).Should().Be("ONE\ntwo\n");
    }

    [AvaloniaTest]
    public async Task A_whole_hunk_should_stage_and_unstage_without_touching_the_other_hunks()
    {
        string original = string.Concat(Enumerable.Range(1, 30).Select(i => $"line{i:00}\n"));
        CommitFile("hunks.txt", original);
        ObjectId head = _module.GetCurrentCheckout();
        string changed = original.Replace("line02\n", "LINE02\nextra after 02\n", StringComparison.Ordinal)
            .Replace("line28\n", "LINE28\n", StringComparison.Ordinal);
        File.WriteAllText(PathOf("hunks.txt"), changed);
        using FileViewer viewer = CreateViewer();

        await viewer.ViewChangesAsync(WorkTreeItem("hunks.txt", head), CancellationToken.None);
        viewer.GetText().Split('\n').Count(line => line.StartsWith("@@", StringComparison.Ordinal)).Should().Be(2);
        SelectBlock(viewer, "-line02", "+extra after 02");
        Stage(viewer, true);

        Git("diff", "--cached").Split('\n').Count(line => line.StartsWith("@@", StringComparison.Ordinal)).Should().Be(1);
        ChangedLines(Git("diff", "--cached")).Should().Equal("-line02", "+LINE02", "+extra after 02");
        ChangedLines(Git("diff")).Should().Equal("-line28", "+LINE28");

        await viewer.ViewChangesAsync(IndexItem("hunks.txt", head), CancellationToken.None);
        SelectBlock(viewer, "-line02", "+extra after 02");
        Stage(viewer, false);

        Git("diff", "--cached").Should().BeEmpty();
        File.ReadAllText(PathOf("hunks.txt")).Should().Be(changed);
        ChangedLines(Git("diff")).Should().Equal("-line02", "+LINE02", "+extra after 02", "-line28", "+LINE28");
    }

    [AvaloniaTest]
    public async Task A_subset_of_the_lines_of_a_new_untracked_file_should_be_staged()
    {
        CommitFile("existing.txt", "seed\n");
        ObjectId head = _module.GetCurrentCheckout();
        File.WriteAllText(PathOf("fresh.txt"), "alpha\nbeta\ngamma\ndelta\n");
        GitItemStatus status = new("fresh.txt") { IsNew = true, IsTracked = false, Staged = StagedStatus.WorkTree };
        FileStatusItem item = new(
            new GitRevision(ObjectId.IndexId) { ParentIds = [head] },
            new GitRevision(ObjectId.WorkTreeId) { ParentIds = [ObjectId.IndexId] },
            status);
        using FileViewer viewer = CreateViewer();

        await viewer.ViewChangesAsync(item, CancellationToken.None);
        viewer.SupportLinePatching.Should().BeTrue();

        // A new file is shown as its raw content, without diff markers.
        string text = viewer.GetText();
        int start = text.IndexOf("beta", StringComparison.Ordinal);
        start.Should().BeGreaterThanOrEqualTo(0, text);
        viewer.TextEditor.Select(start, "beta\ngamma".Length);
        Stage(viewer, true);

        Git("show", ":fresh.txt").Should().Be("beta\ngamma\n");
        Git("status", "--porcelain", "--", "fresh.txt").Should().StartWith("AM fresh.txt");
        File.ReadAllText(PathOf("fresh.txt")).Should().Be("alpha\nbeta\ngamma\ndelta\n");

        // Unstage one of the staged lines of the now intent-to-add/new file.
        FileStatusItem indexItem = new(
            new GitRevision(head),
            new GitRevision(ObjectId.IndexId) { ParentIds = [head] },
            new GitItemStatus("fresh.txt") { IsNew = true, IsTracked = true, Staged = StagedStatus.Index });
        await viewer.ViewChangesAsync(indexItem, CancellationToken.None);
        viewer.TextEditor.Select(viewer.GetText().IndexOf("beta", StringComparison.Ordinal), "beta".Length);
        Stage(viewer, false);

        Git("show", ":fresh.txt").Should().Be("gamma\n");
        File.ReadAllText(PathOf("fresh.txt")).Should().Be("alpha\nbeta\ngamma\ndelta\n");
    }

    [AvaloniaTest]
    public async Task Selected_lines_of_a_new_untracked_file_should_reset_in_the_worktree_only()
    {
        CommitFile("existing.txt", "seed\n");
        ObjectId head = _module.GetCurrentCheckout();
        File.WriteAllText(PathOf("fresh.txt"), "alpha\nbeta\ngamma\ndelta\n");
        FileStatusItem item = new(
            new GitRevision(ObjectId.IndexId) { ParentIds = [head] },
            new GitRevision(ObjectId.WorkTreeId) { ParentIds = [ObjectId.IndexId] },
            new GitItemStatus("fresh.txt") { IsNew = true, IsTracked = false, Staged = StagedStatus.WorkTree });
        using FileViewer viewer = CreateViewer();

        await viewer.ViewChangesAsync(item, CancellationToken.None);
        string text = viewer.GetText();
        viewer.TextEditor.Select(text.IndexOf("beta", StringComparison.Ordinal), "beta\ngamma".Length);
        ResetSelectionConfirmingWith(viewer, "Yes");

        _messages.Should().BeEmpty();
        File.ReadAllText(PathOf("fresh.txt")).Should().Be("alpha\ndelta\n");
        Git("diff", "--cached").Should().BeEmpty();
    }

    [AvaloniaTest]
    public async Task The_last_line_of_a_file_without_a_trailing_newline_should_stage_and_unstage()
    {
        CommitFile("nonl.txt", "a\nb\nc");
        ObjectId head = _module.GetCurrentCheckout();
        File.WriteAllText(PathOf("nonl.txt"), "a\nb\nC");
        using FileViewer viewer = CreateViewer();

        await viewer.ViewChangesAsync(WorkTreeItem("nonl.txt", head), CancellationToken.None);
        SelectBlock(viewer, "-c", "+C");
        Stage(viewer, true);

        string cached = Git("diff", "--cached");
        ChangedLines(cached).Should().Contain("-c").And.Contain("+C");
        cached.Should().Contain("\\ No newline at end of file");
        Git("show", ":nonl.txt").Should().Be("a\nb\nC");
        Git("diff").Should().BeEmpty();

        await viewer.ViewChangesAsync(IndexItem("nonl.txt", head), CancellationToken.None);
        SelectBlock(viewer, "-c", "+C");
        Stage(viewer, false);

        Git("diff", "--cached").Should().BeEmpty();
        Git("show", ":nonl.txt").Should().Be("a\nb\nc");
        File.ReadAllText(PathOf("nonl.txt")).Should().Be("a\nb\nC");
        ChangedLines(Git("diff")).Should().Contain("-c").And.Contain("+C");
    }

    [AvaloniaTest]
    public async Task Appending_lines_ending_without_newline_should_stage_only_the_selected_line_with_its_newline()
    {
        CommitFile("append.txt", "a\nb\n");
        ObjectId head = _module.GetCurrentCheckout();
        File.WriteAllText(PathOf("append.txt"), "a\nb\nc\nd");
        using FileViewer viewer = CreateViewer();

        await viewer.ViewChangesAsync(WorkTreeItem("append.txt", head), CancellationToken.None);
        SelectBlock(viewer, "+c", "+c");
        Stage(viewer, true);

        Git("show", ":append.txt").Should().Be("a\nb\nc\n");
        File.ReadAllText(PathOf("append.txt")).Should().Be("a\nb\nc\nd");
    }

    private void Stage(FileViewer viewer, bool stage)
    {
        viewer.StageSelectedLines(stage);
        _messages.Should().BeEmpty("applying the selected lines must not report an error");
    }

    private static void SelectBlock(FileViewer viewer, string firstLine, string lastLine)
    {
        string text = viewer.GetText();
        int start = text.IndexOf("\n" + firstLine + "\n", StringComparison.Ordinal);
        start.Should().BeGreaterThanOrEqualTo(0, $"the patch view should contain '{firstLine}':\n{text}");
        start++;
        int lastStart = text.IndexOf("\n" + lastLine, start - 1, StringComparison.Ordinal);
        lastStart.Should().BeGreaterThanOrEqualTo(0, $"the patch view should contain '{lastLine}':\n{text}");
        lastStart++;
        viewer.TextEditor.Select(start, lastStart + lastLine.Length - start);
    }

    private static void ResetSelectionConfirmingWith(FileViewer viewer, string button)
    {
        using UpstreamTaskDialogObserver dialogs = new(dialog => UpstreamTaskDialogObserver.Click(dialog, button));
        viewer.ResetNoncommittedSelectedLines();
        dialogs.Failure.Should().BeNull();
        dialogs.Count.Should().Be(1);
    }

    private static string[] ChangedLines(string diff)
        => [.. diff.Replace("\r\n", "\n", StringComparison.Ordinal).Split('\n')
            .SkipWhile(line => !line.StartsWith("@@", StringComparison.Ordinal))
            .Where(line => (line.Length > 0 && line[0] is '+' or '-') || line.StartsWith('\\'))];

    private string Git(params string[] args)
    {
        GitArgumentBuilder builder = new(args[0]);
        foreach (string arg in args.Skip(1))
        {
            builder.Add(arg);
        }

        return _module.GitExecutable.GetOutput(builder);
    }

    private void CommitFile(string name, string content)
    {
        File.WriteAllText(PathOf(name), content);
        _module.GitExecutable.RunCommand(new GitArgumentBuilder("add") { "--", name }).Should().BeTrue();
        _module.GitExecutable.RunCommand(new GitArgumentBuilder("commit") { "--quiet", "-m", $"add {name}" }).Should().BeTrue();
    }

    private string PathOf(string name) => Path.Combine(_workingDirectory, name);

    private FileStatusItem WorkTreeItem(string name, ObjectId head) => new(
        new GitRevision(ObjectId.IndexId) { ParentIds = [head] },
        new GitRevision(ObjectId.WorkTreeId) { ParentIds = [ObjectId.IndexId] },
        new GitItemStatus(name) { IsTracked = true, IsChanged = true, Staged = StagedStatus.WorkTree });

    private FileStatusItem IndexItem(string name, ObjectId head) => new(
        new GitRevision(head),
        new GitRevision(ObjectId.IndexId) { ParentIds = [head] },
        new GitItemStatus(name) { IsTracked = true, IsChanged = true, Staged = StagedStatus.Index });

    private FileViewer CreateViewer() => new() { UICommandsSource = _source };
}
