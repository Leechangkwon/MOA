using Microsoft.Toolkit.Uwp.Notifications;

namespace Moa.Work;

internal sealed record Notice(long Id, bool Read, Guid? Page, bool Comments, string? Title = null);

internal sealed record TrayTask(Guid Id, string Title, string? Due, string Bucket, string? ProjectTitle = null, string? Status = null);

internal sealed record DesktopEvent(
    string Type,
    string? Request,
    string? User,
    Notice[]? Items,
    TrayTask[]? Tasks = null,
    bool Ok = true,
    Guid? CreatedId = null,
    string? Error = null,
    string? Url = null,
    string? Title = null);

internal sealed record AlertLink(string Account, long Id, bool IsPreview = false)
{
    public static AlertLink CreatePreview() => new("", 0, IsPreview: true);

    public static AlertLink? Parse(string arguments)
    {
        var args = ToastArguments.Parse(arguments);
        if (args.TryGetValue("preview", out var previewFlag) && previewFlag == "1")
            return CreatePreview();
        if (args.TryGetValue("account", out var account) && account.Length == 64
            && account.All(Uri.IsHexDigit) && args.TryGetValue("event", out var raw)
            && long.TryParse(raw, out var id) && id > 0)
            return new(account, id, IsPreview: false);
        return null;
    }
}

internal sealed class NoticeFeed
{
    private string? account;
    private long latest;
    private bool paused;

    public bool IsPaused => paused;
    public void SetPaused(bool value) => paused = value;
    public void Reset() { account = null; latest = 0; }

    public IEnumerable<AlertLink> Update(string user, Notice[] rows)
    {
        var key = WorkLinks.AccountKey(user);
        var largest = rows.Select(n => n.Id).DefaultIfEmpty(0).Max();
        if (account != key)
        {
            latest = largest;
            account = key;
            return [];
        }
        if (paused) return [];
        var alerts = rows.Where(n => !n.Read && n.Id > latest)
            .OrderByDescending(n => n.Id)
            .Take(3)
            .Select(n => new AlertLink(key, n.Id))
            .ToArray();
        latest = Math.Max(latest, largest);
        return alerts;
    }

    public static string Resolve(AlertLink link, string user, Notice[] rows)
    {
        if (link.IsPreview) return WorkLinks.Inbox;
        if (link.Account != WorkLinks.AccountKey(user)) return WorkLinks.Inbox;
        var row = rows.FirstOrDefault(n => n.Id == link.Id);
        return WorkLinks.Target(row?.Page, row?.Comments == true);
    }

    public static void Show(AlertLink link, string? taskTitle = null)
    {
        string body = string.IsNullOrWhiteSpace(taskTitle)
            ? "새 업무 알림이 있습니다. 눌러서 확인하세요."
            : taskTitle + " — 눌러서 확인하세요.";
        new ToastContentBuilder()
            .AddArgument("account", link.Account)
            .AddArgument("event", link.Id.ToString(System.Globalization.CultureInfo.InvariantCulture))
            .AddText("모아 업무")
            .AddText(body)
            .Show();
    }

    public static void ShowPreview()
    {
        new ToastContentBuilder()
            .AddArgument("preview", "1")
            .AddText("모아 업무 · 알림 미리 보기")
            .AddText("Windows 업무 알림이 정상적으로 표시됩니다.")
            .Show();
    }

    public static void ClearOsHistory()
    {
        try { ToastNotificationManagerCompat.History.Clear(); }
        catch { }
    }
}
