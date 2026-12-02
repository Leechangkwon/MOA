using System.Text.Json;

namespace Moa.Work;

internal sealed class DesktopSettings
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web) { WriteIndented = true };

    public bool CloseToTray { get; set; } = true;
    public bool NotificationsEnabled { get; set; } = true;
    public bool PauseNotificationsDuringFocus { get; set; } = true;
    public bool FocusAlwaysOnTop { get; set; } = false;
    public int FocusMinutes { get; set; } = 25;
    public double ZoomFactor { get; set; } = 1.0;
    public bool AutoRegisterProtocol { get; set; } = true;
    public bool Maximized { get; set; } = false;
    public int? WindowX { get; set; }
    public int? WindowY { get; set; }
    public int WindowWidth { get; set; } = 1280;
    public int WindowHeight { get; set; } = 860;

    public static string DefaultPath => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "MoaWork",
        "settings.json");

    public static DesktopSettings Load(string? path = null)
    {
        string target = path ?? DefaultPath;
        try
        {
            if (!File.Exists(target)) return new DesktopSettings();
            var loaded = JsonSerializer.Deserialize<DesktopSettings>(File.ReadAllText(target), Json);
            if (loaded == null) return new DesktopSettings();
            loaded.Normalize();
            return loaded;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            return new DesktopSettings();
        }
    }

    public void Save(string? path = null)
    {
        Normalize();
        string target = path ?? DefaultPath;
        try
        {
            string? dir = Path.GetDirectoryName(target);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            File.WriteAllText(target, JsonSerializer.Serialize(this, Json));
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
        }
    }

    public void Normalize()
    {
        FocusMinutes = FocusMinutes is 15 or 25 or 50 ? FocusMinutes : 25;
        ZoomFactor = double.IsFinite(ZoomFactor) ? Math.Clamp(ZoomFactor, 0.5, 2.5) : 1.0;
        WindowWidth = Math.Max(700, WindowWidth);
        WindowHeight = Math.Max(500, WindowHeight);
    }

    public Rectangle ToRectangle(Rectangle primaryWorkingArea)
    {
        Normalize();
        int w = Math.Min(WindowWidth, Math.Max(700, primaryWorkingArea.Width));
        int h = Math.Min(WindowHeight, Math.Max(500, primaryWorkingArea.Height));
        int x = WindowX ?? primaryWorkingArea.Left + Math.Max(0, (primaryWorkingArea.Width - w) / 2);
        int y = WindowY ?? primaryWorkingArea.Top + Math.Max(0, (primaryWorkingArea.Height - h) / 2);
        return new Rectangle(x, y, w, h);
    }

    public void CaptureFrom(Rectangle bounds, bool maximized)
    {
        Maximized = maximized;
        if (!maximized && bounds.Width >= 700 && bounds.Height >= 500)
        {
            WindowX = bounds.X;
            WindowY = bounds.Y;
            WindowWidth = bounds.Width;
            WindowHeight = bounds.Height;
        }
    }
}

internal static class WindowBoundsHelper
{
    public static Rectangle EnsureVisible(Rectangle candidate, IReadOnlyList<Rectangle> workingAreas, Rectangle primaryArea)
    {
        int width = Math.Clamp(candidate.Width, 700, Math.Max(700, primaryArea.Width));
        int height = Math.Clamp(candidate.Height, 500, Math.Max(500, primaryArea.Height));
        var normalized = new Rectangle(candidate.X, candidate.Y, width, height);

        foreach (var area in workingAreas)
        {
            var overlap = Rectangle.Intersect(normalized, area);
            bool hasTitleBar = normalized.Top >= area.Top - 16 && normalized.Top <= area.Bottom - 48;
            if (overlap.Width >= 160 && overlap.Height >= 100 && hasTitleBar)
                return normalized;
        }

        int cx = primaryArea.Left + Math.Max(0, (primaryArea.Width - width) / 2);
        int cy = primaryArea.Top + Math.Max(0, (primaryArea.Height - height) / 2);
        return new Rectangle(cx, cy, width, height);
    }
}

internal sealed record HistoryEntry(string Url, string Title, DateTimeOffset VisitedAt);

internal sealed class TabHistory
{
    public const int MaxRecent = 15;
    public const int MaxClosed = 10;

    private readonly List<HistoryEntry> recent = [];
    private readonly List<HistoryEntry> closed = [];

    public string? AccountKey { get; private set; }
    public IReadOnlyList<HistoryEntry> Recent => recent;
    public int ClosedCount => closed.Count;

    public bool SwitchAccount(string? nextAccountKey)
    {
        if (string.Equals(AccountKey, nextAccountKey, StringComparison.Ordinal)) return false;
        recent.Clear();
        closed.Clear();
        AccountKey = nextAccountKey;
        return true;
    }

    public void Clear()
    {
        AccountKey = null;
        recent.Clear();
        closed.Clear();
    }

    public void RecordVisit(string? url, string? title, DateTimeOffset? at = null)
    {
        if (!WorkLinks.Community(url)) return;
        string canonical = new Uri(url!).AbsoluteUri;
        string cleanTitle = string.IsNullOrWhiteSpace(title) ? "모아 업무" : title.Trim();
        recent.RemoveAll(e => e.Url.Equals(canonical, StringComparison.Ordinal));
        recent.Insert(0, new HistoryEntry(canonical, cleanTitle, at ?? DateTimeOffset.UtcNow));
        if (recent.Count > MaxRecent) recent.RemoveRange(MaxRecent, recent.Count - MaxRecent);
    }

    public void RecordClosed(string? url, string? title)
    {
        if (!WorkLinks.Trusted(url)) return;
        string canonical = new Uri(url!).AbsoluteUri;
        string cleanTitle = string.IsNullOrWhiteSpace(title) ? "닫은 탭" : title.Trim();
        closed.Add(new HistoryEntry(canonical, cleanTitle, DateTimeOffset.UtcNow));
        if (closed.Count > MaxClosed) closed.RemoveAt(0);
    }

    public HistoryEntry? PopClosed()
    {
        if (closed.Count == 0) return null;
        var last = closed[^1];
        closed.RemoveAt(closed.Count - 1);
        return last;
    }
}
