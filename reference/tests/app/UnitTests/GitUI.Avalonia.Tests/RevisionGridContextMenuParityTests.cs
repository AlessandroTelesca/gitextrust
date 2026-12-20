using System.ComponentModel;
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
using GitExtensions.Extensibility;
using GitExtensions.Extensibility.Git;
using GitUI;
using GitUI.ScriptsEngine;
using GitUI.UserControls.RevisionGrid;
using GitUIPluginInterfaces;
using Microsoft.VisualStudio.Threading;
using NSubstitute;
using IHotkeySettingsLoader = ResourceManager.IHotkeySettingsLoader;

namespace GitExtensionsTests;

/// <summary>
///  Runtime parity check of the revision grid's right-click menu against Git Extensions' (the WinForms original).
///  A real repository is loaded into a real grid, a real right-click opens the menu (so the app's own
///  <c>Opening</c> handler regroups and populates it) and the live control tree is compared with the
///  upstream tree embedded below.
/// </summary>
/// <remarks>
///  Comparison rules:
///  <list type="bullet">
///   <item>Entries are (depth, name, label). Avalonia's <c>_</c> mnemonic marker is normalised to the original's <c>&amp;</c>.</item>
///   <item>Keyboard shortcuts / input gestures are not compared (decision D9).</item>
///   <item>Submenus whose contents are built at run time (per-ref lists, copy, scripts, Navigate, View) are checked by their own rules.</item>
///   <item>Item and separator visibility is compared with what the original produces: item gates are listed per context,
///    separators follow the original's <c>UpdateSeparators</c> (a separator shows when an enabled item precedes it since the previous separator).</item>
///  </list>
/// </remarks>
[TestFixture]
[NonParallelizable]
public sealed class RevisionGridContextMenuParityTests
{
    /// <summary>
    ///  The upstream designer tree (names, labels with <c>&amp;</c> accelerators, order, separators, submenus),
    ///  taken from the original RevisionGridControl.Designer.cs without its shortcut keys (D9).
    /// </summary>
    private const string UpstreamDesignerTree = """
        markRevisionAsBadToolStripMenuItem: "Mark revision as bad"
        markRevisionAsGoodToolStripMenuItem: "Mark revision as good"
        bisectSkipRevisionToolStripMenuItem: "Skip revision"
        stopBisectToolStripMenuItem: "Stop bisect"
        sepBisect:
        copyToClipboardToolStripMenuItem: "&Copy to clipboard"
        sepCopy:
        applyStashToolStripMenuItem: "Appl&y stash"
        popStashToolStripMenuItem: "Pop &stash"
        dropStashToolStripMenuItem: "&Drop stash..."
        sepStash:
        checkoutBranchToolStripMenuItem: "Chec&kout branch..."
        tsmiPushBranch: "Pus&h branch..."
        mergeBranchToolStripMenuItem: "&Merge into current branch..."
        rebaseOnToolStripMenuItem: "&Rebase current branch on"
          rebaseToolStripMenuItem: "&Selected commit"
          rebaseInteractivelyToolStripMenuItem: "Selected commit &interactively..."
          sepRebase:
          rebaseWithAdvOptionsToolStripMenuItem: "Selected commit with &advanced options..."
        resetCurrentBranchToHereToolStripMenuItem: "Reset c&urrent branch to here..."
        sepBranch:
        resetChangesToolStripMenuItem: "&Reset changes"
        commitToolStripMenuItem: "&Commit"
        createNewBranchToolStripMenuItem: "Create new branch here (&x)..."
        resetAnotherBranchToHereToolStripMenuItem: "Reset an&other branch to here..."
        renameBranchToolStripMenuItem: "R&ename branch..."
        deleteBranchToolStripMenuItem: "&Delete branch..."
        sepBranchModification:
        createTagToolStripMenuItem: "Create new ta&g here..."
        deleteTagToolStripMenuItem: "&Delete tag..."
        sepCommit:
        checkoutRevisionToolStripMenuItem: "Checkout &this commit..."
        revertCommitToolStripMenuItem: "Re&vert this commit..."
        cherryPickCommitToolStripMenuItem: "Cherr&y pick this commit..."
        archiveRevisionToolStripMenuItem: "Arch&ive this commit..."
        manipulateCommitToolStripMenuItem: "&Advanced"
          editCommitToolStripMenuItem: "&Edit commit"
          editCommitWithFixupToolStripMenuItem: "E&dit commit by creating a fixup commit and squash-rebase..."
          rewordCommitToolStripMenuItem: "&Reword commit"
          fixupCommitToolStripMenuItem: "Create a &fixup commit..."
          squashCommitToolStripMenuItem: "Create a &squash commit..."
          amendCommitToolStripMenuItem: "Create an &amend commit..."
          getHelpOnHowToUseTheseFeaturesToolStripMenuItem: "Get &help on how to use these features"
        sepCompare:
        compareToolStripMenuItem: "Com&pare"
          openCommitsWithDiffToolMenuItem: "Open selected commits with &difftool"
          sepCompareDropdown:
          compareToBranchToolStripMenuItem: "Compare &to branch..."
          compareWithCurrentBranchToolStripMenuItem: "Compare with &current branch"
          selectAsBaseToolStripMenuItem: "Select &as BASE to compare"
          compareToBaseToolStripMenuItem: "Compare to &BASE"
          compareToWorkingDirectoryMenuItem: "Compare to &working directory"
          compareSelectedCommitsMenuItem: "Compare &selected commits"
        sepNavigate:
        navigateToolStripMenuItem: "&Navigate"
        tsmiSelectInLeftPanel: "Se&lect in left panel"
        viewToolStripMenuItem: "View"
        runScriptToolStripMenuItem: "Run &script"
        openBuildReportToolStripMenuItem: "View &build report in a browser"
        openPullRequestPageStripMenuItem: "Vie&w pull request in a browser"
        tsmiOtherActions: "&Other actions"
        """;

    /// <summary>
    ///  The order the original shows the entries in once the menu opens: <c>_contextMenuItems</c>
    ///  (RevisionGridControl.cs constructor) re-adds every entry to the menu in this order, which differs from the designer order.
    /// </summary>
    private static readonly string[] UpstreamRuntimeOrder =
    [
        "resetChangesToolStripMenuItem",
        "commitToolStripMenuItem",
        "markRevisionAsBadToolStripMenuItem",
        "markRevisionAsGoodToolStripMenuItem",
        "bisectSkipRevisionToolStripMenuItem",
        "stopBisectToolStripMenuItem",
        "sepBisect",
        "copyToClipboardToolStripMenuItem",
        "sepCopy",
        "applyStashToolStripMenuItem",
        "popStashToolStripMenuItem",
        "dropStashToolStripMenuItem",
        "sepStash",
        "checkoutBranchToolStripMenuItem",
        "tsmiPushBranch",
        "mergeBranchToolStripMenuItem",
        "rebaseOnToolStripMenuItem",
        "resetCurrentBranchToHereToolStripMenuItem",
        "sepBranch",
        "tsmiSelectInLeftPanel",
        "createNewBranchToolStripMenuItem",
        "resetAnotherBranchToHereToolStripMenuItem",
        "renameBranchToolStripMenuItem",
        "deleteBranchToolStripMenuItem",
        "sepBranchModification",
        "createTagToolStripMenuItem",
        "deleteTagToolStripMenuItem",
        "sepCommit",
        "checkoutRevisionToolStripMenuItem",
        "revertCommitToolStripMenuItem",
        "cherryPickCommitToolStripMenuItem",
        "archiveRevisionToolStripMenuItem",
        "manipulateCommitToolStripMenuItem",
        "sepCompare",
        "compareToolStripMenuItem",
        "sepNavigate",
        "navigateToolStripMenuItem",
        "viewToolStripMenuItem",
        "runScriptToolStripMenuItem",
        "openBuildReportToolStripMenuItem",
        "openPullRequestPageStripMenuItem",
        "tsmiOtherActions",
    ];

    /// <summary>The entries the original moves under "Other actions" when a ref label is right-clicked (the <c>advanced</c> flags in <c>_contextMenuItems</c>).</summary>
    private static readonly string[] UpstreamAdvancedEntries =
    [
        "resetAnotherBranchToHereToolStripMenuItem",
        "createTagToolStripMenuItem",
        "sepCommit",
        "checkoutRevisionToolStripMenuItem",
        "revertCommitToolStripMenuItem",
        "cherryPickCommitToolStripMenuItem",
        "archiveRevisionToolStripMenuItem",
        "manipulateCommitToolStripMenuItem",
        "sepNavigate",
        "navigateToolStripMenuItem",
        "viewToolStripMenuItem",
        "openBuildReportToolStripMenuItem",
        "openPullRequestPageStripMenuItem",
    ];

    /// <summary>The Navigate submenu: RevisionGridMenuCommands.CreateNavigateMenuCommands in the original. <c>---</c> is a separator.</summary>
    private const string UpstreamNavigateTree = """
        ToggleBetweenArtificialAndHeadCommits: "&Toggle between artificial and HEAD commits"
        GotoCurrentRevision: "Go to c&urrent revision"
        GotoCommit: "Go to &commit..."
        ---
        GotoChildCommit: "Go to c&hild commit"
        GotoParentCommit: "Go to &parent commit"
        GotoFirstParentCommit: "Go to f&irst parent commit"
        GotoLastParentCommit: "Go to &last parent commit"
        GotoMergeBaseCommit: "Go to common &ancestor (merge base)"
        ---
        NavigateBackward: "Navigate &backward"
        NavigateForward: "Navigate &forward"
        ---
        QuickSearch: "&Quick search"
        PrevQuickSearch: "Quick search p&revious"
        NextQuickSearch: "Quick search &next"
        """;

    /// <summary>The View submenu: RevisionGridMenuCommands.CreateViewMenuCommands in the original (group headers included).</summary>
    private const string UpstreamViewTree = """
        BranchesToolStripMenuItem: "Branches"
        ShowAllBranches: "Show &all branches"
        ShowCurrentBranchOnly: "Show &current branch only"
        ShowFilteredBranches: "Show &filtered branches"
        ShowReflogReferences: "Show &reflog references"
        ---
        filterToolStripMenuItem: "Advanced filter..."
        ---
        drawNonrelativesGrayToolStripMenuItem: "Draw non relatives gra&y"
        HighlightSelectedBranch: "Highlight selected branch (until refresh)"
        ---
        CommitsToolStripMenuItem: "Commits"
        ShowArtificialCommits: "Show artificial commits"
        ShowStashes: "Show stashes"
        showGitNotesToolStripMenuItem: "Show git &notes"
        ShowSessionRefs: "Show agentic sessions (&Q)"
        ---
        Grid_labelsToolStripMenuItem: "Grid labels"
        ShowRemoteBranches: "Show remote &branches"
        showTagsToolStripMenuItem: "Show &tags"
        ShowSuperprojectTags: "Show su&perproject tags"
        ShowSuperprojectRemoteBranches: "Show superpro&ject remote branches"
        ShowSuperprojectBranches: "Show sup&erproject branches"
        ---
        Grid_infoToolStripMenuItem: "Grid info"
        showBuildStatusIconToolStripMenuItem: "Show build status &icon"
        showBuildStatusTextToolStripMenuItem: "Show build status te&xt"
        showCommitMessageBodyToolStripMenuItem: "Show commit message body"
        showAuthorDateToolStripMenuItem: "Sho&w author date"
        showRelativeDateToolStripMenuItem: "Show relati&ve date"
        ---
        ColumnsToolStripMenuItem: "Columns"
        showRevisionGraphColumnToolStripMenuItem: "Show revision &graph column"
        showGitNotesColumnToolStripMenuItem: "Show Git &notes column"
        showAuthorAvatarColumnToolStripMenuItem: "Show aut&hor avatar column"
        showAuthorNameColumnToolStripMenuItem: "Show a&uthor name column"
        showDateColumnToolStripMenuItem: "Show &date column"
        showIdColumnToolStripMenuItem: "Show SHA&-1 column"
        ---
        SortingToolStripMenuItem: "Sorting"
        AuthorDateSort: "&Sort commits by author date"
        TopoOrder: "Arrange c&ommits by topo order (ancestor order)"
        ---
        Settings_persistenceToolStripMenuItem: "Settings persistence"
        SaveAsDefault: "Save current view settings as default"
        """;

    /// <summary>Submenus whose children are static in the original's designer and are compared recursively.</summary>
    private static readonly HashSet<string> StaticSubmenus =
        ["rebaseOnToolStripMenuItem", "manipulateCommitToolStripMenuItem", "compareToolStripMenuItem"];

    private JoinableTaskContext? _previousContext;
    private JoinableTaskContext _context = null!;

    [SetUp]
    public void SetUp()
    {
        AvaloniaSynchronizationContext.InstallIfNeeded();
        _previousContext = ThreadHelper.HasJoinableTaskContext ? ThreadHelper.JoinableTaskContext : null;
        _context = new JoinableTaskContext(Thread.CurrentThread, SynchronizationContext.Current);
        ThreadHelper.JoinableTaskContext = _context;
    }

    [TearDown]
    public void TearDown()
    {
        ThreadHelper.JoinableTaskContext = _previousContext!;
        _context.Dispose();
    }

    [AvaloniaTest]
    public void Menu_before_opening_should_match_the_upstream_designer_tree_entry_for_entry()
    {
        using AppSettingsTestScope settings = new();
        RevisionGridControl grid = new(Substitute.For<ICommitDataManager>());
        try
        {
            ContextMenu menu = grid.FindControl<ContextMenu>("mainContextMenu")!;
            Text(Flatten(menu, StaticSubmenus)).Should().Be(Text(Parse(UpstreamDesignerTree)));
            Text(Flatten(grid.NavigateMenuItem, [])).Should().Be(Text(Parse(UpstreamNavigateTree)));
            Text(Flatten(grid.ViewMenuItem, [])).Should().Be(Text(Parse(UpstreamViewTree)));
        }
        finally
        {
            ((IDisposable)grid).Dispose();
        }
    }

    [AvaloniaTest]
    public async Task Opened_menu_should_follow_the_upstream_runtime_order_labels_and_item_gates_in_every_context()
    {
        using Fixture fixture = new();
        try
        {
            await fixture.LoadAsync();
            List<Entry> designer = Parse(UpstreamDesignerTree);
            Dictionary<string, string?> designerLabels = designer.ToDictionary(e => e.Name, e => e.Label);
            foreach (Context context in Contexts(fixture))
            {
                fixture.Open(context.Id);
                string where = $"[{context.Name}] ";

                // 1. every entry is still there, in the upstream runtime order (the original regroups the designer order on opening)
                fixture.Menu.Items.OfType<Control>().Select(i => i.Name).Should().Equal(UpstreamRuntimeOrder, where + "order of _contextMenuItems");

                // 2. labels equal the designer labels; the static submenus equal the designer submenus
                List<Entry> actual = Flatten(fixture.Menu, StaticSubmenus);
                foreach (Entry entry in actual.Where(e => !e.Name.StartsWith("sep", StringComparison.Ordinal)))
                {
                    entry.Label.Should().Be(designerLabels[entry.Name], where + entry.Name);
                }

                Text(actual.Where(e => e.Depth > 0)).Should().Be(Text(designer.Where(e => e.Depth > 0)), where + "static submenus");

                // 3. the visible entries (items gated per the original's code, separators by its UpdateSeparators rule)
                Rendered(fixture.Menu).Should().Equal(UpstreamRendered(context.VisibleItems), where + "rendered entries");

                // 4. per-ref submenus are built from the revision's refs
                foreach ((string name, string[] children) in context.Submenus)
                {
                    MenuItem host = fixture.Menu.Items.OfType<MenuItem>().Single(i => i.Name == name);
                    host.Items.OfType<Control>().Select(c => c is Separator ? "---" : ((string)((MenuItem)c).Header!).Replace("__", "_"))
                        .Should().Equal(children, where + name + " submenu");
                }

                fixture.Menu.Close();
            }
        }
        finally
        {
            await fixture.DisposeAsync();
        }
    }

    [AvaloniaTest]
    public async Task Bisect_entries_should_appear_only_while_bisecting()
    {
        using Fixture fixture = new();
        try
        {
            await fixture.LoadAsync();
            fixture.Git("reset -q --hard");
            string[] withoutBisect = [.. RegularCommit, .. BranchAndTagItems, "deleteTagToolStripMenuItem"];

            fixture.Open(fixture.C2);
            Rendered(fixture.Menu).Should().Equal(UpstreamRendered(withoutBisect), "not bisecting");
            fixture.Menu.Close();

            fixture.Git("bisect start");
            fixture.Git($"bisect bad {fixture.Merge}");
            fixture.Git($"bisect good {fixture.C1}");
            fixture.Open(fixture.C2);
            Rendered(fixture.Menu).Should().Equal(UpstreamRendered([.. BisectItems, .. withoutBisect]), "bisecting");
            fixture.Menu.Close();

            fixture.Git("bisect reset");
            fixture.Open(fixture.C2);
            Rendered(fixture.Menu).Should().Equal(UpstreamRendered(withoutBisect), "bisect stopped");
            fixture.Menu.Close();
        }
        finally
        {
            await fixture.DisposeAsync();
        }
    }

    [AvaloniaTest]
    public async Task Navigate_and_View_submenus_should_stay_filled_like_the_original_after_opening()
    {
        using Fixture fixture = new();
        try
        {
            await fixture.LoadAsync();
            fixture.Open(fixture.C2);
            Text(Flatten(fixture.Grid.NavigateMenuItem, [])).Should().Be(Text(Parse(UpstreamNavigateTree)));
            Text(Flatten(fixture.Grid.ViewMenuItem, [])).Should().Be(Text(Parse(UpstreamViewTree)));
            fixture.Menu.Close();
        }
        finally
        {
            await fixture.DisposeAsync();
        }
    }

    [AvaloniaTest]
    public async Task Copy_to_clipboard_submenu_should_list_the_refs_of_the_selected_commit()
    {
        using Fixture fixture = new();
        try
        {
            await fixture.LoadAsync();
            fixture.Open(fixture.C2);
            CopyContextMenuItem copy = fixture.Grid.FindControl<CopyContextMenuItem>("copyToClipboardToolStripMenuItem")!;
            string c2Prefix = fixture.C2.ToString()[..8];
            copy.RefreshItems();
            List<string> headers = [.. copy.Items.OfType<MenuItem>().Select(i => NormalizeLabel(i.Header) ?? string.Empty)];
            headers.Should().Contain(TranslatedStrings.Branches).And.Contain(TranslatedStrings.Tags);
            headers.Should().Contain(h => h.Contains("topic", StringComparison.Ordinal))
                .And.Contain(h => h.Contains("v1.0", StringComparison.Ordinal))
                .And.Contain(h => h.Contains(c2Prefix, StringComparison.Ordinal), "the commit hash entry");
            fixture.Menu.Close();
        }
        finally
        {
            await fixture.DisposeAsync();
        }
    }

    [AvaloniaTest]
    public async Task Run_script_submenu_and_direct_script_entries_should_be_filled_like_the_original()
    {
        using Fixture fixture = new();
        try
        {
            await fixture.LoadAsync();
            ScriptInfo nested = new() { Name = "&Nested script", Command = "echo", HotkeyCommandIdentifier = 1 };
            ScriptInfo direct = new() { Name = "Dire&ct script", Command = "echo", AddToRevisionGridContextMenu = true, HotkeyCommandIdentifier = 2 };
            IScriptsManager scripts = Substitute.For<IScriptsManager>();
            ScriptInfo underscored = new() { Name = "run_tests", Command = "echo", HotkeyCommandIdentifier = 3 };
            scripts.GetScripts().Returns(new BindingList<ScriptInfo> { nested, direct, underscored });
            fixture.Commands.GetService(typeof(IScriptsManager)).Returns(scripts);

            fixture.Open(fixture.C2);
            List<Control> items = [.. fixture.Menu.Items.OfType<Control>()];
            int host = items.FindIndex(i => i.Name == "runScriptToolStripMenuItem");
            items[host].IsVisible.Should().BeTrue();
            items[host + 1].Should().BeOfType<MenuItem>().Which.Header.Should().NotBeNull("the direct script follows the host item");
            NormalizeLabel(((MenuItem)items[host + 1]).Header).Should().Be("Dire&ct script");
            ((MenuItem)items[host]).Items.OfType<MenuItem>().Select(i => NormalizeLabel(i.Header)).Should().Equal("&Nested script", "run_tests");
            items.Select(i => i.Name).Where(n => n is not null).Should().Contain("openBuildReportToolStripMenuItem");
            fixture.Menu.Close();
        }
        finally
        {
            await fixture.DisposeAsync();
        }
    }

    [AvaloniaTest]
    public async Task Menu_for_three_selected_commits_should_gate_on_the_latest_selected_commit_like_the_original()
    {
        using Fixture fixture = new();
        try
        {
            await fixture.LoadAsync();
            fixture.Grid.SetSelectedRevision(fixture.C1).Should().BeTrue();
            fixture.Grid.SetSelectedRevision(fixture.C2, toggleSelection: true).Should().BeTrue();
            fixture.Grid.SetSelectedRevision(fixture.Feature, toggleSelection: true).Should().BeTrue();
            fixture.Settle();
            fixture.Grid.GetSelectedRevisions().Should().HaveCount(3);
            fixture.OpenOnRow(fixture.Feature);
            fixture.Grid.GetSelectedRevisions().Should().HaveCount(3);

            // The original gates every entry on LatestSelectedRevision only; the archive action itself rejects more than two commits.
            Rendered(fixture.Menu).Should().Equal(UpstreamRendered([.. RegularCommit, .. BranchAndTagItems]));
            fixture.Menu.Close();
        }
        finally
        {
            await fixture.DisposeAsync();
        }
    }

    [AvaloniaTest]
    public async Task Right_clicking_a_ref_label_should_show_the_focused_menu_with_the_advanced_entries_under_Other_actions()
    {
        using Fixture fixture = new();
        try
        {
            await fixture.LoadAsync();
            fixture.Grid.SetSelectedRevision(fixture.C2).Should().BeTrue();
            fixture.Settle();
            fixture.Window.CaptureRenderedFrame();
            RevisionGridRefRenderer.RefLabelControl label = fixture.Grid.GetVisualDescendants()
                .OfType<RevisionGridRefRenderer.RefLabelControl>()
                .First(l => l.GitRef?.Name == "topic" && l.GitRef.IsHead);
            Point point = label.TranslatePoint(new Point(label.Bounds.Width / 2, label.Bounds.Height / 2), fixture.Window)!.Value;
            fixture.Window.MouseDown(point, MouseButton.Right);
            fixture.Window.MouseUp(point, MouseButton.Right);
            fixture.Settle();
            fixture.Menu.IsOpen.Should().BeTrue();

            string[] mainOrder = [.. UpstreamRuntimeOrder.Where(n => !UpstreamAdvancedEntries.Contains(n))];
            fixture.Menu.Items.OfType<Control>().Select(i => i.Name).Should().Equal(mainOrder, "the advanced entries move under Other actions");

            // The dropdowns are filtered to the clicked ref; the rest follows the original's gates.
            string[] visible =
            [
                "copyToClipboardToolStripMenuItem", "checkoutBranchToolStripMenuItem", "tsmiPushBranch", "mergeBranchToolStripMenuItem",
                "rebaseOnToolStripMenuItem", "resetCurrentBranchToHereToolStripMenuItem", "tsmiSelectInLeftPanel",
                "createNewBranchToolStripMenuItem", "renameBranchToolStripMenuItem", "deleteBranchToolStripMenuItem",
                "compareToolStripMenuItem", "tsmiOtherActions",
            ];
            Rendered(fixture.Menu).Should().Equal(UpstreamRendered(visible, mainOrder));
            foreach (string name in new[] { "checkoutBranchToolStripMenuItem", "tsmiPushBranch", "mergeBranchToolStripMenuItem", "renameBranchToolStripMenuItem", "deleteBranchToolStripMenuItem" })
            {
                fixture.Menu.Items.OfType<MenuItem>().Single(i => i.Name == name).Items.OfType<MenuItem>()
                    .Select(i => (string)i.Header!).Should().Equal(["topic"], name);
            }

            MenuItem other = fixture.Menu.Items.OfType<MenuItem>().Single(i => i.Name == "tsmiOtherActions");
            other.Items.OfType<Control>().Select(i => i.Name).Should().Equal(UpstreamAdvancedEntries);

            // (the original leaves these separators stale from the previous opening; the port applies the same rule to them)
            other.Items.OfType<Control>().Where(i => i.IsVisible).Select(i => i is Separator ? "---" : i.Name!).Should().Equal(
                UpstreamRendered(
                    [
                        "resetAnotherBranchToHereToolStripMenuItem", "createTagToolStripMenuItem", "checkoutRevisionToolStripMenuItem",
                        "revertCommitToolStripMenuItem", "cherryPickCommitToolStripMenuItem", "archiveRevisionToolStripMenuItem",
                        "manipulateCommitToolStripMenuItem", "navigateToolStripMenuItem", "viewToolStripMenuItem",
                    ],
                    UpstreamAdvancedEntries));
            fixture.Menu.Close();
        }
        finally
        {
            await fixture.DisposeAsync();
        }
    }

    private sealed record Context(string Name, ObjectId Id, string[] VisibleItems, Dictionary<string, string[]> Submenus);

    private static readonly string[] AlwaysThere = ["compareToolStripMenuItem", "navigateToolStripMenuItem", "viewToolStripMenuItem"];

    private static readonly string[] RegularCommit =
    [
        "copyToClipboardToolStripMenuItem", "rebaseOnToolStripMenuItem", "resetCurrentBranchToHereToolStripMenuItem",
        "createNewBranchToolStripMenuItem", "resetAnotherBranchToHereToolStripMenuItem", "createTagToolStripMenuItem",
        "checkoutRevisionToolStripMenuItem", "revertCommitToolStripMenuItem", "cherryPickCommitToolStripMenuItem",
        "archiveRevisionToolStripMenuItem", "manipulateCommitToolStripMenuItem", .. AlwaysThere,
    ];

    private static readonly string[] BisectItems =
    [
        "markRevisionAsBadToolStripMenuItem", "markRevisionAsGoodToolStripMenuItem",
        "bisectSkipRevisionToolStripMenuItem", "stopBisectToolStripMenuItem",
    ];

    private static readonly string[] StashItems =
        ["applyStashToolStripMenuItem", "popStashToolStripMenuItem", "dropStashToolStripMenuItem"];

    private static readonly string[] ArtificialCommit =
        ["resetChangesToolStripMenuItem", "commitToolStripMenuItem", .. AlwaysThere];

    private static readonly string[] BranchAndTagItems =
    [
        "checkoutBranchToolStripMenuItem", "tsmiPushBranch", "mergeBranchToolStripMenuItem", "tsmiSelectInLeftPanel",
        "renameBranchToolStripMenuItem", "deleteBranchToolStripMenuItem",
    ];

    /// <summary>
    ///  The contexts and what the original's menu code (RevisionGridControl.ContextMenuOpening) shows for each:
    ///  the visible top-level items, and the contents of the dynamically built per-ref submenus.
    /// </summary>
    private static List<Context> Contexts(Fixture f) =>
    [
        new("commit with tag, branch and remote branch", f.C2,
            [.. RegularCommit, .. BranchAndTagItems, "deleteTagToolStripMenuItem"],
            new()
            {
                ["checkoutBranchToolStripMenuItem"] = ["topic", "---", "origin/topic"],
                ["tsmiPushBranch"] = ["topic"],
                ["mergeBranchToolStripMenuItem"] = ["v1.0", "topic", "origin/topic"],
                ["renameBranchToolStripMenuItem"] = ["topic"],
                ["deleteBranchToolStripMenuItem"] = ["topic", "---", "origin/topic"],
                ["deleteTagToolStripMenuItem"] = ["v1.0"],
                ["tsmiSelectInLeftPanel"] = ["v1.0", "topic", "origin/topic"],
            }),
        new("merge commit at the checked out branch", f.Merge,
            [.. RegularCommit, .. BranchAndTagItems],
            new()
            {
                ["checkoutBranchToolStripMenuItem"] = ["origin/main"],
                ["tsmiPushBranch"] = ["main"],
                ["mergeBranchToolStripMenuItem"] = ["origin/main"],
                ["renameBranchToolStripMenuItem"] = ["main"],
                ["deleteBranchToolStripMenuItem"] = ["origin/main"],
                ["tsmiSelectInLeftPanel"] = ["main", "origin/main"],
            }),
        new("commit with one local branch", f.Feature,
            [.. RegularCommit, .. BranchAndTagItems],
            new()
            {
                ["checkoutBranchToolStripMenuItem"] = ["feature"],
                ["tsmiPushBranch"] = ["feature"],
                ["mergeBranchToolStripMenuItem"] = ["feature"],
                ["renameBranchToolStripMenuItem"] = ["feature"],
                ["deleteBranchToolStripMenuItem"] = ["feature"],
            }),
        new("commit without refs", f.C1,
            [.. RegularCommit, "mergeBranchToolStripMenuItem"],
            new() { ["mergeBranchToolStripMenuItem"] = [f.C1.ToString()] }),
        new("stash", f.Stash,
            [.. RegularCommit, .. StashItems, "mergeBranchToolStripMenuItem"],
            new() { ["mergeBranchToolStripMenuItem"] = [f.Stash.ToString()] }),
        new("uncommitted changes", ObjectId.WorkTreeId, ArtificialCommit, []),
    ];

    /// <summary>The entries the opened menu shows: visible items by name, visible separators as <c>---</c>.</summary>
    private static List<string> Rendered(ContextMenu menu)
        => [.. menu.Items.OfType<Control>().Where(i => i.IsVisible).Select(i => i is Separator ? "---" : i.Name!)];

    /// <summary>
    ///  What the original shows: <paramref name="visibleItems"/> (the names the original leaves enabled) in
    ///  <see cref="UpstreamRuntimeOrder"/>, and a separator wherever UpdateSeparators makes it visible
    ///  (an enabled item was seen since the previous separator). Which of several adjacent designer separators is the
    ///  visible one is not compared, only the resulting sequence.
    /// </summary>
    private static List<string> UpstreamRendered(IEnumerable<string> visibleItems, IEnumerable<string>? order = null)
    {
        HashSet<string> enabled = [.. visibleItems];
        List<string> rendered = [];
        bool seenItem = false;
        foreach (string name in order ?? UpstreamRuntimeOrder)
        {
            if (name.StartsWith("sep", StringComparison.Ordinal))
            {
                if (seenItem)
                {
                    rendered.Add("---");
                }

                seenItem = false;
            }
            else if (enabled.Contains(name))
            {
                rendered.Add(name);
                seenItem = true;
            }
        }

        return rendered;
    }

    private static string Text(IEnumerable<Entry> entries) => string.Join('\n', entries.Select(e => e.Describe()));

    // ---- tree model -------------------------------------------------------------------------------------------

    private sealed record Entry(int Depth, string Name, string? Label, bool Visible = true, bool Enabled = true)
    {
        public string Describe() => $"{new string(' ', Depth * 2)}{Name}{(Label is null ? string.Empty : $": \"{Label}\"")}";

        public bool Equals(Entry? other) => other is not null && Depth == other.Depth && Name == other.Name && Label == other.Label;

        public override int GetHashCode() => HashCode.Combine(Depth, Name, Label);
    }

    /// <summary>Parses an embedded upstream tree: two-space indentation per level, <c>name: "label"</c>, <c>name:</c> or <c>---</c>.</summary>
    private static List<Entry> Parse(string tree)
    {
        List<Entry> entries = [];
        foreach (string line in tree.Split('\n', StringSplitOptions.RemoveEmptyEntries))
        {
            int indent = line.Length - line.TrimStart().Length;
            string text = line.Trim();
            if (text == "---")
            {
                entries.Add(new Entry(indent / 2, "---", null));
                continue;
            }

            int colon = text.IndexOf(':');
            string name = text[..colon];
            string rest = text[(colon + 1)..].Trim();
            entries.Add(new Entry(indent / 2, name, rest.Length == 0 ? null : rest.Trim('"')));
        }

        return entries;
    }

    /// <summary>Converts Avalonia's <c>_</c> mnemonic marker (and its <c>__</c> escape) to the original's <c>&amp;</c> notation.</summary>
    private static string? NormalizeLabel(object? header)
        => header is string text ? Regex.Replace(text.Replace("&", "&&").Replace("__", "\u0001"), "_", "&").Replace("\u0001", "_") : null;

    /// <summary>Flattens <paramref name="container"/>'s items, descending into the named submenus only.</summary>
    private static List<Entry> Flatten(ItemsControl container, HashSet<string> descend, int depth = 0)
    {
        List<Entry> entries = [];
        foreach (Control item in container.Items.OfType<Control>())
        {
            string name = item.Name ?? (item is Separator ? "---" : "<unnamed>");
            if (item is Separator)
            {
                entries.Add(new Entry(depth, name, null, item.IsVisible, item.IsEnabled));
                continue;
            }

            MenuItem menuItem = (MenuItem)item;
            entries.Add(new Entry(depth, name, NormalizeLabel(menuItem.Header), item.IsVisible, item.IsEnabled));
            if (depth == 0 && descend.Contains(name))
            {
                entries.AddRange(Flatten(menuItem, descend, depth + 1));
            }
        }

        return entries;
    }

    // ---- fixture ----------------------------------------------------------------------------------------------

    private sealed class Fixture : IDisposable
    {
        private readonly AppSettingsTestScope _settings = new();
        private readonly GitModuleTestHelper _repository = new(nameof(RevisionGridContextMenuParityTests));
        private bool _disposed;

        public Fixture()
        {
            AppSettings.ShowAvailableDiffTools.Value = false;
            AppSettings.ShowAuthorAvatarColumn.Value = false;
            AppSettings.ShowRemoteBranches.Value = true;
            AppSettings.ShowTags.Value = true;
            AppSettings.ShowStashes.Value = true;
            AppSettings.RevisionGraphShowArtificialCommits.Value = true;
            AppSettings.AlwaysShowAdvOpt.Value = false;

            GitModule module = _repository.Module;
            Git("checkout -q -b main");
            Commit("a.txt", "one\n", "First");
            C1 = Rev("HEAD");
            Commit("a.txt", "two\n", "Second");
            C2 = Rev("HEAD");
            Git("tag v1.0");
            Git("branch topic");
            Git("checkout -q -b feature");
            Commit("f.txt", "feature\n", "Feature work");
            Feature = Rev("HEAD");
            Git("checkout -q main");
            Commit("b.txt", "three\n", "Third");
            Git("-c commit.gpgsign=false merge -q --no-ff feature -m \"Merge feature\"");
            Merge = Rev("HEAD");
            Git($"update-ref refs/remotes/origin/main {Merge}");
            Git($"update-ref refs/remotes/origin/topic {C2}");
            File.WriteAllText(Path.Combine(module.WorkingDir, "a.txt"), "stashed\n");
            Git("stash push -q -m wip");
            Stash = Rev("refs/stash");
            File.WriteAllText(Path.Combine(module.WorkingDir, "a.txt"), "dirty\n");

            IGitUICommandsSource source = Substitute.For<IGitUICommandsSource>();
            Commands = Substitute.For<IGitUICommands>();
            Commands.Module.Returns(module);
            Commands.RepoChangedNotifier.Returns(Substitute.For<ILockableNotifier>());
            Commands.GetService(typeof(IHotkeySettingsLoader)).Returns(Substitute.For<IHotkeySettingsLoader>());
            source.UICommands.Returns(Commands);
            Grid = new RevisionGridControl { UICommandsSource = source, ShowUncommittedChangesIfPossible = true };
            Grid.SelectInLeftPanel += SelectedInLeftPanel.Add;
            Window = new Window { Width = 1000, Height = 520, Content = Grid };
            Window.Show();
            Menu = Grid.FindControl<ContextMenu>("mainContextMenu")!;
        }

        public GitModule Module => _repository.Module;

        public IGitUICommands Commands { get; }

        public RevisionGridControl Grid { get; }

        public Window Window { get; }

        public ContextMenu Menu { get; }

        public List<string> SelectedInLeftPanel { get; } = [];

        public ObjectId C1 { get; }

        public ObjectId C2 { get; }

        public ObjectId Feature { get; }

        public ObjectId Merge { get; }

        public ObjectId Stash { get; }

        public async Task LoadAsync()
        {
            bool loaded = false;
            Grid.RevisionsLoaded += (_, _) => loaded = true;
            Grid.ReloadRevisions(Module);
            Stopwatch timeout = Stopwatch.StartNew();
            while (!loaded && timeout.Elapsed < TimeSpan.FromSeconds(20))
            {
                Dispatcher.UIThread.RunJobs();
                await Task.Delay(10);
            }

            loaded.Should().BeTrue("the real revision reader must finish");
            Dispatcher.UIThread.RunJobs();
        }

        /// <summary>Selects <paramref name="id"/> and opens the menu with a real right-click on its row.</summary>
        public void Open(ObjectId id)
        {
            Grid.SetSelectedRevision(id).Should().BeTrue();
            Dispatcher.UIThread.RunJobs();
            Grid.OpenSelectedRevisionContextMenu(Window);
        }

        /// <summary>Opens the menu with a real right-click on the row of <paramref name="id"/>, keeping the current selection when that row is the latest selected one.</summary>
        public void OpenOnRow(ObjectId id)
        {
            Settle();
            int index = Grid._gridView.Items.Cast<object>().ToList().IndexOf(Grid.GetRevision(id));
            Control row = Grid._gridView.ContainerFromIndex(index) as Control
                ?? throw new AssertionException("The row must be realized.");
            Point point = row.TranslatePoint(new Point(row.Bounds.Width - 5, row.Bounds.Height / 2), Window)
                ?? throw new AssertionException("The row must be attached.");
            Window.MouseDown(point, MouseButton.Right);
            Window.MouseUp(point, MouseButton.Right);
            Settle();
            Menu.IsOpen.Should().BeTrue("the real right-button route must open the menu");
        }

        public void Settle()
        {
            Dispatcher.UIThread.RunJobs();
            Window.UpdateLayout();
            Dispatcher.UIThread.RunJobs();
        }

        public async ValueTask DisposeAsync()
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            try
            {
                Grid.CancelBackgroundTasks();
                Grid.GetNativeTestAccessor().SetRevisions([]);
                Window.Close();
                ((IDisposable)Grid).Dispose();
                Dispatcher.UIThread.RunJobs();
                using CancellationTokenSource cancellation = new(TimeSpan.FromSeconds(10));
                await ThreadHelper.JoinPendingOperationsAsync(cancellation.Token);
                Dispatcher.UIThread.RunJobs();
            }
            finally
            {
                _repository.Dispose();
                TestDirectory.Delete(_repository.TemporaryPath);
                _settings.Dispose();
            }
        }

        public void Dispose() => _ = DisposeAsync().AsTask();

        public void Git(string arguments)
            => Module.GitExecutable.RunCommand(arguments).Should().BeTrue("git " + arguments);

        private ObjectId Rev(string name)
            => ObjectId.Parse(Module.GitExecutable.GetOutput("rev-parse " + name).Trim());

        private void Commit(string file, string content, string message)
        {
            File.WriteAllText(Path.Combine(Module.WorkingDir, file), content);
            Git("add " + file);
            Git($"-c commit.gpgsign=false commit -q -m \"{message}\"");
        }
    }
}
