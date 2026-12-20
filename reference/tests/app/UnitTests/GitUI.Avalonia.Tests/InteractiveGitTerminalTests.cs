using System.ComponentModel.Design;
using System.Diagnostics;
using CommonTestUtils;
using GitCommands;
using GitExtensions.Extensibility;
using GitExtensions.Extensibility.Git;
using GitExtUtils;
using GitUI.Compat;
using Microsoft.VisualStudio.Threading;

namespace GitExtensionsTests;

/// <summary>
///  "Interactive add" (git add -p) and "Reset chunk of file" (git checkout -p) run in the user's terminal emulator on
///  Linux. The tests never start a real terminal: the command lines are checked as data, and the waiting logic is
///  exercised with small fake terminal scripts.
/// </summary>
[TestFixture]
[NonParallelizable]
public sealed class InteractiveGitTerminalTests
{
    private static readonly string[] Command = ["git", "add", "--patch", "--", "dir with space/it's.txt"];

    private Func<string, IReadOnlyList<string>, CancellationToken, Task<int>>? _originalRunner;
    private string _directory = null!;

    [SetUp]
    public void SetUp()
    {
        Assume.That(OperatingSystem.IsWindows(), Is.False, "The terminal launcher is for Linux.");
        _originalRunner = GitModule.InteractiveTerminalRunner;
        _directory = Path.Combine(Path.GetTempPath(), $"GitExtensions.TerminalTests-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_directory);
    }

    [TearDown]
    public void TearDown()
    {
        GitModule.InteractiveTerminalRunner = _originalRunner;
        TestDirectory.Delete(_directory);
    }

    [TestCase("ptyxis", new[] { "--working-directory", "/repo", "--", "git", "add", "--patch", "--", "dir with space/it's.txt" }, true)]
    [TestCase("gnome-terminal", new[] { "--wait", "--working-directory=/repo", "--", "git", "add", "--patch", "--", "dir with space/it's.txt" }, true)]
    [TestCase("konsole", new[] { "--nofork", "--workdir", "/repo", "-e", "git", "add", "--patch", "--", "dir with space/it's.txt" }, true)]
    [TestCase("xfce4-terminal", new[] { "--disable-server", "--working-directory=/repo", "-x", "git", "add", "--patch", "--", "dir with space/it's.txt" }, true)]
    [TestCase("alacritty", new[] { "--working-directory", "/repo", "-e", "git", "add", "--patch", "--", "dir with space/it's.txt" }, true)]
    [TestCase("kitty", new[] { "--directory", "/repo", "git", "add", "--patch", "--", "dir with space/it's.txt" }, true)]
    [TestCase("foot", new[] { "--working-directory=/repo", "git", "add", "--patch", "--", "dir with space/it's.txt" }, true)]
    [TestCase("xterm", new[] { "-e", "git", "add", "--patch", "--", "dir with space/it's.txt" }, true)]
    [TestCase("x-terminal-emulator", new[] { "-e", "git", "add", "--patch", "--", "dir with space/it's.txt" }, false)]
    [TestCase("some-unknown-terminal", new[] { "-e", "git", "add", "--patch", "--", "dir with space/it's.txt" }, false)]
    public void BuildCommandLine_should_wait_in_the_way_of_each_terminal(string terminal, string[] expectedArguments, bool waits)
    {
        TerminalLauncher.TerminalCommandLine commandLine = TerminalLauncher.BuildCommandLine(
            new LocatedTool($"/usr/bin/{terminal}", []), "/repo", Command);

        commandLine.FileName.Should().Be($"/usr/bin/{terminal}");
        commandLine.Arguments.Should().Equal(expectedArguments);
        commandLine.WaitsForExit.Should().Be(waits);
    }

    [Test]
    public void BuildCommandLine_should_pass_GNOME_Console_a_single_shell_quoted_command_and_not_assume_it_waits()
    {
        TerminalLauncher.TerminalCommandLine commandLine = TerminalLauncher.BuildCommandLine(
            new LocatedTool("/usr/bin/kgx", []), "/repo", Command);

        commandLine.Arguments.Should().Equal(
            "--working-directory", "/repo", "-e", @"'git' 'add' '--patch' '--' 'dir with space/it'\''s.txt'");
        commandLine.WaitsForExit.Should().BeFalse("GNOME Console ignores --wait, so the marker files decide");
    }

    [Test]
    public void BuildCommandLine_should_keep_the_prefix_arguments_of_a_flatpak_konsole()
    {
        TerminalLauncher.TerminalCommandLine commandLine = TerminalLauncher.BuildCommandLine(
            new LocatedTool("flatpak", ["run", "org.kde.konsole"]), "/repo", ["git", "status"]);

        commandLine.FileName.Should().Be("flatpak");
        commandLine.Arguments.Should().Equal("run", "org.kde.konsole", "--nofork", "--workdir", "/repo", "-e", "git", "status");
    }

    [Test]
    public async Task RunCommandAsync_should_prefer_TERMINAL_and_run_the_command_wrapped_in_the_working_directory()
    {
        ProcessStartInfo? captured = null;
        TerminalLauncher launcher = CreateLauncher(
            environment: name => name == "TERMINAL" ? "gnome-terminal" : null,
            installed: ["ptyxis", "gnome-terminal"],
            runProcess: (startInfo, _) =>
            {
                captured = startInfo;
                return Task.FromResult(0);
            });

        (await launcher.RunCommandAsync("/repo", Command)).Should().Be(0);

        captured!.FileName.Should().Be("/usr/bin/gnome-terminal");
        captured.WorkingDirectory.Should().Be("/repo");
        captured.ArgumentList.Take(3).Should().Equal("--wait", "--working-directory=/repo", "--");
        string[] wrapped = [.. captured.ArgumentList.Skip(3)];
        wrapped[..2].Should().Equal("sh", "-c");
        wrapped[2].Should().Contain("\"$@\"", "the program is run without shell interpretation of its arguments");
        wrapped[3].Should().Be("sh");
        wrapped[^Command.Length..].Should().Equal(Command);
    }

    [TestCase(new[] { "x-terminal-emulator", "ptyxis", "gnome-terminal", "xterm" }, "x-terminal-emulator")]
    [TestCase(new[] { "xterm", "konsole", "gnome-terminal", "ptyxis" }, "ptyxis")]
    [TestCase(new[] { "xterm", "konsole", "gnome-terminal" }, "gnome-terminal")]
    [TestCase(new[] { "xterm", "konsole", "kgx" }, "kgx")]
    [TestCase(new[] { "xterm" }, "xterm")]
    public async Task RunCommandAsync_should_pick_the_first_known_terminal_when_TERMINAL_is_not_set(string[] installed, string expected)
    {
        string? started = null;
        TerminalLauncher launcher = CreateLauncher(
            environment: _ => null,
            installed: installed,
            runProcess: (startInfo, _) =>
            {
                started = Path.GetFileName(startInfo.FileName);
                return Task.FromResult(0);
            });

        await launcher.RunCommandAsync("/repo", Command);

        started.Should().Be(expected);
    }

    [Test]
    public async Task RunCommandAsync_should_fall_back_to_the_known_terminals_when_TERMINAL_is_not_installed()
    {
        string? started = null;
        TerminalLauncher launcher = CreateLauncher(
            environment: name => name == "TERMINAL" ? "not-installed-terminal" : null,
            installed: ["ptyxis"],
            runProcess: (startInfo, _) =>
            {
                started = startInfo.FileName;
                return Task.FromResult(0);
            });

        await launcher.RunCommandAsync("/repo", Command);

        started.Should().Be("/usr/bin/ptyxis");
    }

    [Test]
    public async Task RunCommandAsync_should_report_a_clear_error_when_no_terminal_is_found()
    {
        bool started = false;
        TerminalLauncher launcher = CreateLauncher(
            environment: name => name == "TERMINAL" ? "missing-terminal" : null,
            installed: [],
            runProcess: (_, _) =>
            {
                started = true;
                return Task.FromResult(0);
            });

        Func<Task> run = () => launcher.RunCommandAsync("/repo", Command);

        InteractiveTerminalUnavailableException exception = (await run.Should().ThrowAsync<InteractiveTerminalUnavailableException>()).Which;
        exception.Message.Should().Contain("No terminal emulator was found")
            .And.Contain("missing-terminal")
            .And.Contain("TERMINAL")
            .And.Contain("ptyxis").And.Contain("gnome-terminal").And.Contain("kgx");
        started.Should().BeFalse();
    }

    [Test]
    public async Task RunCommandAsync_should_report_a_terminal_that_cannot_be_started()
    {
        TerminalLauncher launcher = CreateLauncher(
            environment: _ => null,
            installed: ["ptyxis"],
            runProcess: (_, _) => throw new System.ComponentModel.Win32Exception("exec format error"));

        Func<Task> run = () => launcher.RunCommandAsync("/repo", Command);

        (await run.Should().ThrowAsync<InteractiveTerminalUnavailableException>())
            .Which.Message.Should().Contain("/usr/bin/ptyxis").And.Contain("exec format error");
    }

    [TestCase(true)]
    [TestCase(false)]
    public async Task RunCommandAsync_should_refuse_platforms_other_than_Linux(bool windows)
    {
        TerminalLauncher launcher = new(_ => null, _ => "/bin/x", _ => { }, windows ? TerminalPlatform.Windows : TerminalPlatform.MacOS);

        Func<Task> run = () => launcher.RunCommandAsync("/repo", Command);

        await run.Should().ThrowAsync<InteractiveTerminalUnavailableException>();
    }

    [Test]
    public async Task A_terminal_that_blocks_until_the_command_has_finished_should_return_its_exit_code()
    {
        string terminal = WriteTerminalScript("xterm", """exec "$@" </dev/null""", skipArguments: 1);
        string output = Path.Combine(_directory, "out.txt");
        TerminalLauncher launcher = CreateLauncherFor(terminal);

        int exitCode = await launcher.RunCommandAsync(_directory, ["sh", "-c", $"echo ran-in-$(basename \"$PWD\") > '{output}'"]);

        exitCode.Should().Be(0);
        File.ReadAllText(output).Trim().Should().Be($"ran-in-{Path.GetFileName(_directory)}");
    }

    [Test]
    public async Task A_failing_command_should_keep_the_window_open_until_input_and_report_its_exit_code()
    {
        string terminal = WriteTerminalScript("xterm", """exec "$@" </dev/null""", skipArguments: 1);
        TerminalLauncher launcher = CreateLauncherFor(terminal);

        int exitCode = await launcher.RunCommandAsync(_directory, ["sh", "-c", "exit 3"]);

        exitCode.Should().Be(3);
    }

    [Test]
    public async Task A_terminal_that_returns_immediately_should_still_be_waited_for_until_the_command_finishes()
    {
        string terminal = WriteTerminalScript("detaching-terminal", """( "$@" </dev/null >/dev/null 2>&1 & )""", skipArguments: 1);
        string output = Path.Combine(_directory, "late.txt");
        TerminalLauncher launcher = CreateLauncherFor(terminal);

        Stopwatch stopwatch = Stopwatch.StartNew();
        int exitCode = await launcher.RunCommandAsync(_directory, ["sh", "-c", $"sleep 1; echo done > '{output}'; exit 5"]);

        exitCode.Should().Be(5);
        File.Exists(output).Should().BeTrue("the launcher must not complete before the command has finished");
        stopwatch.Elapsed.Should().BeGreaterThan(TimeSpan.FromMilliseconds(900));
    }

    [Test]
    public async Task Closing_the_window_of_a_detached_terminal_should_end_the_wait()
    {
        string terminal = WriteTerminalScript("detaching-terminal", """( "$@" </dev/null >/dev/null 2>&1 & )""", skipArguments: 1);
        TerminalLauncher launcher = CreateLauncherFor(terminal);

        // killing the wrapper shell (the parent of the command) like closing the terminal window would
        Task<int> run = launcher.RunCommandAsync(_directory, ["sh", "-c", "kill -9 $PPID"]);

        (await run.WaitAsync(TimeSpan.FromSeconds(20))).Should().Be(0);
    }

    [Test]
    public async Task A_terminal_that_never_runs_the_command_should_not_hang_forever()
    {
        string terminal = WriteTerminalScript("detaching-terminal", "exit 0", skipArguments: 0);
        TerminalLauncher launcher = CreateLauncherFor(terminal, startupGrace: TimeSpan.FromMilliseconds(300));

        int exitCode = await launcher.RunCommandAsync(_directory, ["sh", "-c", "true"]).WaitAsync(TimeSpan.FromSeconds(20));

        exitCode.Should().NotBe(0);
    }

    [Test]
    public async Task Cancelling_should_stop_waiting_for_a_detached_terminal()
    {
        string terminal = WriteTerminalScript("detaching-terminal", """( "$@" </dev/null >/dev/null 2>&1 & )""", skipArguments: 1);
        TerminalLauncher launcher = CreateLauncherFor(terminal);
        using CancellationTokenSource cancellation = new(TimeSpan.FromMilliseconds(500));

        Func<Task> run = () => launcher.RunCommandAsync(_directory, ["sleep", "2"], cancellation.Token);

        await run.Should().ThrowAsync<OperationCanceledException>();
    }

    [TestCase(true)]
    [TestCase(false)]
    public async Task Interactive_add_and_reset_should_run_git_in_the_terminal_in_the_working_directory(bool add)
    {
        GitModule module = CreateModule();
        string? workingDirectory = null;
        string[]? commandLine = null;
        GitModule.InteractiveTerminalRunner = (directory, command, _) =>
        {
            workingDirectory = directory;
            commandLine = [.. command];
            return Task.FromResult(0);
        };
        GitItemStatus file = new("sub dir/file.txt");

        bool success = add ? await module.AddInteractiveAsync(file) : await module.ResetInteractiveAsync(file);

        success.Should().BeTrue();
        Path.TrimEndingDirectorySeparator(workingDirectory!).Should().Be(_directory);
        commandLine.Should().NotBeNull();
        commandLine![0].Should().Be(module.GitExecutable.Command);
        commandLine[1..].Should().Equal(add
            ? ["add", "--patch", "--", "sub dir/file.txt"]
            : ["checkout", "-p", "--", "sub dir/file.txt"]);
    }

    [Test]
    public async Task Interactive_add_should_report_a_failed_git_command()
    {
        GitModule module = CreateModule();
        GitModule.InteractiveTerminalRunner = (_, _, _) => Task.FromResult(1);

        (await module.AddInteractiveAsync(new GitItemStatus("file.txt"))).Should().BeFalse();
    }

    [TestCase(true)]
    [TestCase(false)]
    public async Task Interactive_add_and_reset_should_fail_with_a_clear_error_when_the_host_has_no_terminal_launcher(bool add)
    {
        GitModule module = CreateModule();
        GitModule.InteractiveTerminalRunner = null;

        Func<Task<bool>> run = () => add ? module.AddInteractiveAsync(new GitItemStatus("file.txt")) : module.ResetInteractiveAsync(new GitItemStatus("file.txt"));

        (await run.Should().ThrowAsync<InteractiveTerminalUnavailableException>())
            .Which.Message.Should().Contain("needs a terminal emulator");
    }

    private static TerminalLauncher CreateLauncher(
        Func<string, string?> environment,
        string[] installed,
        Func<ProcessStartInfo, CancellationToken, Task<int>> runProcess)
        => new(
            environment,
            executable => installed.Contains(executable) ? $"/usr/bin/{executable}" : null,
            _ => { },
            TerminalPlatform.Linux,
            runProcess: runProcess);

    private static TerminalLauncher CreateLauncherFor(string terminalScript, TimeSpan? startupGrace = null)
        => new(
            name => name == "TERMINAL" ? terminalScript : null,
            executable => executable == terminalScript ? terminalScript : null,
            _ => { },
            TerminalPlatform.Linux,
            pollInterval: TimeSpan.FromMilliseconds(20),
            startupGrace: startupGrace);

    /// <summary>
    ///  Writes a fake terminal emulator that skips the given leading arguments (for example "-e") and then runs the body.
    ///  It is named like a real terminal so that the matching command line is used.
    /// </summary>
    private string WriteTerminalScript(string name, string body, int skipArguments)
    {
        string directory = Path.Combine(_directory, "bin", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, name);
        File.WriteAllText(path, $"#!/bin/sh\nshift {skipArguments}\n{body}\n");
        if (!OperatingSystem.IsWindows())
        {
            File.SetUnixFileMode(path, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
        }

        return path;
    }

    private GitModule CreateModule()
    {
        ServiceContainer serviceContainer = new();
        GitExtUtils.ServiceContainerRegistry.RegisterServices(serviceContainer);
        serviceContainer.AddService<GitCommands.Git.IGitDirectoryResolver>(new GitCommands.Git.GitDirectoryResolver(new System.IO.Abstractions.FileSystem()));
        GitCommands.ServiceContainerRegistry.RegisterServices(serviceContainer);
        return new GitModule(serviceContainer.GetRequiredService<IGitExecutorProvider>(), _directory);
    }
}
