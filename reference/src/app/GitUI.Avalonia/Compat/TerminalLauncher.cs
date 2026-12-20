using System.Diagnostics;
using System.Globalization;
using GitCommands;

namespace GitUI.Compat;

internal interface ITerminalLauncher
{
    void Launch(string workingDirectory);

    void LaunchShell(string workingDirectory, string executablePath);
}

internal sealed class TerminalLauncher : ITerminalLauncher
{
    private static Action<ProcessStartInfo> _startDefaultProcess = startInfo => Process.Start(startInfo);
    private readonly Func<string, string?> _getEnvironmentVariable;
    private readonly Func<bool> _isFlatpak;
    private readonly Func<string, string?> _resolveExecutable;
    private readonly Action<ProcessStartInfo> _startProcess;
    private readonly Func<string, LocatedTool?> _locateTool;
    private readonly TerminalPlatform _platform;
    private readonly Func<ProcessStartInfo, CancellationToken, Task<int>> _runProcess;
    private readonly TimeSpan _pollInterval;
    private readonly TimeSpan _startupGrace;

    /// <summary>
    ///  Terminals tried, in this order, after $TERMINAL when running a command that must be waited for.
    ///  x-terminal-emulator is the system-configured default on Debian-based systems.
    /// </summary>
    internal static readonly string[] CommandTerminals =
    [
        "x-terminal-emulator", "ptyxis", "gnome-terminal", "kgx", "konsole", "xfce4-terminal", "alacritty", "kitty", "foot", "xterm",
    ];

    // Runs as: sh -c <script> sh <pidFile> <doneFile> <program> <arguments...>
    // The pid and done files let the launcher wait even for terminals that return as soon as they have handed the
    // command to an already running instance. When the program fails the terminal stays open until Enter is pressed,
    // otherwise git's error would vanish together with the window.
    private const string WaitScript = """
        pid="$1"; done="$2"; shift 2
        [ -n "$pid" ] && printf '%s' "$$" > "$pid"
        "$@"; status=$?
        if [ "$status" -ne 0 ]; then printf '\n%s exited with status %s. Press Enter to close.' "$1" "$status"; read -r _; fi
        if [ -n "$done" ]; then printf '%s' "$status" > "$done.tmp" && mv "$done.tmp" "$done"; fi
        exit "$status"
        """;

    public TerminalLauncher()
        : this(
            Environment.GetEnvironmentVariable,
            ResolveExecutable,
            _startDefaultProcess,
            GetCurrentPlatform(),
            FlatpakEnvironment.IsFlatpak,
            executable => PlatformToolLocator.Current.Find(executable))
    {
    }

    internal TerminalLauncher(
        Func<string, string?> getEnvironmentVariable,
        Func<string, string?> resolveExecutable,
        Action<ProcessStartInfo> startProcess,
        TerminalPlatform platform,
        Func<bool>? isFlatpak = null,
        Func<string, LocatedTool?>? locateTool = null,
        Func<ProcessStartInfo, CancellationToken, Task<int>>? runProcess = null,
        TimeSpan? pollInterval = null,
        TimeSpan? startupGrace = null)
    {
        _runProcess = runProcess ?? RunProcessAsync;
        _pollInterval = pollInterval ?? TimeSpan.FromMilliseconds(250);
        _startupGrace = startupGrace ?? TimeSpan.FromSeconds(30);
        _getEnvironmentVariable = getEnvironmentVariable;
        _isFlatpak = isFlatpak ?? (() => false);
        _resolveExecutable = resolveExecutable;
        _startProcess = startProcess;
        _locateTool = locateTool ?? (_ => null);
        _platform = platform;
    }

    public void Launch(string workingDirectory)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(workingDirectory);

        ProcessStartInfo startInfo = CreateStartInfo(workingDirectory);
        _startProcess(startInfo);
    }

    public void LaunchShell(string workingDirectory, string executablePath)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(workingDirectory);
        ArgumentException.ThrowIfNullOrWhiteSpace(executablePath);
        if (_platform != TerminalPlatform.Windows)
        {
            throw new PlatformNotSupportedException("A shell executable cannot open a graphical terminal on this platform.");
        }

        // throwOnErrorExit would redirect the output
        _startProcess(new ProcessStartInfo
        {
            FileName = executablePath,
            WorkingDirectory = workingDirectory,
            UseShellExecute = false,
        });
    }

    /// <summary>
    ///  Runs a program in the user's terminal emulator (Linux) and completes once the program has finished and the
    ///  terminal window was closed (or earlier for terminals that stay open). Used for git's interactive prompts.
    /// </summary>
    /// <param name="workingDirectory">The working directory of the program.</param>
    /// <param name="command">The program followed by its arguments; passed on without shell interpretation.</param>
    /// <param name="cancellationToken">Stops waiting; the terminal is left alone.</param>
    /// <returns>The exit code of the program.</returns>
    /// <exception cref="InteractiveTerminalUnavailableException">No terminal emulator was found or it could not be started.</exception>
    public async Task<int> RunCommandAsync(string workingDirectory, IReadOnlyList<string> command, CancellationToken cancellationToken = default)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(workingDirectory);
        ArgumentNullException.ThrowIfNull(command);
        if (command.Count == 0)
        {
            throw new ArgumentException("A command is required.", nameof(command));
        }

        if (_platform != TerminalPlatform.Linux)
        {
            throw new InteractiveTerminalUnavailableException("Interactive Git commands can only be run in a terminal emulator on Linux.");
        }

        LocatedTool terminal = FindCommandTerminal();

        // A sandboxed process cannot share files with the host terminal.
        bool canUseMarkerFiles = !_isFlatpak();
        string? markerDirectory = canUseMarkerFiles
            ? Path.Combine(Path.GetTempPath(), $"gitext-terminal-{Guid.NewGuid():N}")
            : null;
        string pidFile = markerDirectory is null ? string.Empty : Path.Combine(markerDirectory, "pid");
        string doneFile = markerDirectory is null ? string.Empty : Path.Combine(markerDirectory, "done");
        try
        {
            if (markerDirectory is not null)
            {
                Directory.CreateDirectory(markerDirectory);
            }

            List<string> wrapped = ["sh", "-c", WaitScript, "sh", pidFile, doneFile, .. command];
            TerminalCommandLine commandLine = BuildCommandLine(terminal, workingDirectory, wrapped);
            ProcessStartInfo startInfo = new()
            {
                FileName = commandLine.FileName,
                UseShellExecute = false,
                WorkingDirectory = workingDirectory,
            };
            foreach (string argument in commandLine.Arguments)
            {
                startInfo.ArgumentList.Add(argument);
            }

            SanitizeLinuxEnvironment(startInfo.Environment);
            if (_isFlatpak())
            {
                FlatpakHost.ForwardToHost(startInfo);
            }

            int exitCode;
            try
            {
                exitCode = await _runProcess(startInfo, cancellationToken);
            }
            catch (Exception ex) when (ex is System.ComponentModel.Win32Exception or IOException or InvalidOperationException)
            {
                throw new InteractiveTerminalUnavailableException(
                    $"The terminal emulator '{commandLine.FileName}' could not be started: {ex.Message}", ex);
            }

            if (markerDirectory is null || (commandLine.WaitsForExit && !File.Exists(pidFile)))
            {
                return exitCode;
            }

            return await WaitForMarkerAsync(pidFile, doneFile, exitCode, cancellationToken);
        }
        finally
        {
            if (markerDirectory is not null)
            {
                try
                {
                    Directory.Delete(markerDirectory, recursive: true);
                }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
                {
                    // best effort, it is a temp folder
                }
            }
        }
    }

    private async Task<int> WaitForMarkerAsync(string pidFile, string doneFile, int terminalExitCode, CancellationToken cancellationToken)
    {
        // The terminal process has returned. Either it ran the program to completion (it blocks until its window
        // closes) or it only forwarded the command to an already running instance.
        DateTime startupDeadline = DateTime.UtcNow + _startupGrace;
        while (true)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (TryReadStatus(doneFile, out int status))
            {
                return status;
            }

            if (File.Exists(pidFile))
            {
                // The wrapper was killed (the window was closed) without writing the done file.
                if (!int.TryParse(File.ReadAllText(pidFile), NumberStyles.Integer, CultureInfo.InvariantCulture, out int pid)
                    || !Directory.Exists($"/proc/{pid}"))
                {
                    return TryReadStatus(doneFile, out status) ? status : terminalExitCode;
                }
            }
            else if (DateTime.UtcNow >= startupDeadline)
            {
                // The command never started: the terminal failed to run it.
                return terminalExitCode != 0 ? terminalExitCode : 1;
            }

            await Task.Delay(_pollInterval, cancellationToken);
        }

        static bool TryReadStatus(string doneFile, out int status)
        {
            status = 0;
            return File.Exists(doneFile)
                && int.TryParse(File.ReadAllText(doneFile), NumberStyles.Integer, CultureInfo.InvariantCulture, out status);
        }
    }

    internal sealed record TerminalCommandLine(string FileName, IReadOnlyList<string> Arguments, bool WaitsForExit);

    /// <summary>
    ///  Builds the command line that makes the given terminal run <paramref name="command"/> in
    ///  <paramref name="workingDirectory"/> and, where the terminal supports it, not return before it has finished.
    /// </summary>
    internal static TerminalCommandLine BuildCommandLine(LocatedTool terminal, string workingDirectory, IReadOnlyList<string> command)
    {
        List<string> arguments = [.. terminal.PrefixArguments];
        bool waitsForExit = true;
        switch (GetTerminalName(terminal))
        {
            case "ptyxis":
                // A command after "--" implies single-instance mode, so the process lives as long as the window.
                arguments.AddRange(["--working-directory", workingDirectory, "--", .. command]);
                break;

            case "gnome-terminal":
                arguments.AddRange(["--wait", $"--working-directory={workingDirectory}", "--", .. command]);
                break;

            case "kgx":
                // GNOME Console does not implement "--wait" yet, completion is detected with the marker files.
                arguments.AddRange(["--working-directory", workingDirectory, "-e", string.Join(' ', command.Select(ShellQuote))]);
                waitsForExit = false;
                break;

            case "konsole":
                arguments.AddRange(["--nofork", "--workdir", workingDirectory, "-e", .. command]);
                break;

            case "xfce4-terminal":
                arguments.AddRange(["--disable-server", $"--working-directory={workingDirectory}", "-x", .. command]);
                break;

            case "alacritty":
                arguments.AddRange(["--working-directory", workingDirectory, "-e", .. command]);
                break;

            case "kitty":
                arguments.AddRange(["--directory", workingDirectory, .. command]);
                break;

            case "foot":
                arguments.AddRange([$"--working-directory={workingDirectory}", .. command]);
                break;

            case "xterm":
                arguments.AddRange(["-e", .. command]);
                break;

            default:
                // x-terminal-emulator and an unknown $TERMINAL: the common "-e program arguments" convention,
                // without knowing whether the terminal returns early.
                arguments.AddRange(["-e", .. command]);
                waitsForExit = false;
                break;
        }

        return new TerminalCommandLine(terminal.Executable, arguments, waitsForExit);
    }

    private static string GetTerminalName(LocatedTool terminal)
        => terminal.PrefixArguments.SequenceEqual(["run", "org.kde.konsole"])
            ? "konsole"
            : Path.GetFileName(terminal.Executable);

    private static string ShellQuote(string argument)
        => "'" + argument.Replace("'", "'\\''", StringComparison.Ordinal) + "'";

    private LocatedTool FindCommandTerminal()
    {
        string? configuredTerminal = _getEnvironmentVariable("TERMINAL");
        if (!string.IsNullOrWhiteSpace(configuredTerminal))
        {
            try
            {
                return FindRequiredTool(configuredTerminal);
            }
            catch (FileNotFoundException)
            {
                // fall back to the known terminals
            }
        }

        try
        {
            return FindRequiredTool(CommandTerminals);
        }
        catch (FileNotFoundException ex)
        {
            throw new InteractiveTerminalUnavailableException(
                "No terminal emulator was found to run the interactive Git command. "
                + (string.IsNullOrWhiteSpace(configuredTerminal) ? string.Empty : $"The TERMINAL environment variable ('{configuredTerminal}') does not name an executable. ")
                + $"Set the TERMINAL environment variable to your terminal or install one of: {string.Join(", ", CommandTerminals)}.",
                ex);
        }
    }

    private static async Task<int> RunProcessAsync(ProcessStartInfo startInfo, CancellationToken cancellationToken)
    {
        using Process process = Process.Start(startInfo)
            ?? throw new InvalidOperationException($"'{startInfo.FileName}' did not start.");
        await process.WaitForExitAsync(cancellationToken);
        return process.ExitCode;
    }

    private ProcessStartInfo CreateStartInfo(string workingDirectory)
    {
        ProcessStartInfo startInfo = new()
        {
            UseShellExecute = false,
            WorkingDirectory = workingDirectory,
        };

        switch (_platform)
        {
            case TerminalPlatform.Windows:
                startInfo.FileName = FindRequiredExecutable("wt.exe", "cmd.exe");
                if (startInfo.FileName.EndsWith("wt.exe", StringComparison.OrdinalIgnoreCase))
                {
                    startInfo.ArgumentList.Add("-d");
                    startInfo.ArgumentList.Add(workingDirectory);
                }

                break;

            case TerminalPlatform.MacOS:
                startInfo.FileName = FindRequiredExecutable("open");
                startInfo.ArgumentList.Add("-a");
                startInfo.ArgumentList.Add("Terminal");
                startInfo.ArgumentList.Add(workingDirectory);
                break;

            default:
                string? configuredTerminal = _getEnvironmentVariable("TERMINAL");
                if (!string.IsNullOrWhiteSpace(configuredTerminal))
                {
                    SetTerminal(FindRequiredTool(configuredTerminal));
                }
                else if (_resolveExecutable("xdg-terminal-exec") is string desktopTerminalLauncher)
                {
                    startInfo.FileName = desktopTerminalLauncher;
                    startInfo.ArgumentList.Add($"--dir={workingDirectory}");
                }
                else
                {
                    SetTerminal(FindRequiredTool("x-terminal-emulator", "gnome-terminal", "konsole", "xterm"));
                }

                SanitizeLinuxEnvironment(startInfo.Environment);
                if (_isFlatpak())
                {
                    FlatpakHost.ForwardToHost(startInfo);
                }

                break;
        }

        return startInfo;

        void SetTerminal(LocatedTool tool)
        {
            startInfo.FileName = tool.Executable;
            foreach (string argument in tool.PrefixArguments)
            {
                startInfo.ArgumentList.Add(argument);
            }

            if (tool.PrefixArguments.SequenceEqual(["run", "org.kde.konsole"]))
            {
                startInfo.ArgumentList.Add("--workdir");
                startInfo.ArgumentList.Add(workingDirectory);
            }
        }
    }

    internal static void SanitizeLinuxEnvironment(IDictionary<string, string?> environment)
    {
        string[] snapVariables = [.. environment.Keys.Where(key => key == "SNAP" || key.StartsWith("SNAP_", StringComparison.Ordinal))];
        foreach (string variable in snapVariables)
        {
            environment.Remove(variable);
        }

        string[] toolkitVariables =
        [
            "GDK_PIXBUF_MODULE_FILE",
            "GIO_MODULE_DIR",
            "GI_TYPELIB_PATH",
            "GTK_EXE_PREFIX",
            "GTK_IM_MODULE_FILE",
            "GTK_PATH",
            "LD_LIBRARY_PATH",
        ];
        foreach (string variable in toolkitVariables)
        {
            if (environment.TryGetValue(variable, out string? value)
                && value?.Contains("/snap/", StringComparison.Ordinal) is true)
            {
                environment.Remove(variable);
            }
        }

        RestoreOriginal("XDG_CONFIG_DIRS");
        RestoreOriginal("XDG_DATA_DIRS");

        void RestoreOriginal(string variable)
        {
            string originalVariable = $"{variable}_VSCODE_SNAP_ORIG";
            if (environment.Remove(originalVariable, out string? originalValue))
            {
                environment[variable] = originalValue;
            }
        }
    }

    private string FindRequiredExecutable(params string[] candidates)
        => FindRequiredTool(candidates).Executable;

    private LocatedTool FindRequiredTool(params string[] candidates)
    {
        foreach (string candidate in candidates)
        {
            string? executable = _resolveExecutable(candidate);
            if (executable is not null)
            {
                return new LocatedTool(executable, []);
            }
        }

        foreach (string candidate in candidates)
        {
            if (_locateTool(candidate) is LocatedTool tool)
            {
                return tool;
            }
        }

        throw new FileNotFoundException($"No supported terminal executable was found ({string.Join(", ", candidates)}).");
    }

    private static string? ResolveExecutable(string executable)
    {
        if (FlatpakEnvironment.IsFlatpak())
        {
            return FlatpakHost.Default.ResolveExecutable(executable);
        }

        if (Path.IsPathRooted(executable) || executable.Contains(Path.DirectorySeparatorChar))
        {
            return File.Exists(executable) ? executable : null;
        }

        string[] searchDirectories = (Environment.GetEnvironmentVariable("PATH") ?? string.Empty)
            .Split(Path.PathSeparator, StringSplitOptions.RemoveEmptyEntries);
        return searchDirectories
            .Select(directory => Path.Combine(directory, executable))
            .FirstOrDefault(File.Exists);
    }

    private static TerminalPlatform GetCurrentPlatform()
        => OperatingSystem.IsWindows() ? TerminalPlatform.Windows
            : OperatingSystem.IsMacOS() ? TerminalPlatform.MacOS
            : TerminalPlatform.Linux;

    // parity-scaffolding: keeps the normal launcher from opening desktop terminals in the test host.
    internal static class TestAccessor
    {
        internal static Action<ProcessStartInfo> StartDefaultProcess
        {
            set => _startDefaultProcess = value;
        }
    }
}

internal enum TerminalPlatform
{
    Linux,
    Windows,
    MacOS,
}
