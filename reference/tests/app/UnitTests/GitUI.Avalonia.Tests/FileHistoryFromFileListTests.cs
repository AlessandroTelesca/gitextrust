using System.ComponentModel.Design;
using System.Diagnostics;
using System.Text;
using System.Text.RegularExpressions;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.NUnit;
using Avalonia.Input;
using Avalonia.Threading;
using Avalonia.VisualTree;
using CommonTestUtils;
using GitCommands;
using GitCommands.Git;
using GitCommands.UserRepositoryHistory;
using GitExtensions.Extensibility;
using GitExtensions.Extensibility.Git;
using GitExtUtils;
using GitUI;
using GitUI.Blame;
using GitUI.CommandsDialogs;
using GitUI.UserControls;
using GitUI.UserControls.RevisionGrid;
using GitUIPluginInterfaces;
using Microsoft.VisualStudio.Threading;
using ResourceManager;

namespace GitExtensionsTests;

/// <summary>
///  Runtime check that "File history" and "Blame" from the right-click menu of a file list open, and show the right
///  content, through the real host wiring (FormBrowse's revision diff list, FormCommit's unstaged list): a real
///  right-click opens the real <c>ItemContextMenu</c>, a real click on the menu item runs the handler that
///  <see cref="GitUICommands.StartFileHistoryDialog"/> serves.
/// </summary>
/// <remarks>
///  The repository (all commits dated and authored explicitly):
///  <code>
///   c1 Alice  add src/app.txt (5 lines)
///   c2 Bob    append 3 lines to src/app.txt
///   c3 Alice  add other.txt                      (unrelated)
///   c4 Alice  change line 2 of src/app.txt
///   c5 Bob    git mv src/app.txt src/renamed.txt (pure rename)
///   c6 Alice  change line 7 of src/renamed.txt
///   c7 Bob    change other.txt                   (unrelated)
///  </code>
///  Upstream follows renames by default (<c>FollowRenamesInFileHistory</c> = true), so the history of
///  <c>src/renamed.txt</c> at c6 is c6, c5, c4, c2, c1 and never c3 or c7.
/// </remarks>
[TestFixture]
[NonParallelizable]
public sealed class FileHistoryFromFileListTests
{
    private const string RenamedPath = "src/renamed.txt";
    private const string OriginalPath = "src/app.txt";

    private AppSettingsTestScope _settingsScope = null!;
    private ServiceContainer _serviceContainer = null!;
    private string _workingDirectory = null!;
    private bool _showArtificial;

    [SetUp]
    public void SetUp()
    {
        AvaloniaSynchronizationContext.InstallIfNeeded();
        ThreadHelper.JoinableTaskContext = new JoinableTaskContext();
        _settingsScope = new AppSettingsTestScope();
        _showArtificial = AppSettings.RevisionGraphShowArtificialCommits;
        AppSettings.RevisionGraphShowArtificialCommits.Value = false;

        _serviceContainer = new ServiceContainer();
        GitExtUtils.ServiceContainerRegistry.RegisterServices(_serviceContainer);
        System.IO.Abstractions.FileSystem fileSystem = new();
        GitDirectoryResolver gitDirectoryResolver = new(fileSystem);
        RepositoryDescriptionProvider repositoryDescriptionProvider = new(gitDirectoryResolver);
        _serviceContainer.AddService<System.IO.Abstractions.IFileSystem>(fileSystem);
        _serviceContainer.AddService<IGitDirectoryResolver>(gitDirectoryResolver);
        _serviceContainer.AddService<IRepositoryDescriptionProvider>(repositoryDescriptionProvider);
        _serviceContainer.AddService<IAppTitleGenerator>(new AppTitleGenerator(repositoryDescriptionProvider));
        _serviceContainer.AddService<ILinkFactory>(new LinkFactory());
        GitCommands.ServiceContainerRegistry.RegisterServices(_serviceContainer);
        GitUI.ServiceContainerRegistry.RegisterServices(_serviceContainer);

        _workingDirectory = Path.Combine(Path.GetTempPath(), $"GitExtensions.Avalonia.Tests-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_workingDirectory);
    }

    [TearDown]
    public void TearDown()
    {
        try
        {
            AppSettings.RevisionGraphShowArtificialCommits.Value = _showArtificial;
            _serviceContainer.Dispose();
            TestDirectory.Delete(_workingDirectory);
        }
        finally
        {
            _settingsScope.Dispose();
        }
    }

    [AvaloniaTest]
    public async Task File_history_from_the_file_list_menu_should_list_exactly_the_commits_touching_the_file_and_follow_the_rename()
    {
        AppSettings.UseBrowseForFileHistory.Value = false;
        AppSettings.FollowRenamesInFileHistory.Value.Should().BeTrue("upstream follows renames by default");
        Repository repo = CreateRenamedFileRepository();
        using FormBrowse form = new(new GitUICommands(_serviceContainer, repo.Module), new BrowseArguments()) { Width = 1200, Height = 850 };
        FormFileHistory? history = null;
        form.Show();
        try
        {
            FileStatusList files = await ShowDiffOfAsync(form, repo.Id["c6"]);

            await OpenFromMenuAsync(form, files, RenamedPath, "tsmiFileHistory");

            history = form.OwnedWindows.OfType<FormFileHistory>().Should().ContainSingle("the menu item opens one file history window").Which;
            history.Title.Should().Contain("File History").And.Contain(RenamedPath);
            history.UICommands.Module.WorkingDir.Should().Be(repo.Module.WorkingDir);
            history.tabControl1.SelectedItem.Should().BeSameAs(history.DiffTab, "File history (not Blame) starts on the Diff tab");

            RevisionGridControl grid = history.RevisionGrid;
            string[] expected = ["c6", "c5", "c4", "c2", "c1"];
            await WaitUntilAsync(() => Subjects(grid).SequenceEqual(expected), () => $"history grid lists [{string.Join(", ", Subjects(grid))}], expected [{string.Join(", ", expected)}]");

            // The expectation itself is git's own: `git log --follow` of the path.
            repo.GitOutput("log", "--follow", "--format=%s", "--", RenamedPath).Split('\n', StringSplitOptions.RemoveEmptyEntries)
                .Should().Equal(expected);

            // The revision the menu was opened from is the selected one, and its Diff tab shows that commit's change.
            await WaitUntilAsync(() => grid.SelectedRevision?.ObjectId == repo.Id["c6"]);
            await WaitUntilAsync(() => history.Diff.TextEditor.Text.Contains("+line 7 changed by alice", StringComparison.Ordinal),
                () => "Diff tab of c6: " + history.Diff.TextEditor.Text);
            history.Diff.TextEditor.Text.Should().Contain("-line 7").And.NotContain("line 2 changed");

            // An older revision lives under the file's earlier name: the Diff tab must follow the rename.
            grid.SetSelectedRevision(repo.Id["c4"]).Should().BeTrue();
            await WaitUntilAsync(() => history.Diff.TextEditor.Text.Contains("+line 2 changed by alice", StringComparison.Ordinal),
                () => "Diff tab of c4: " + history.Diff.TextEditor.Text);
            history.Diff.TextEditor.Text.Should().NotContain("line 7 changed");

            // The View tab shows the file as it was at the selected revision (c4: still src/app.txt, line 7 not yet changed).
            Dispatcher.UIThread.RunJobs();
            Click(history, history.ViewTab, MouseButton.Left);
            await WaitUntilAsync(() => ReferenceEquals(history.tabControl1.SelectedItem, history.ViewTab)
                && history.View.TextEditor.Text.Contains("line 2 changed by alice", StringComparison.Ordinal),
                () => "View tab of c4: " + history.View.TextEditor.Text);
            history.View.TextEditor.Text.Replace("\r\n", "\n").Should().Be(repo.GitOutput("show", repo.Id["c4"] + ":" + OriginalPath));

            // The oldest revision keeps following.
            grid.SetSelectedRevision(repo.Id["c1"]).Should().BeTrue();
            await WaitUntilAsync(() => history.View.TextEditor.Text.Replace("\r\n", "\n") == repo.GitOutput("show", repo.Id["c1"] + ":" + OriginalPath),
                () => "View tab of c1: " + history.View.TextEditor.Text);
        }
        finally
        {
            history?.Close();
            form.Close();
            await DrainAsync();
        }
    }

    [AvaloniaTest]
    public async Task File_history_from_the_file_list_menu_of_an_older_commit_should_use_the_name_the_file_had_there()
    {
        AppSettings.UseBrowseForFileHistory.Value = false;
        Repository repo = CreateRenamedFileRepository();
        using FormBrowse form = new(new GitUICommands(_serviceContainer, repo.Module), new BrowseArguments()) { Width = 1200, Height = 850 };
        FormFileHistory? history = null;
        form.Show();
        try
        {
            FileStatusList files = await ShowDiffOfAsync(form, repo.Id["c4"]);
            await OpenFromMenuAsync(form, files, OriginalPath, "tsmiFileHistory");
            history = form.OwnedWindows.OfType<FormFileHistory>().Should().ContainSingle().Which;
            history.Title.Should().Contain(OriginalPath);

            // Whatever git itself lists for the old path (the rename commit deletes it, so it is part of the list).
            string[] expected = repo.GitOutput("log", "--follow", "--format=%s", "--", OriginalPath)
                .Split('\n', StringSplitOptions.RemoveEmptyEntries);
            expected.Should().Contain(["c4", "c2", "c1"]).And.NotContain(["c3", "c7"]);
            await WaitUntilAsync(() => Subjects(history.RevisionGrid).SequenceEqual(expected),
                () => $"history grid lists [{string.Join(", ", Subjects(history.RevisionGrid))}], expected [{string.Join(", ", expected)}]");
            await WaitUntilAsync(() => history.RevisionGrid.SelectedRevision?.ObjectId == repo.Id["c4"]);
            await WaitUntilAsync(() => history.Diff.TextEditor.Text.Contains("+line 2 changed by alice", StringComparison.Ordinal),
                () => "Diff tab of c4: " + history.Diff.TextEditor.Text);
        }
        finally
        {
            history?.Close();
            form.Close();
            await DrainAsync();
        }
    }

    [AvaloniaTest]
    public async Task File_history_from_the_file_list_menu_without_following_renames_should_stop_at_the_rename()
    {
        AppSettings.UseBrowseForFileHistory.Value = false;
        AppSettings.FollowRenamesInFileHistory.Value = false;
        Repository repo = CreateRenamedFileRepository();
        using FormBrowse form = new(new GitUICommands(_serviceContainer, repo.Module), new BrowseArguments()) { Width = 1200, Height = 850 };
        FormFileHistory? history = null;
        form.Show();
        try
        {
            FileStatusList files = await ShowDiffOfAsync(form, repo.Id["c6"]);
            await OpenFromMenuAsync(form, files, RenamedPath, "tsmiFileHistory");
            history = form.OwnedWindows.OfType<FormFileHistory>().Should().ContainSingle().Which;

            string[] expected = ["c6", "c5"];
            await WaitUntilAsync(() => Subjects(history.RevisionGrid).SequenceEqual(expected),
                () => $"history grid lists [{string.Join(", ", Subjects(history.RevisionGrid))}], expected [{string.Join(", ", expected)}]");
            repo.GitOutput("log", "--format=%s", "--", RenamedPath).Split('\n', StringSplitOptions.RemoveEmptyEntries)
                .Should().Equal(expected);
        }
        finally
        {
            history?.Close();
            form.Close();
            await DrainAsync();
        }
    }

    [AvaloniaTest]
    public async Task File_history_from_the_file_list_menu_should_open_a_browse_window_in_file_history_mode_by_default()
    {
        AppSettings.UseBrowseForFileHistory.Value.Should().BeTrue("upstream opens file history in a Browse window by default");
        Repository repo = CreateRenamedFileRepository();
        using FormBrowse form = new(new GitUICommands(_serviceContainer, repo.Module), new BrowseArguments()) { Width = 1200, Height = 850 };
        FormBrowse? fileHistory = null;
        form.Show();
        try
        {
            FileStatusList files = await ShowDiffOfAsync(form, repo.Id["c6"]);
            await OpenFromMenuAsync(form, files, RenamedPath, "tsmiFileHistory");

            fileHistory = form.OwnedWindows.OfType<FormBrowse>().Should().ContainSingle("the menu item opens one Browse window in file history mode").Which;
            form.OwnedWindows.OfType<FormFileHistory>().Should().BeEmpty();
            string[] expected = ["c6", "c5", "c4", "c2", "c1"];
            await WaitUntilAsync(() => Subjects(fileHistory.RevisionGrid).SequenceEqual(expected),
                () => $"file history Browse grid lists [{string.Join(", ", Subjects(fileHistory.RevisionGrid))}], expected [{string.Join(", ", expected)}]");
            await WaitUntilAsync(() => fileHistory.RevisionGrid.SelectedRevision?.ObjectId == repo.Id["c6"]);
        }
        finally
        {
            fileHistory?.Close();
            form.Close();
            await DrainAsync();
        }
    }

    [AvaloniaTest]
    public async Task Blame_from_the_file_list_menu_should_show_the_file_tree_blame_matching_git_blame()
    {
        AppSettings.UseDiffViewerForBlame.Value.Should().BeFalse("upstream default");
        Repository repo = CreateRenamedFileRepository();
        using FormBrowse form = new(new GitUICommands(_serviceContainer, repo.Module), new BrowseArguments()) { Width = 1200, Height = 850 };
        form.Show();
        try
        {
            FileStatusList files = await ShowDiffOfAsync(form, repo.Id["c6"]);
            await OpenFromMenuAsync(form, files, RenamedPath, "tsmiBlame");

            BlameControl blame = form.fileTree.FindControl<BlameControl>("BlameControl")!;
            await WaitUntilAsync(() => ReferenceEquals(form.CommitInfoTabControl.SelectedItem, form.TreeTabPage)
                && blame.IsVisible
                && blame.GetBlameTestAccessor().Blame is not null);
            await AssertBlameMatchesGitAsync(repo, blame, repo.Id["c6"], RenamedPath);

            // The blame has the whole history in it: both authors, and the commits before the rename.
            GitBlame model = blame.GetBlameTestAccessor().Blame!;
            model.Lines.Select(line => line.Commit.Author).Distinct().Should().BeEquivalentTo("Alice", "Bob");
            model.Lines.Select(line => line.Commit.ObjectId).Distinct()
                .Should().BeEquivalentTo(new[] { "c1", "c2", "c4", "c6" }.Select(name => repo.Id[name]));
        }
        finally
        {
            form.Close();
            await DrainAsync();
        }
    }

    [AvaloniaTest]
    public async Task Blame_from_the_file_list_menu_with_the_diff_viewer_setting_should_show_the_blame_in_the_diff_tab()
    {
        AppSettings.UseDiffViewerForBlame.Value = true;
        Repository repo = CreateRenamedFileRepository();
        using FormBrowse form = new(new GitUICommands(_serviceContainer, repo.Module), new BrowseArguments()) { Width = 1200, Height = 850 };
        form.Show();
        try
        {
            FileStatusList files = await ShowDiffOfAsync(form, repo.Id["c6"]);
            await OpenFromMenuAsync(form, files, RenamedPath, "tsmiBlame");

            BlameControl blame = form.revisionDiff.FindControl<BlameControl>("BlameControl")!;
            await WaitUntilAsync(() => blame.IsVisible && blame.GetBlameTestAccessor().Blame is not null);
            form.CommitInfoTabControl.SelectedItem.Should().BeSameAs(form.DiffTabPage);
            await AssertBlameMatchesGitAsync(repo, blame, repo.Id["c6"], RenamedPath);
        }
        finally
        {
            form.Close();
            await DrainAsync();
        }
    }

    [AvaloniaTest]
    public async Task Blame_from_the_commit_dialog_file_list_menu_should_open_the_file_history_window_on_the_blame_tab()
    {
        AppSettings.UseBrowseForFileHistory.Value = false;
        Repository repo = CreateRenamedFileRepository();

        // An uncommitted edit makes the file appear in the commit dialog's unstaged list. That list has no blame action
        // of its own, so the menu item falls back to the file history window with the Blame tab selected.
        File.AppendAllText(Path.Combine(repo.Module.WorkingDir, "src", "renamed.txt"), "uncommitted tail\n");

        FormCommit form = new(new GitUICommands(_serviceContainer, repo.Module));
        FormFileHistory? history = null;
        form.Show();
        try
        {
            FileStatusList unstaged = form.FindControl<FileStatusList>("Unstaged")!;
            await WaitUntilAsync(() => unstaged.GitItemStatuses.Any(item => item.Name == RenamedPath));

            await OpenFromMenuAsync(form, unstaged, RenamedPath, "tsmiBlame");

            history = form.OwnedWindows.OfType<FormFileHistory>().Should().ContainSingle().Which;
            history.tabControl1.SelectedItem.Should().BeSameAs(history.BlameTab, "Blame opens the Blame tab");
            history.Title.Should().Contain(RenamedPath);

            // The grid lists the same history; the first real revision (c6) is selected because the working tree is artificial.
            string[] expected = ["c6", "c5", "c4", "c2", "c1"];
            await WaitUntilAsync(() => Subjects(history.RevisionGrid).SequenceEqual(expected),
                () => $"history grid lists [{string.Join(", ", Subjects(history.RevisionGrid))}], expected [{string.Join(", ", expected)}]");
            await WaitUntilAsync(() => history.RevisionGrid.SelectedRevision?.ObjectId == repo.Id["c6"]
                && history.Blame.GetBlameTestAccessor().Blame is not null,
                () => "selected " + history.RevisionGrid.SelectedRevision?.Subject);
            await AssertBlameMatchesGitAsync(repo, history.Blame, repo.Id["c6"], RenamedPath);

            // Selecting another revision re-blames the file as it was there, under its earlier name.
            history.RevisionGrid.SetSelectedRevision(repo.Id["c2"]).Should().BeTrue();
            await WaitUntilAsync(() => history.Blame.BlameFile.TextEditor.Text.Replace("\r\n", "\n") == repo.GitOutput("show", repo.Id["c2"] + ":" + OriginalPath),
                () => "Blame text of c2: " + history.Blame.BlameFile.TextEditor.Text);
            await AssertBlameMatchesGitAsync(repo, history.Blame, repo.Id["c2"], OriginalPath);
        }
        finally
        {
            history?.Close();
            form.Close();
            await form.WaitForClosePersistenceAsync();
            await DrainAsync();
        }
    }

    [AvaloniaTest]
    public async Task Blame_of_a_large_file_from_the_file_list_menu_should_load_in_a_sane_time()
    {
        const int lineCount = 5000;
        GitModule module = CreateRepository();
        Repository repo = new(module, _workingDirectory);
        DateTimeOffset start = new(2021, 3, 1, 12, 0, 0, TimeSpan.Zero);
        StringBuilder text = new();
        for (int index = 1; index <= lineCount; index++)
        {
            text.Append("line ").Append(index).Append(" of the large file\n");
        }

        string path = Path.Combine(_workingDirectory, "large.txt");
        File.WriteAllText(path, text.ToString());
        repo.Commit("big1", "Alice", start, "add", "large.txt");

        // Bob edits ten lines out of every twenty in the second commit.
        string[] lines = File.ReadAllLines(path);
        for (int index = 0; index < lines.Length; index += 20)
        {
            for (int offset = 0; offset < 10 && index + offset < lines.Length; offset++)
            {
                lines[index + offset] += " (edited)";
            }
        }

        File.WriteAllText(path, string.Join('\n', lines) + "\n");
        repo.Commit("big2", "Bob", start.AddDays(1), "edit", "large.txt");

        using FormBrowse form = new(new GitUICommands(_serviceContainer, module), new BrowseArguments()) { Width = 1200, Height = 850 };
        form.Show();
        try
        {
            FileStatusList files = await ShowDiffOfAsync(form, repo.Id["big2"]);
            Stopwatch stopwatch = Stopwatch.StartNew();
            await OpenFromMenuAsync(form, files, "large.txt", "tsmiBlame");
            BlameControl blame = form.fileTree.FindControl<BlameControl>("BlameControl")!;
            await WaitUntilAsync(() => blame.GetBlameTestAccessor().Blame?.Lines.Count == lineCount
                && blame.BlameFile.TextEditor.Document.LineCount > lineCount);
            stopwatch.Stop();
            await TestContext.Out.WriteLineAsync($"Blame of {lineCount} lines shown {stopwatch.Elapsed.TotalMilliseconds:F0} ms after the menu click.");
            stopwatch.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(10));
            await AssertBlameMatchesGitAsync(repo, blame, repo.Id["big2"], "large.txt");
        }
        finally
        {
            form.Close();
            await DrainAsync();
        }
    }

    private static async Task AssertBlameMatchesGitAsync(Repository repo, BlameControl blame, ObjectId revision, string path)
    {
        List<PorcelainLine> expected = repo.PorcelainBlame(revision.ToString(), path);
        expected.Should().NotBeEmpty();
        string expectedText = string.Concat(expected.Select(line => line.Text + "\n"));
        await WaitUntilAsync(() => blame.BlameFile.TextEditor.Text.Replace("\r\n", "\n") == expectedText
                && blame.GetBlameTestAccessor().Blame?.Lines.Count == expected.Count,
            () => $"blame text: <{blame.BlameFile.TextEditor.Text}>");

        GitBlame model = blame.GetBlameTestAccessor().Blame!;
        for (int index = 0; index < expected.Count; index++)
        {
            GitBlameLine actual = model.Lines[index];
            string reason = $"line {index + 1} ({expected[index].Text})";
            actual.Commit.ObjectId.ToString().Should().Be(expected[index].Sha, reason);
            actual.Commit.Author.Should().Be(expected[index].Author, reason);
            actual.Text.Should().Be(expected[index].Text, reason);
            actual.FinalLineNumber.Should().Be(index + 1, reason);
        }

        // The author gutter beside the text names the author at the first line of each run and leaves the rest blank.
        string[] gutter = blame.BlameAuthor.TextEditor.Text.Replace("\r\n", "\n").Split('\n');
        gutter.Length.Should().BeGreaterThanOrEqualTo(expected.Count);
        for (int index = 0; index < expected.Count; index++)
        {
            bool runStart = index == 0 || expected[index].Sha != expected[index - 1].Sha;
            if (runStart)
            {
                gutter[index].Should().Contain(expected[index].Author, $"gutter line {index + 1} starts a run of {expected[index].Sha[..7]}");
            }
            else
            {
                gutter[index].Trim().Should().BeEmpty($"gutter line {index + 1} continues the run of {expected[index].Sha[..7]}");
            }
        }
    }

    private static IReadOnlyList<string> Subjects(RevisionGridControl grid)
        => grid._gridView.ItemsSource?.OfType<GitRevision>().Select(revision => revision.Subject).ToList() ?? [];

    /// <summary>Selects <paramref name="id"/> in the grid, shows the Diff tab and waits for its file list.</summary>
    private static async Task<FileStatusList> ShowDiffOfAsync(FormBrowse form, ObjectId id)
    {
        await WaitUntilAsync(() => form.RevisionGrid.SetSelectedRevision(id));
        form.CommitInfoTabControl.SelectedItem = form.DiffTabPage;
        await WaitUntilAsync(() => form.revisionDiff.DisplayedRevision?.ObjectId == id && form.fileStatusList.GitItemStatuses.Any());
        return form.fileStatusList;
    }

    /// <summary>
    ///  The user's route: right-click the file's row in <paramref name="files"/> (which opens the real context menu and runs
    ///  its Opening handler), then left-click the menu item.
    /// </summary>
    private static async Task OpenFromMenuAsync(TopLevel host, FileStatusList files, string path, string menuItemName)
    {
        ContextMenu menu = files.FindControl<ContextMenu>("ItemContextMenu")!;
        string lastState = string.Empty;

        // Right after the window is shown or the list reloads, the row can still be moving or the window not yet
        // active; the press then lands before the list is ready and the menu stays closed. The user would just click
        // again, so do the same once the dispatcher has settled, and say what the state was if it still fails.
        for (int attempt = 1; attempt <= 3 && !menu.IsOpen; attempt++)
        {
            if (host is Window window && !window.IsActive)
            {
                window.Activate();
            }

            await DrainAsync();
            Control row = await FindRowAsync(host, files, path);
            host.UpdateLayout();
            Point point = row.TranslatePoint(new Point(row.Bounds.Width / 2, row.Bounds.Height / 2), host)
                ?? throw new AssertionException("The row must be attached.");
            host.MouseMove(point);
            host.MouseDown(point, MouseButton.Right);
            host.MouseUp(point, MouseButton.Right);
            Dispatcher.UIThread.RunJobs();
            for (int wait = 0; wait < 50 && !menu.IsOpen; wait++)
            {
                await Task.Delay(10);
                Dispatcher.UIThread.RunJobs();
            }

            lastState = $"attempt {attempt}: menu.IsOpen={menu.IsOpen}, row.IsSelected={(row as ListBoxItem)?.IsSelected ?? (row as TreeViewItem)?.IsSelected}, "
                + $"statusOnly={files.SelectedFileStatusItem?.Item.IsStatusOnly}, selected={files.SelectedFileStatusItem?.Item.Name}, "
                + $"hit={host.InputHitTest(point)?.GetType().Name}, windowActive={(host as Window)?.IsActive}, row={row.Bounds}";
            if (!menu.IsOpen)
            {
                await TestContext.Progress.WriteLineAsync($"Right-click did not open the file list menu ({lastState}); retrying.");
            }
        }

        menu.IsOpen.Should().BeTrue($"the real right-button route must open the file list's menu ({lastState})");
        MenuItem item = files.FindControl<MenuItem>(menuItemName)!;
        item.IsVisible.Should().BeTrue();
        item.IsEnabled.Should().BeTrue($"{menuItemName} must be available for the tracked file {path}");
        TopLevel popup = TopLevel.GetTopLevel(item) ?? throw new AssertionException("The menu item must be attached to a popup.");
        popup.UpdateLayout();
        Point itemPoint = item.TranslatePoint(new Point(item.Bounds.Width / 2, item.Bounds.Height / 2), popup)
            ?? throw new AssertionException("The menu item must be attached.");
        popup.MouseMove(itemPoint);
        popup.MouseDown(itemPoint, MouseButton.Left);
        popup.MouseUp(itemPoint, MouseButton.Left);
        Dispatcher.UIThread.RunJobs();
    }

    private static async Task<Control> FindRowAsync(TopLevel host, FileStatusList files, string path)
    {
        Control? row = null;
        await WaitUntilAsync(() =>
        {
            host.UpdateLayout();
            row = files.GetVisualDescendants().OfType<Control>().FirstOrDefault(control =>
                (control is ListBoxItem or TreeViewItem)
                && control.IsEffectivelyVisible && control.Bounds.Height > 0
                && control.DataContext switch
                {
                    FileStatusItem file => file.Item.Name == path,
                    DiffTreeNode node => node.Item?.Item.Name == path,
                    _ => false,
                });
            return row is not null;
        }, () => $"no visible row for {path} in the file list");
        return row!;
    }

    private static async Task DrainAsync()
    {
        Dispatcher.UIThread.RunJobs();
        using CancellationTokenSource cancellation = new(TimeSpan.FromSeconds(10));
        await ThreadHelper.JoinPendingOperationsAsync(cancellation.Token);
        Dispatcher.UIThread.RunJobs();
    }

    private static async Task WaitUntilAsync(Func<bool> condition, Func<string>? timeoutReason = null)
    {
        Stopwatch stopwatch = Stopwatch.StartNew();
        while (!condition() && stopwatch.Elapsed < TimeSpan.FromSeconds(20))
        {
            Dispatcher.UIThread.RunJobs();
            await Task.Delay(10);
        }

        condition().Should().BeTrue(timeoutReason?.Invoke() ?? "the condition should become true before the timeout");
    }

    private static void Click(TopLevel topLevel, Control control, MouseButton button)
    {
        topLevel.UpdateLayout();
        Point point = control.TranslatePoint(new Point(control.Bounds.Width / 2, control.Bounds.Height / 2), topLevel)
            ?? throw new InvalidOperationException("The control position was not available.");
        topLevel.MouseDown(point, button);
        topLevel.MouseUp(point, button);
    }

    private GitModule CreateRepository()
    {
        GitModule module = new(_serviceContainer.GetRequiredService<IGitExecutorProvider>(), _workingDirectory);
        RunGit(_workingDirectory, null, "init", "--quiet", "-b", "main");
        RunGit(_workingDirectory, null, "config", "commit.gpgsign", "false");
        RunGit(_workingDirectory, null, "config", "core.autocrlf", "false");
        return module;
    }

    private Repository CreateRenamedFileRepository()
    {
        GitModule module = CreateRepository();
        Repository repo = new(module, _workingDirectory);
        DateTimeOffset day = new(2021, 1, 1, 12, 0, 0, TimeSpan.Zero);
        string app = Path.Combine(_workingDirectory, "src", "app.txt");
        string renamed = Path.Combine(_workingDirectory, "src", "renamed.txt");
        string other = Path.Combine(_workingDirectory, "other.txt");
        Directory.CreateDirectory(Path.GetDirectoryName(app)!);

        File.WriteAllText(app, "line 1\nline 2\nline 3\nline 4\nline 5\n");
        repo.Commit("c1", "Alice", day, "add", OriginalPath);

        File.AppendAllText(app, "line 6\nline 7\nline 8\n");
        repo.Commit("c2", "Bob", day.AddDays(1), "append", OriginalPath);

        File.WriteAllText(other, "unrelated one\n");
        repo.Commit("c3", "Alice", day.AddDays(2), "add", "other.txt");

        File.WriteAllText(app, "line 1\nline 2 changed by alice\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8\n");
        repo.Commit("c4", "Alice", day.AddDays(3), "edit", OriginalPath);

        repo.Commit("c5", "Bob", day.AddDays(4), "mv", OriginalPath, RenamedPath);
        File.Exists(renamed).Should().BeTrue();

        File.WriteAllText(renamed, "line 1\nline 2 changed by alice\nline 3\nline 4\nline 5\nline 6\nline 7 changed by alice\nline 8\n");
        repo.Commit("c6", "Alice", day.AddDays(5), "edit", RenamedPath);

        File.WriteAllText(other, "unrelated two\n");
        repo.Commit("c7", "Bob", day.AddDays(6), "edit", "other.txt");
        return repo;
    }

    private static string RunGit(string workingDirectory, IReadOnlyDictionary<string, string>? environment, params string[] arguments)
    {
        ProcessStartInfo start = new("git")
        {
            WorkingDirectory = workingDirectory,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            StandardOutputEncoding = Encoding.UTF8,
        };
        foreach (string argument in arguments)
        {
            start.ArgumentList.Add(argument);
        }

        if (environment is not null)
        {
            foreach ((string name, string value) in environment)
            {
                start.Environment[name] = value;
            }
        }

        using Process process = Process.Start(start)!;
        StringBuilder error = new();
        process.ErrorDataReceived += (_, args) => error.AppendLine(args.Data);
        process.BeginErrorReadLine();
        string output = process.StandardOutput.ReadToEnd();
        process.WaitForExit();
        process.ExitCode.Should().Be(0, $"git {string.Join(' ', arguments)}: {error}");
        return output;
    }

    private readonly record struct PorcelainLine(string Sha, string Author, string Text);

    private sealed class Repository(GitModule module, string workingDirectory)
    {
        public GitModule Module { get; } = module;

        /// <summary>Commit ids by the short name used in the test (c1..c7), which is also the commit's subject.</summary>
        public Dictionary<string, ObjectId> Id { get; } = [];

        public string GitOutput(params string[] arguments) => RunGit(workingDirectory, null, arguments);

        /// <summary>Stages <paramref name="paths"/> (or renames when the action is "mv") and commits as <paramref name="author"/>.</summary>
        public void Commit(string name, string author, DateTimeOffset when, string action, params string[] paths)
        {
            if (action == "mv")
            {
                RunGit(workingDirectory, null, "mv", paths[0], paths[1]);
            }
            else
            {
                RunGit(workingDirectory, null, ["add", "--", .. paths]);
            }

            string date = when.ToString("yyyy-MM-ddTHH:mm:sszzz");
            Dictionary<string, string> environment = new()
            {
                ["GIT_AUTHOR_NAME"] = author,
                ["GIT_AUTHOR_EMAIL"] = author.ToLowerInvariant() + "@example.com",
                ["GIT_AUTHOR_DATE"] = date,
                ["GIT_COMMITTER_NAME"] = author,
                ["GIT_COMMITTER_EMAIL"] = author.ToLowerInvariant() + "@example.com",
                ["GIT_COMMITTER_DATE"] = date,
            };
            RunGit(workingDirectory, environment, "commit", "--quiet", "-m", name);
            Id[name] = ObjectId.Parse(RunGit(workingDirectory, null, "rev-parse", "HEAD").Trim());
        }

        /// <summary>The expected blame, from <c>git blame --porcelain</c> itself.</summary>
        public List<PorcelainLine> PorcelainBlame(string revision, string path)
        {
            string output = RunGit(workingDirectory, null, "blame", "--porcelain", revision, "--", path);
            Dictionary<string, string> authors = [];
            List<PorcelainLine> lines = [];
            string? sha = null;
            foreach (string line in output.Split('\n'))
            {
                if (line.StartsWith('\t'))
                {
                    lines.Add(new PorcelainLine(sha!, authors[sha!], line[1..]));
                }
                else if (Regex.IsMatch(line, "^[0-9a-f]{40} \\d+ \\d+"))
                {
                    sha = line[..40];
                }
                else if (line.StartsWith("author ", StringComparison.Ordinal))
                {
                    authors[sha!] = line["author ".Length..];
                }
            }

            return lines;
        }
    }
}
