using System.Text;
using System.Text.Json;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;
using Moa.Work;
using Microsoft.Toolkit.Uwp.Notifications;

namespace Moa.Checks;

internal static class Program
{
    private static int checks;
    private static void Check(bool pass, string label)
    {
        if (!pass) throw new Exception(label);
        Console.WriteLine("PASS " + label); checks++;
    }

    [STAThread]
    private static int Main(string[] args)
    {
        bool requireWebView = args.Any(a => a.Equals("--require-webview", StringComparison.Ordinal));
        string? repoArg = args.FirstOrDefault(a => !a.StartsWith("--", StringComparison.Ordinal));
        if (repoArg == null) { Console.Error.WriteLine("Pass the repository root."); return 2; }
        Application.EnableVisualStyles();
        string root = Path.GetFullPath(repoArg);
        RunDomainChecks();

        int result = 1;
        using var window = new Form { ShowInTaskbar = false, Opacity = 0,
            StartPosition = FormStartPosition.Manual, Location = new Point(-5000, 20) };
        window.Shown += async (_, _) => {
            try { await RunWebViewChecks(window, root).WaitAsync(TimeSpan.FromSeconds(55)); result = 0; }
            catch (System.Runtime.InteropServices.COMException ce) when (!requireWebView && ce.HResult == unchecked((int)0x80070578)) {
                Console.WriteLine("SKIP native WebView2 HWND host check in non-interactive Win32 desktop (0x80070578)");
                result = 0;
            }
            catch (Exception e) { Console.Error.WriteLine(e); }
            window.Close();
        };
        Application.Run(window);
        if (result == 0) Console.WriteLine(checks + " checks passed");
        return result;
    }

    private static void RunDomainChecks()
    {
        var id = Guid.Parse("11111111-1111-4111-8111-111111111111");
        Check(WorkLinks.Trusted(WorkLinks.Home)
            && WorkLinks.Community("https://moa.qaredi.com/community")
            && !WorkLinks.Trusted("https://moa.qaredi.com.example/")
            && !WorkLinks.Trusted("file:///C:/")
            && !WorkLinks.Trusted("https://moa.qaredi.com:4430/"), "allowed navigation origin");

        string taskUrl = WorkLinks.Target(id, true);
        string? deep = WorkLinks.BuildDeepLink(taskUrl);
        Check(deep != null && WorkLinks.ParseLaunchTarget(deep) == taskUrl, "deep link roundtrip");
        Check(WorkLinks.ParseLaunchTarget("moawork://community/my-tasks?task=" + id) == WorkLinks.Mine + "?task=" + id, "moawork community path");
        Check(WorkLinks.ParseLaunchTarget("moawork://open?url=https%3A%2F%2Fevil.example%2F") == null
            && WorkLinks.ParseLaunchTarget("moawork://open?url=javascript%3Aalert(1)") == null
            && WorkLinks.ParseLaunchTarget("https://user:pass@moa.qaredi.com/community/") == null, "reject untrusted deep links");
        Check(WorkLinks.ParseCommandLine(["--some-flag", deep!]) == taskUrl, "command line target parsing");
        Check(ProtocolRegistrar.FormatCommand(@"C:\Program Files\MOA\MoaWork.exe") == "\"C:\\Program Files\\MOA\\MoaWork.exe\" \"%1\"", "protocol command format");

        var primary = new Rectangle(0, 0, 1920, 1040);
        var restored = WindowBoundsHelper.EnsureVisible(new Rectangle(2500, 120, 1280, 860), [primary], primary);
        Check(primary.Contains(restored.Left + 80, restored.Top + 40) && restored.Width == 1280, "offscreen multi-monitor window recovery");

        string badSettingsPath = Path.Combine(Path.GetTempPath(), "moawork-bad-" + Guid.NewGuid().ToString("N") + ".json");
        File.WriteAllText(badSettingsPath, "{not-valid-json");
        try { Check(DesktopSettings.Load(badSettingsPath).FocusMinutes == 25, "corrupted settings fallback"); }
        finally { File.Delete(badSettingsPath); }

        var history = new TabHistory();
        history.SwitchAccount(WorkLinks.AccountKey("user1"));
        for (int i = 1; i <= 18; i++)
            history.RecordVisit(WorkLinks.Mine + "?task=" + Guid.Parse($"00000000-0000-4000-8000-{i:D12}"), $"작업 {i}");
        Check(history.Recent.Count == 15 && history.Recent[0].Title == "작업 18", "history capped at 15 most recent");
        history.RecordClosed(taskUrl, "닫은 탭");
        Check(history.PopClosed()?.Url == taskUrl && history.ClosedCount == 0, "reopen closed tab stack");
        Check(history.SwitchAccount(WorkLinks.AccountKey("user2")) && history.Recent.Count == 0, "history cleared on account switch");

        var t0 = new DateTimeOffset(2026, 12, 2, 10, 0, 0, TimeSpan.Zero);
        var timer = new FocusTimer();
        timer.Start(TimeSpan.FromMinutes(25), t0);
        Check(timer.Remaining(t0.AddMinutes(10)) == TimeSpan.FromMinutes(15) && !timer.Tick(t0.AddMinutes(10)), "focus timer counts wall-clock elapsed time");
        Check(timer.Tick(t0.AddMinutes(26)) && timer.State == FocusState.Idle, "focus timer completes after sleep wake jump");

        var feed = new NoticeFeed();
        Notice[] initial = [new(3, false, id, true)];
        Check(!feed.Update("fixture", initial).Any(), "no notifications on first sign-in");
        feed.SetPaused(true);
        Notice[] rows = [new(5, true, id, false), new(4, false, id, true, "테스트 작업"), ..initial];
        Check(!feed.Update("fixture", rows).Any(), "hold unread alerts while focus mode paused");
        feed.SetPaused(false);
        var alert = feed.Update("fixture", rows).Single();
        Check(alert.Id == 4 && !feed.Update("fixture", rows).Any(), "flush held unread alert once after focus resumes");
        var parsed = AlertLink.Parse(new ToastArguments().Add("account", alert.Account).Add("event", "4").ToString());
        Check(parsed == alert && AlertLink.Parse("event=bad") == null, "Windows toast activation payload");
        var preview = AlertLink.Parse(new ToastArguments().Add("preview", "1").ToString());
        Check(preview is { IsPreview: true } && NoticeFeed.Resolve(preview, "fixture", rows) == WorkLinks.Inbox, "preview alert separated from task deep link");
        Check(NoticeFeed.Resolve(alert, "fixture", rows) == WorkLinks.Mine + "?task=" + id + "&focus=comments", "authorized comment destination");
        Check(NoticeFeed.Resolve(alert, "other", rows) == WorkLinks.Inbox && !feed.Update("other", rows).Any(), "account switch");
        Check(NoticeFeed.Resolve(alert, "fixture", []) == WorkLinks.Inbox, "unavailable notification");
    }

    private static async Task RunWebViewChecks(Form form, string root)
    {
        var id = Guid.Parse("11111111-1111-4111-8111-111111111111");
        var profile = Path.Combine(Path.GetTempPath(), "MoaWorkCheck-" + Guid.NewGuid().ToString("N"));
        var environment = await CoreWebView2Environment.CreateAsync(userDataFolder: profile);
        using var page = new WorkPage(Task.FromResult(environment), WorkLinks.Mine, quick: true) { Dock = DockStyle.Fill };
        var view = page.Controls.OfType<WebView2>().Single();
        var ready = new TaskCompletionSource();
        var feedResult = new TaskCompletionSource<DesktopEvent>();
        var closed = new TaskCompletionSource();
        int apiRequests = 0;
        bool background = true;
        view.CoreWebView2InitializationCompleted += (_, e) => {
            if (!e.IsSuccess) { ready.TrySetException(e.InitializationException); return; }
            var core = view.CoreWebView2;
            core.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All);
            core.WebResourceRequested += (_, request) => {
                var uri = new Uri(request.Request.Uri);
                string path = uri.AbsolutePath;
                string type = "text/plain"; string body = ""; int status = 200;
                if (!WorkLinks.Trusted(uri.AbsoluteUri)) status = 403;
                else if (path.StartsWith("/assets/community/") && path.EndsWith(".js") && !path.Contains("..")) {
                    type = "text/javascript"; body = File.ReadAllText(Path.Combine(root, "public", path[1..]));
                } else if (path == "/community/my-tasks") {
                    type = "text/html"; body = File.ReadAllText(Path.Combine(root, "tests/windows-client/Fixture.html"));
                } else if (path == "/tbox/api/me" || path == "/community/api/notifications" || path == "/community/api/my-tasks") {
                    apiRequests++;
                    background &= request.Request.Headers.Contains("X-Qaredi-Background")
                        && request.Request.Headers.GetHeader("X-Qaredi-Background") == "1";
                    type = "application/json";
                    if (path == "/tbox/api/me") body = "{\"username\":\"fixture\"}";
                    else if (path == "/community/api/my-tasks") body = "{\"buckets\":[]}";
                    else body = JsonSerializer.Serialize(new { notifications = new[] { new { id = 4, read = false, page = new { id }, comment_id = id } } });
                } else status = 404;
                request.Response = environment.CreateWebResourceResponse(new MemoryStream(Encoding.UTF8.GetBytes(body)), status,
                    status == 200 ? "OK" : "Unavailable", "Content-Type: " + type + "; charset=utf-8\r\nCache-Control: no-store");
            };
        };
        page.StartFailed += ex => ready.TrySetException(ex);
        page.Ready += _ => ready.TrySetResult();
        page.FeedResult += data => feedResult.TrySetResult(data);
        page.ComposerClosed += () => closed.TrySetResult();
        form.Controls.Add(page);
        page.Start();
        await ready.Task.WaitAsync(TimeSpan.FromSeconds(20));
        Check(page.Address == WorkLinks.Mine, "native WebView2 loaded isolated My Tasks");
        bool opened = false;
        for (int i = 0; i < 100 && !opened; i++) {
            opened = await view.ExecuteScriptAsync("!!document.querySelector('#work-new-task-dialog[open] input[required]')") == "true";
            if (!opened) await Task.Delay(100);
        }
        Check(opened, "desktop quick entry opens actual web composer");
        Check(await view.ExecuteScriptAsync("document.querySelector('#work-new-task-dialog button[type=submit]')?.disabled === true") == "true",
            "submit button disabled while title is empty");
        page.ReadInbox(includeTasks: true);
        var result = await feedResult.Task.WaitAsync(TimeSpan.FromSeconds(8));
        Check(result.Type == "inbox" && result.User == "fixture" && result.Items?.Single().Page == id
            && result.Items.Single().Comments, "native feed reads Rust notification shape");
        Check(background && apiRequests == 4, "background session, tasks, and notification requests");
        await Task.Delay(250);
        await view.ExecuteScriptAsync("const inp=document.querySelector('#work-new-task-form input');inp.value='검수 작업';inp.dispatchEvent(new Event('input',{bubbles:true}));document.querySelector('#work-new-task-form').requestSubmit()");
        await closed.Task.WaitAsync(TimeSpan.FromSeconds(8));
        Check(await view.ExecuteScriptAsync("saved.length===1 && saved[0].my_tasks===true && saved[0].title==='검수 작업'") == "true",
            "one task submitted through the web form to the fixture");
        Check(page.Address?.Contains("?task=" + id) == true, "new task ID reopened by existing web code");
        page.Dispose();
        try { Directory.Delete(profile, recursive: true); } catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }
}
