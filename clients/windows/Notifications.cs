using System.Text.Json.Serialization;
using Microsoft.Toolkit.Uwp.Notifications;

namespace Moa.Work;

internal sealed record Notice(long Id, bool Read, Guid? Page, bool Comments);
internal sealed record DesktopEvent(string Type, string? Request, string? User, Notice[]? Items);
internal sealed record AlertLink(string Account, long Id)
{
    public static AlertLink? Parse(string arguments)
    {
        var args = ToastArguments.Parse(arguments);
        if (args.TryGetValue("account", out var account) && account.Length == 64
            && account.All(Uri.IsHexDigit) && args.TryGetValue("event", out var raw)
            && long.TryParse(raw, out var id) && id > 0)
            return new(account, id);
        return null;
    }
}

internal sealed class NoticeFeed
{
    private string? account;
    private long latest;
    public void Reset() { account = null; latest = 0; }

    public IEnumerable<AlertLink> Update(string user, Notice[] rows)
    {
        var key = WorkLinks.AccountKey(user);
        var largest = rows.Select(n => n.Id).DefaultIfEmpty(0).Max();
        var alerts = key == account
            ? rows.Where(n => !n.Read && n.Id > latest).OrderByDescending(n => n.Id)
                .Take(3).Select(n => new AlertLink(key, n.Id)).ToArray()
            : [];
        latest = account == key ? Math.Max(latest, largest) : largest;
        account = key;
        return alerts;
    }

    public static string Resolve(AlertLink link, string user, Notice[] rows)
    {
        if (link.Account != WorkLinks.AccountKey(user)) return WorkLinks.Inbox;
        var row = rows.FirstOrDefault(n => n.Id == link.Id);
        return WorkLinks.Target(row?.Page, row?.Comments == true);
    }

    public static void Show(AlertLink link)
    {
        new ToastContentBuilder().AddArgument("account", link.Account)
            .AddArgument("event", link.Id.ToString(System.Globalization.CultureInfo.InvariantCulture))
            .AddText("모아 업무").AddText("새 업무 알림이 있습니다. 눌러서 확인하세요.")
            .Show();
    }
}
