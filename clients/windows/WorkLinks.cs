using System.Security.Cryptography;
using System.Text;

namespace Moa.Work;

internal static class WorkLinks
{
    public const string Origin = "https://moa.qaredi.com";
    public const string Home = Origin + "/community/";
    public const string Mine = Home + "my-tasks";
    public const string Inbox = Home + "inbox";
    public const string Scheme = "moawork";

    public static bool Trusted(string? url) => Uri.TryCreate(url, UriKind.Absolute, out var uri)
        && uri.Scheme == Uri.UriSchemeHttps && uri.IsDefaultPort && uri.UserInfo.Length == 0
        && uri.IdnHost.Equals("moa.qaredi.com", StringComparison.OrdinalIgnoreCase);

    public static bool Community(string? url)
    {
        if (!Trusted(url)) return false;
        string path = new Uri(url!).AbsolutePath;
        return path == "/community" || path.StartsWith("/community/", StringComparison.Ordinal);
    }

    public static string Target(Guid? page, bool comments) => page.HasValue
        ? Mine + "?task=" + page.Value.ToString("D") + (comments ? "&focus=comments" : "")
        : Inbox;

    public static string? BuildDeepLink(string? url) =>
        Trusted(url) ? Scheme + "://open?url=" + Uri.EscapeDataString(new Uri(url!).AbsoluteUri) : null;

    public static string? ParseLaunchTarget(string? raw)
    {
        if (string.IsNullOrWhiteSpace(raw)) return null;
        string trimmed = raw.Trim();
        if (trimmed.Length > 2048 || trimmed.Any(char.IsControl)) return null;
        if (!Uri.TryCreate(trimmed, UriKind.Absolute, out var uri) || uri.UserInfo.Length > 0) return null;

        if (uri.Scheme == Uri.UriSchemeHttps)
            return Trusted(uri.AbsoluteUri) ? uri.AbsoluteUri : null;

        if (!uri.Scheme.Equals(Scheme, StringComparison.OrdinalIgnoreCase)) return null;

        if (uri.Host.Equals("open", StringComparison.OrdinalIgnoreCase))
        {
            string? target = ExtractQueryParameter(uri.Query, "url");
            if (string.IsNullOrWhiteSpace(target) || target.Any(char.IsControl)) return null;
            return Trusted(target) ? new Uri(target).AbsoluteUri : null;
        }

        if (uri.Host.Equals("community", StringComparison.OrdinalIgnoreCase))
        {
            string suffix = uri.AbsolutePath == "/" ? "/" : uri.AbsolutePath;
            string candidate = Origin + "/community" + suffix + uri.Query + uri.Fragment;
            return Community(candidate) ? new Uri(candidate).AbsoluteUri : null;
        }

        return null;
    }

    public static string? ParseCommandLine(IEnumerable<string> args)
    {
        foreach (string arg in args)
        {
            if (string.IsNullOrWhiteSpace(arg) || arg.StartsWith("--", StringComparison.Ordinal)) continue;
            string? target = ParseLaunchTarget(arg);
            if (target != null) return target;
        }
        return null;
    }

    private static string? ExtractQueryParameter(string query, string key)
    {
        if (string.IsNullOrEmpty(query)) return null;
        string span = query[0] == '?' ? query[1..] : query;
        foreach (string part in span.Split('&', StringSplitOptions.RemoveEmptyEntries))
        {
            int eq = part.IndexOf('=');
            if (eq <= 0) continue;
            string name = Uri.UnescapeDataString(part[..eq]);
            if (name.Equals(key, StringComparison.Ordinal))
                return Uri.UnescapeDataString(part[(eq + 1)..]);
        }
        return null;
    }

    public static string AccountKey(string user) =>
        Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(user)));
}
