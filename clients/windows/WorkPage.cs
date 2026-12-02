using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;
using System.Diagnostics;
using System.Text.Json;

namespace Moa.Work;

internal sealed class WorkPage : UserControl
{
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);
    private readonly WebView2 view = new() { Dock = DockStyle.Fill };
    private readonly Label message = new() { AutoSize = true, Padding = new Padding(10, 8, 4, 0) };
    private readonly FlowLayoutPanel error = new() { Dock = DockStyle.Top, Height = 46, Visible = false };
    private readonly Task<CoreWebView2Environment> environment;
    private readonly bool quick;
    private string destination;
    private string? request;
    private DateTime requestAt;
    private bool requiresReturn;
    private bool started;

    public string? Address => view.Source?.AbsoluteUri;
    public string Caption => view.CoreWebView2?.DocumentTitle ?? "";
    public event Action? TitleChanged;
    public event Action? ComposerClosed;
    public event Action<DesktopEvent>? FeedResult;
    public event Action<string>? OpenTab;
    public event Action<WorkPage>? Ready;

    public WorkPage(Task<CoreWebView2Environment> environment, string url, bool quick = false)
    {
        this.environment = environment;
        this.quick = quick;
        destination = url;
        var retry = new Button { Text = "다시 시도", AutoSize = true };
        retry.Click += (_, _) => { if (view.CoreWebView2 != null) Navigate(destination); else Start(); };
        error.Controls.Add(message);
        error.Controls.Add(retry);
        Controls.Add(view);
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
            core.WebMessageReceived += (_, e) => {
                if (!WorkLinks.Trusted(e.Source) || !WorkLinks.Community(Address)
                    || !WorkLinks.Community(e.Source)) return;
                string raw = e.WebMessageAsJson;
                if (raw.Length > 20000) return;
                DesktopEvent? data;
                try { data = JsonSerializer.Deserialize<DesktopEvent>(raw, Json); }
                catch (JsonException) { return; }
                if (data == null) return;
                if (quick && data.Type == "composeClosed") { ComposerClosed?.Invoke(); return; }
                if (quick && data.Type == "composeUnavailable") {
                    Warn("작성 폼을 열 수 없습니다. 로그인 상태와 작업 작성 권한을 확인하세요."); return;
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
                        Warn("모아에 연결할 수 없습니다. 연결을 확인하고 다시 시도하세요.");
                    return;
                }
                error.Visible = false;
                if (!WorkLinks.Trusted(Address)) return;
                var path = new Uri(Address!).AbsolutePath;
                if (path.StartsWith("/tbox/login") || path.StartsWith("/tbox/reauth")) requiresReturn = true;
                if (requiresReturn && (path is "/community/" or "/tbox/" or "/") && Address != destination) {
                    requiresReturn = false; Navigate(destination); return;
                }
                if (quick && path == "/community/my-tasks") Send(new { type = "compose" });
                if (WorkLinks.Community(Address)) Ready?.Invoke(this);
            };
            using var script = typeof(WorkPage).Assembly.GetManifestResourceStream("Moa.Work.desktop.js")!;
            using var reader = new StreamReader(script);
            await core.AddScriptToExecuteOnDocumentCreatedAsync(await reader.ReadToEndAsync());
            if (!IsDisposed) Navigate(destination);
        }
        catch (Exception) when (!IsDisposed) {
            started = false;
            Warn("웹 화면을 시작할 수 없습니다. Microsoft Edge WebView2 Runtime을 확인하세요.");
        }
        catch (Exception) when (IsDisposed) { }
    }

    public void Warn(string text) { message.Text = text; error.Visible = true; }
    public void Navigate(string url)
    {
        if (!WorkLinks.Trusted(url)) return;
        destination = url;
        error.Visible = false;
        view.CoreWebView2?.Navigate(url);
    }
    public void RefreshPage() => view.CoreWebView2?.Reload();
    public void Back() { if (view.CanGoBack) view.GoBack(); }
    public void Forward() { if (view.CanGoForward) view.GoForward(); }
    public void WorkChanged() { if (WorkLinks.Community(Address)) Send(new { type = "changed" }); }

    public void ReadInbox()
    {
        if (!WorkLinks.Community(Address) || view.CoreWebView2 == null) return;
        if (request != null && DateTime.UtcNow - requestAt < TimeSpan.FromSeconds(20)) return;
        request = Guid.NewGuid().ToString("N");
        requestAt = DateTime.UtcNow;
        Send(new { type = "inbox", request });
    }
    private void Send(object data) => view.CoreWebView2?.PostWebMessageAsJson(JsonSerializer.Serialize(data));

    private static void External(string address)
    {
        if (!Uri.TryCreate(address, UriKind.Absolute, out var uri) || uri.Scheme is not ("http" or "https") || uri.UserInfo.Length > 0) return;
        try { Process.Start(new ProcessStartInfo(uri.AbsoluteUri) { UseShellExecute = true }); }
        catch (System.ComponentModel.Win32Exception) { }
    }
}
