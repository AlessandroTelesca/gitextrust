using System.Runtime.CompilerServices;

namespace GitExtensionsTests;

/// <summary>
/// Keeps the test process off the user's D-Bus session bus.
/// </summary>
/// <remarks>
/// Every test builds the production <c>App</c>, whose <c>LinuxWindowChrome.Install</c> opens a session-bus connection to
/// read the XDG settings portal, and the Linux launcher shell opens more. Over a full run that is hundreds of
/// connections to the real session bus, enough to exhaust the broker's file descriptors and take a desktop session down.
/// Production code treats a missing session address as "no bus" (<c>DBusAddress.Session</c> is null), so the tests
/// run without one; the D-Bus code paths are covered with fakes (<c>LinuxWindowChromeTests</c>, <c>LinuxLauncherShellTests</c>,
/// <c>FlatpakHostTests</c>), and the real bus is never needed.
/// </remarks>
internal static class NoSessionBusModuleInitializer
{
    internal const string SessionBusVariable = "DBUS_SESSION_BUS_ADDRESS";

#pragma warning disable CA2255 // The test assembly must clear the address before NUnit or Avalonia run anything.
    [ModuleInitializer]
    internal static void ClearSessionBusAddress() => Environment.SetEnvironmentVariable(SessionBusVariable, null);
#pragma warning restore CA2255
}
