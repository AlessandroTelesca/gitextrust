using System.ComponentModel.Design;
using System.Diagnostics;
using System.Reflection;
using Avalonia.Controls;
using Avalonia.Headless.NUnit;
using Avalonia.Threading;
using GitCommands;
using GitCommands.Git;
using GitCommands.Settings;
using GitCommands.UserRepositoryHistory;
using GitExtensions.Extensibility;
using GitExtensions.Extensibility.Git;
using GitExtUtils;
using GitUI;
using GitUI.CommandsDialogs;
using GitUI.CommandsDialogs.BrowseDialog;
using GitUIPluginInterfaces;
using ResourceManager;

namespace GitExtensionsTests;

/// <summary>
///  The Diff and File tree pages of the browse window are created when they are first needed, not while the window is built.
/// </summary>
[TestFixture]
[NonParallelizable]
public sealed class FormBrowseLazyTabsTests
{
    private AppSettingsTestScope _settingsScope = null!;
    private ServiceContainer _services = null!;
    private string _directory = null!;

    [SetUp]
    public void SetUp()
    {
        Avalonia.Threading.AvaloniaSynchronizationContext.InstallIfNeeded();
        ThreadHelper.JoinableTaskContext = new Microsoft.VisualStudio.Threading.JoinableTaskContext();
        _settingsScope = new AppSettingsTestScope();
        AppSettings.ShowSplitViewLayout.Value = true;
        AppSettings.CommitInfoPosition.Value = CommitInfoPosition.BelowList;

        _services = new ServiceContainer();
        GitExtUtils.ServiceContainerRegistry.RegisterServices(_services);
        System.IO.Abstractions.FileSystem fileSystem = new();
        GitDirectoryResolver resolver = new(fileSystem);
        RepositoryDescriptionProvider descriptionProvider = new(resolver);
        _services.AddService<System.IO.Abstractions.IFileSystem>(fileSystem);
        _services.AddService<IGitDirectoryResolver>(resolver);
        _services.AddService<IRepositoryDescriptionProvider>(descriptionProvider);
        _services.AddService<IAppTitleGenerator>(new AppTitleGenerator(descriptionProvider));
        _services.AddService<ILinkFactory>(new LinkFactory());
        GitCommands.ServiceContainerRegistry.RegisterServices(_services);
        GitUI.ServiceContainerRegistry.RegisterServices(_services);

        _directory = Path.Combine(Path.GetTempPath(), $"GitExtensions.Avalonia.LazyTabs-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_directory);
    }

    [TearDown]
    public void TearDown()
    {
        try
        {
            _services.Dispose();
            TestDirectory.Delete(_directory);
        }
        finally
        {
            _settingsScope.Dispose();
        }
    }

    [AvaloniaTest]
    public async Task Diff_and_file_tree_pages_should_be_created_when_their_tab_is_first_selected()
    {
        using FormBrowse form = await OpenAsync();
        try
        {
            form.CommitInfoTabControl.SelectedItem.Should().BeSameAs(form.CommitInfoTabPage);
            form.DiffTabPage.Content.Should().BeNull("the Diff page is not shown at startup");
            form.TreeTabPage.Content.Should().BeNull("the File tree page is not shown at startup");

            form.CommitInfoTabControl.SelectedItem = form.DiffTabPage;
            Dispatcher.UIThread.RunJobs();
            form.DiffTabPage.Content.Should().BeOfType<RevisionDiffControl>().Which.Name.Should().Be("revisionDiff");
            form.DiffTabPage.Content.Should().BeSameAs(form.revisionDiff);
            form.TreeTabPage.Content.Should().BeNull("selecting the Diff page does not need the File tree");

            form.CommitInfoTabControl.SelectedItem = form.TreeTabPage;
            Dispatcher.UIThread.RunJobs();
            form.TreeTabPage.Content.Should().BeOfType<RevisionDiffControl>().Which.Name.Should().Be("fileTree");
            form.TreeTabPage.Content.Should().BeSameAs(form.fileTree);
            form.TreeTabPage.Content.Should().NotBeSameAs(form.DiffTabPage.Content);
        }
        finally
        {
            form.Close();
        }
    }

    [AvaloniaTest]
    public async Task Focus_commands_should_create_the_page_they_show()
    {
        using FormBrowse form = await OpenAsync();
        try
        {
            form.TreeTabPage.Content.Should().BeNull();

            form.ExecuteCommand(FormBrowse.Command.FocusFileTree).Should().BeTrue();
            Dispatcher.UIThread.RunJobs();
            form.CommitInfoTabControl.SelectedItem.Should().BeSameAs(form.TreeTabPage);
            form.TreeTabPage.Content.Should().BeOfType<RevisionDiffControl>();
            form.DiffTabPage.Content.Should().BeNull();

            form.ExecuteCommand(FormBrowse.Command.FocusDiff).Should().BeTrue();
            Dispatcher.UIThread.RunJobs();
            form.CommitInfoTabControl.SelectedItem.Should().BeSameAs(form.DiffTabPage);
            form.DiffTabPage.Content.Should().BeOfType<RevisionDiffControl>();
        }
        finally
        {
            form.Close();
        }
    }

    [AvaloniaTest]
    public async Task Open_in_file_tree_from_the_diff_page_should_create_and_select_the_file_tree()
    {
        using FormBrowse form = await OpenAsync();
        try
        {
            form.CommitInfoTabControl.SelectedItem = form.DiffTabPage;
            await WaitUntilAsync(() => form.fileStatusList.GitItemStatuses.Any());
            form.TreeTabPage.Content.Should().BeNull();
            form.fileStatusList.SelectFirstVisibleItem();

            typeof(RevisionDiffControl)
                .GetMethod("OpenInFileTreeTab", BindingFlags.Instance | BindingFlags.NonPublic)!
                .Invoke(form.revisionDiff, [false]);
            Dispatcher.UIThread.RunJobs();

            form.TreeTabPage.Content.Should().BeOfType<RevisionDiffControl>();
            form.CommitInfoTabControl.SelectedItem.Should().BeSameAs(form.TreeTabPage);
        }
        finally
        {
            form.Close();
        }
    }

    [AvaloniaTest]
    public async Task A_page_that_was_never_shown_should_keep_its_saved_splitter_positions()
    {
        AppSettingsPath settings = new("FormBrowse.Avalonia");
        string[] suffixes = ["Size", "Distance", "Dpi"];
        string[] values = ["777", "123", "96"];
        for (int i = 0; i < suffixes.Length; i++)
        {
            settings.SetValue($"fileTree.DiffSplitContainer_{suffixes[i]}", values[i]);
        }

        using FormBrowse form = await OpenAsync();
        form.CommitInfoTabControl.SelectedItem = form.DiffTabPage;
        Dispatcher.UIThread.RunJobs();
        form.UpdateLayout();
        form.TreeTabPage.Content.Should().BeNull();
        form.Close();

        for (int i = 0; i < suffixes.Length; i++)
        {
            settings.GetValue($"fileTree.DiffSplitContainer_{suffixes[i]}").Should().Be(values[i]);
        }

        settings.GetValue("revisionDiff.DiffSplitContainer_Distance").Should().NotBeNull("the page that was shown saves its positions");
    }

    private async Task<FormBrowse> OpenAsync()
    {
        GitModule module = new(_services.GetRequiredService<IGitExecutorProvider>(), _directory);
        module.GitExecutable.RunCommand(new GitArgumentBuilder("init") { "--quiet" });
        module.SetSetting("user.name", "Avalonia Test");
        module.SetSetting("user.email", "avalonia@example.com");
        File.WriteAllText(Path.Combine(_directory, "tracked.txt"), "content");
        module.GitExecutable.RunCommand(new GitArgumentBuilder("add") { "--", "tracked.txt" });
        module.GitExecutable.RunCommand(new GitArgumentBuilder("commit") { "--quiet", "-m", "initial" });

        FormBrowse form = new(new GitUICommands(_services, module), new BrowseArguments()) { Width = 1650, Height = 880 };
        form.Show();
        await WaitUntilAsync(() => form.RevisionGrid.SelectedRevision is not null);
        form.UpdateLayout();
        return form;
    }

    private static async Task WaitUntilAsync(Func<bool> condition)
    {
        Stopwatch stopwatch = Stopwatch.StartNew();
        while (!condition() && stopwatch.Elapsed < TimeSpan.FromSeconds(15))
        {
            Dispatcher.UIThread.RunJobs();
            await Task.Delay(10);
        }

        condition().Should().BeTrue();
    }
}
