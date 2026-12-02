using Microsoft.Win32;
using System.Security;

namespace Moa.Work;

internal static class ProtocolRegistrar
{
    private const string ClassesPath = @"Software\Classes\" + WorkLinks.Scheme;

    public static string FormatCommand(string exePath) => $"\"{exePath}\" \"%1\"";

    public static bool IsRegistered()
    {
        try
        {
            using var root = Registry.CurrentUser.OpenSubKey(ClassesPath);
            if (root == null || root.GetValue("URL Protocol") == null) return false;
            using var cmd = root.OpenSubKey(@"shell\open\command");
            string? val = cmd?.GetValue(null) as string;
            return !string.IsNullOrWhiteSpace(val) && val.Contains("MoaWork.exe", StringComparison.OrdinalIgnoreCase);
        }
        catch (Exception ex) when (ex is SecurityException or UnauthorizedAccessException or IOException)
        {
            return false;
        }
    }

    public static bool Register(string exePath)
    {
        if (string.IsNullOrWhiteSpace(exePath)) return false;
        try
        {
            using var root = Registry.CurrentUser.CreateSubKey(ClassesPath);
            if (root == null) return false;
            root.SetValue(null, "URL:MOA Work Protocol");
            root.SetValue("URL Protocol", "");
            using (var icon = root.CreateSubKey("DefaultIcon"))
                icon?.SetValue(null, exePath + ",0");
            using (var command = root.CreateSubKey(@"shell\open\command"))
                command?.SetValue(null, FormatCommand(exePath));
            return true;
        }
        catch (Exception ex) when (ex is SecurityException or UnauthorizedAccessException or IOException)
        {
            return false;
        }
    }

    public static bool Unregister()
    {
        try
        {
            Registry.CurrentUser.DeleteSubKeyTree(ClassesPath, throwOnMissingSubKey: false);
            return true;
        }
        catch (Exception ex) when (ex is SecurityException or UnauthorizedAccessException or IOException)
        {
            return false;
        }
    }
}
