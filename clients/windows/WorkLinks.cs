using System.Security.Cryptography;
using System.Text;

namespace Moa.Work;

internal static class WorkLinks
{
    public const string Origin = "https://moa.qaredi.com";
    public const string Home = Origin + "/community/";
    public const string Mine = Home + "my-tasks";
    public const string Inbox = Home + "inbox";

    public static bool Trusted(string? url) => Uri.TryCreate(url, UriKind.Absolute, out var uri)
        && uri.Scheme == Uri.UriSchemeHttps && uri.IsDefaultPort && uri.UserInfo.Length == 0
        && uri.IdnHost.Equals("moa.qaredi.com", StringComparison.OrdinalIgnoreCase);

    public static bool Community(string? url) => Trusted(url)
        && new Uri(url!).AbsolutePath.StartsWith("/community/", StringComparison.Ordinal);

    public static string Target(Guid? page, bool comments) => page.HasValue
        ? Mine + "?task=" + page.Value.ToString("D") + (comments ? "&focus=comments" : "")
        : Inbox;

    public static string AccountKey(string user) =>
        Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(user)));
}
