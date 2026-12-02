using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;
using System.Diagnostics;
using System.Text.Json;

namespace Moa.Work;

internal sealed class WorkPage : UserControl
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);
    private readonly WebView2 view = new() { Dock = DockStyle.Fill };
    private readonly Panel offlinePanel = new()
    {
        Dock = DockStyle.Fill,
        Visible = false,
        BackColor = Color.FromArgb(247, 248, 250),
        Padding = new Padding(40),
    };
    private readonly Label offlineTitle = new()
    {
        AutoSize = true,
        Font = new Font("맑은 고딕", 14, FontStyle.Bold),
        ForeColor = Color.FromArgb(30, 34, 42),
        Text = "모아에 연결할 수 없습니다",
    };
    private readonly Label offlineDetail = new()
    {
        AutoSize = true,
        MaximumSize = new Size(560, 0),
        Font = new Font("맑은 고딕", 9.5f),
        ForeColor = Color.FromArgb(90, 98, 110),
        Padding = new Padding(0, 8, 0, 16),
    };
    private readonly Label message = new() { AutoSize = true, Padding = new Padding(10, 8, 4, 0) };
    private readonly FlowLayoutPanel error = new()
    {
        Dock = DockStyle.Top,
        Height = 46,
        Visible = false,
        BackColor = Color.FromArgb(255, 243, 224),
    };
    private readonly Task<CoreWebView2Environment> environment;
    private readonly bool quick;
    private string destination;
    private string? returnTarget;
    private string? request;
    private DateTime requestAt;
    private double zoomFactor = 1.0;
    private bool requiresReturn;
    private bool started;

    public string? Address => view.Source?.AbsoluteUri;
    public string Destination => destination;
    public string Caption => view.CoreWebView2?.DocumentTitle ?? "";
    public string? WebViewVersion => view.CoreWebView2?.Environment.BrowserVersionString;
    public event Action? TitleChanged;
    public event Action? AddressChanged;
    public event Action? ComposerClosed;
    public event Action? SignedOut;
    public event Action<DesktopEvent>? FeedResult;
    public event Action<DesktopEvent>? TrayActionResult;
    public event Action<string>? OpenTab;
    public event Action<WorkPage>? Ready;
    public event Action<Exception>? StartFailed;

    public WorkPage(Task<CoreWebView2Environment> environment, string url, bool quick = false, double initialZoom = 1.0)
    {
        this.environment = environment;
        this.quick = quick;
        destination = url;
        zoomFactor = Math.Clamp(initialZoom, 0.5, 2.5);

        var retry = new Button { Text = "다시 시도", AutoSize = true };
        retry.Click += (_, _) => { if (view.CoreWebView2 != null) Navigate(destination); else Start(); };
        error.Controls.Add(message);
        error.Controls.Add(retry);

        var offlineBox = new FlowLayoutPanel
        {
            FlowDirection = FlowDirection.TopDown,
            WrapContents = false,
            AutoSize = true,
            Location = new Point(48, 48),
        };
        var offlineButtons = new FlowLayoutPanel { AutoSize = true, FlowDirection = FlowDirection.LeftToRight };
        var retryMain = new Button { Text = "다시 연결 시도", AutoSize = true, Padding = new Padding(12, 6, 12, 6) };
        retryMain.Click += (_, _) => RetryConnection();
        var goHome = new Button { Text = "업무 홈 열기", AutoSize = true, Padding = new Padding(12, 6, 12, 6) };
        goHome.Click += (_, _) => Navigate(WorkLinks.Home);
        offlineButtons.Controls.Add(retryMain);
        offlineButtons.Controls.Add(goHome);
        offlineBox.Controls.Add(offlineTitle);
        offlineBox.Controls.Add(offlineDetail);
        offlineBox.Controls.Add(offlineButtons);
        offlinePanel.Controls.Add(offlineBox);

        Controls.Add(view);
        Controls.Add(offlinePanel);
        Controls.Add(error);
        error.BringToFront();
    }

    public async void Start()
    {
        if (started) return;
        started = true;
        try
        {
            await view.EnsureCoreWebView2Async(await environment);
            if (IsDisposed) return;
            view.ZoomFactor = zoomFactor;
            var core = view.CoreWebView2;
            core.Settings.AreHostObjectsAllowed = false;
            core.Settings.IsStatusBarEnabled = false;
            core.Settings.AreDevToolsEnabled = false;
            core.NavigationStarting += (_, e) => {
                request = null;
                if (WorkLinks.Trusted(e.Uri)) return;
                e.Cancel = true;
                if (e.IsUserInitiated) External(e.Uri);
            };
            core.NewWindowRequested += (_, e) => {
                e.Handled = true;
                if (!e.IsUserInitiated) return;
                if (WorkLinks.Trusted(e.Uri)) OpenTab?.Invoke(e.Uri);
                else External(e.Uri);
            };
            core.LaunchingExternalUriScheme += (_, e) => e.Cancel = true;
            core.DocumentTitleChanged += (_, _) => TitleChanged?.Invoke();
            core.HistoryChanged += (_, _) => {
                if (!requiresReturn && WorkLinks.Trusted(Address) && !IsAuthGate(Address!)) destination = Address!;
                AddressChanged?.Invoke();
            };
            core.WebMessageReceived += (_, e) => {
                if (!WorkLinks.Trusted(e.Source) || !WorkLinks.Community(Address)
                    || !WorkLinks.Community(e.Source)) return;
                string raw = e.WebMessageAsJson;
                if (raw.Length > 262144) return;
                DesktopEvent? data;
                try { data = JsonSerializer.Deserialize<DesktopEvent>(raw, Json); }
                catch (JsonException) { return; }
                if (data == null) return;
                if (quick && data.Type == "composeClosed") { ComposerClosed?.Invoke(); return; }
                if (quick && data.Type == "composeUnavailable") {
                    Warn("작성 폼을 열 수 없습니다. 로그인 상태와 작업 작성 권한을 확인하세요."); return;
                }
                if (data.Type is "trayTaskResult" or "trayCompleteResult") {
                    TrayActionResult?.Invoke(data); return;
                }
                if (request == null || request != data.Request) return;
                request = null;
                if (data.Type == "inboxUnavailable" || (data.Type == "inbox" && data.User?.Length is > 0 and <= 256
                    && data.Items is { Length: <= 50 } && data.Items.All(i => i is { Id: > 0 })))
                    FeedResult?.Invoke(data);
            };
            core.NavigationCompleted += (_, e) => {
                if (IsDisposed) return;
                if (!e.IsSuccess) {
                    if (e.WebErrorStatus != CoreWebView2WebErrorStatus.OperationCanceled)
                        ShowOffline("네트워크 연결 또는 서버 응답을 확인한 뒤 다시 시도해 주세요.\n대상: " + destination);
                    return;
                }
                offlinePanel.Visible = false;
                error.Visible = false;
                if (!WorkLinks.Trusted(Address)) return;
                var path = new Uri(Address!).AbsolutePath;
                if (path.StartsWith("/tbox/login", StringComparison.Ordinal) || path.StartsWith("/tbox/reauth", StringComparison.Ordinal)) {
                    if (!requiresReturn) returnTarget = destination;
                    requiresReturn = true;
                    if (path.StartsWith("/tbox/login", StringComparison.Ordinal)) SignedOut?.Invoke();
                    return;
                }
                if (requiresReturn && (path is "/community/" or "/community" or "/tbox/" or "/")) {
                    requiresReturn = false;
                    string? target = returnTarget;
                    returnTarget = null;
                    if (!string.IsNullOrWhiteSpace(target) && Address != target) {
                        Navigate(target);
                        return;
                    }
                    if (path is "/tbox/" or "/") {
                        Navigate(WorkLinks.Home);
                        return;
                    }
                }
                requiresReturn = false;
                returnTarget = null;
                destination = Address!;
                if (quick && path == "/community/my-tasks") Send(new { type = "compose" });
                AddressChanged?.Invoke();
                if (WorkLinks.Community(Address)) Ready?.Invoke(this);
            };
            using var script = typeof(WorkPage).Assembly.GetManifestResourceStream("Moa.Work.desktop.js")!;
            using var reader = new StreamReader(script);
            await core.AddScriptToExecuteOnDocumentCreatedAsync(await reader.ReadToEndAsync());
            if (!IsDisposed) Navigate(destination);
        }
        catch (Exception ex) when (!IsDisposed) {
            started = false;
            StartFailed?.Invoke(ex);
            ShowOffline("WebView2 화면을 시작할 수 없습니다. Microsoft Edge WebView2 Runtime을 확인해 주세요.");
        }
        catch (Exception) when (IsDisposed) { }
    }

    public void ShowOffline(string detail)
    {
        offlineDetail.Text = detail;
        offlinePanel.Visible = true;
        offlinePanel.BringToFront();
        error.BringToFront();
    }

    public void RetryConnection()
    {
        offlinePanel.Visible = false;
        if (view.CoreWebView2 != null) Navigate(destination);
        else Start();
    }

    public void Warn(string text) { message.Text = text; error.Visible = true; error.BringToFront(); }

    public void Navigate(string url)
    {
        if (!WorkLinks.Trusted(url)) return;
        destination = url;
        offlinePanel.Visible = false;
        error.Visible = false;
        view.CoreWebView2?.Navigate(url);
    }

    public void RefreshPage()
    {
        if (offlinePanel.Visible || Address == null || Address.StartsWith("chrome-error:", StringComparison.OrdinalIgnoreCase))
            RetryConnection();
        else
            view.CoreWebView2?.Reload();
    }

    public void Back() { if (view.CanGoBack) view.GoBack(); }
    public void Forward() { if (view.CanGoForward) view.GoForward(); }

    public double SetZoom(double factor)
    {
        zoomFactor = Math.Clamp(Math.Round(factor, 2), 0.5, 2.5);
        if (view.CoreWebView2 != null) view.ZoomFactor = zoomFactor;
        return zoomFactor;
    }

    public void WorkChanged() { if (WorkLinks.Community(Address)) Send(new { type = "changed" }); }

    public void ReadInbox(bool includeTasks = false)
    {
        if (!WorkLinks.Community(Address) || view.CoreWebView2 == null) return;
        if (!includeTasks && request != null && DateTime.UtcNow - requestAt < TimeSpan.FromSeconds(15)) return;
        request = Guid.NewGuid().ToString("N");
        requestAt = DateTime.UtcNow;
        Send(new { type = "inbox", request, includeTasks });
    }

    private static bool IsAuthGate(string url)
    {
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri)) return false;
        string path = uri.AbsolutePath;
        return path.StartsWith("/tbox/login", StringComparison.Ordinal)
            || path.StartsWith("/tbox/reauth", StringComparison.Ordinal);
    }

    public string? SendTrayCreateTask(string title, string? due, string idempotencyKey)
    {
        if (!WorkLinks.Community(Address) || view.CoreWebView2 == null) return null;
        string req = Guid.NewGuid().ToString("N");
        Send(new { type = "trayCreateTask", request = req, title, due, idempotencyKey });
        return req;
    }

    public string? SendTrayCompleteTask(Guid taskId)
    {
        if (!WorkLinks.Community(Address) || view.CoreWebView2 == null) return null;
        string req = Guid.NewGuid().ToString("N");
        Send(new { type = "trayCompleteTask", request = req, taskId = taskId.ToString("D") });
        return req;
    }

    public void MarkNotificationRead(long notificationId)
    {
        if (notificationId <= 0 || !WorkLinks.Community(Address) || view.CoreWebView2 == null) return;
        Send(new { type = "markRead", id = notificationId });
    }

    private void Send(object data) => view.CoreWebView2?.PostWebMessageAsJson(JsonSerializer.Serialize(data));

    public static void External(string address)
    {
        if (!Uri.TryCreate(address, UriKind.Absolute, out var uri) || uri.Scheme is not ("http" or "https") || uri.UserInfo.Length > 0) return;
        try { Process.Start(new ProcessStartInfo(uri.AbsoluteUri) { UseShellExecute = true }); }
        catch (System.ComponentModel.Win32Exception) { }
    }
}
