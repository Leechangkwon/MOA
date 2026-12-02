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
        if (args.Length != 1) { Console.Error.WriteLine("Pass the repository root."); return 2; }
        Application.EnableVisualStyles();
        string root = Path.GetFullPath(args[0]);
        int result = 1;
        using var window = new Form { ShowInTaskbar = false, Opacity = 0,
            StartPosition = FormStartPosition.Manual, Location = new Point(-5000, 20) };
        window.Shown += async (_, _) => {
            try { await Run(window, root).WaitAsync(TimeSpan.FromSeconds(55)); result = 0; }
            catch (Exception e) { Console.Error.WriteLine(e); }
            window.Close();
        };
        Application.Run(window);
        if (result == 0) Console.WriteLine(checks + " checks passed");
        return result;
    }

    private static async Task Run(Form form, string root)
    {
        var id = Guid.Parse("11111111-1111-4111-8111-111111111111");
        Check(WorkLinks.Trusted(WorkLinks.Home) && !WorkLinks.Trusted("https://moa.qaredi.com.example/")
            && !WorkLinks.Trusted("file:///C:/") && !WorkLinks.Trusted("https://moa.qaredi.com:4430/"), "allowed navigation origin");
        var feed = new NoticeFeed();
        Notice[] initial = [new(3, false, id, true)];
        Check(!feed.Update("fixture", initial).Any(), "no notifications on first sign-in");
        Notice[] rows = [new(5, true, id, false), new(4, false, id, true), ..initial];
        var alert = feed.Update("fixture", rows).Single();
        Check(alert.Id == 4 && !feed.Update("fixture", rows).Any(), "new unread alert exactly once");
        var parsed = AlertLink.Parse(new ToastArguments().Add("account", alert.Account).Add("event", "4").ToString());
        Check(parsed == alert && AlertLink.Parse("event=bad") == null, "Windows toast activation payload");
        Check(NoticeFeed.Resolve(alert, "fixture", rows) == WorkLinks.Mine + "?task=" + id + "&focus=comments", "authorized comment destination");
        Check(NoticeFeed.Resolve(alert, "other", rows) == WorkLinks.Inbox && !feed.Update("other", rows).Any(), "account switch");
        Check(NoticeFeed.Resolve(alert, "fixture", []) == WorkLinks.Inbox, "unavailable notification");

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
            if (!e.IsSuccess) throw e.InitializationException;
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
                } else if (path == "/tbox/api/me" || path == "/community/api/notifications") {
                    apiRequests++;
                    background &= request.Request.Headers.Contains("X-Qaredi-Background")
                        && request.Request.Headers.GetHeader("X-Qaredi-Background") == "1";
                    type = "application/json";
                    body = path == "/tbox/api/me" ? "{\"username\":\"fixture\"}" :
                        JsonSerializer.Serialize(new { notifications = new[] { new { id = 4, read = false, page = new { id }, comment_id = id } } });
                } else status = 404;
                request.Response = environment.CreateWebResourceResponse(new MemoryStream(Encoding.UTF8.GetBytes(body)), status,
                    status == 200 ? "OK" : "Unavailable", "Content-Type: " + type + "; charset=utf-8\r\nCache-Control: no-store");
            };
        };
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
        Check(opened, "desktop quick entry opens Gemini's actual web composer");
        page.ReadInbox();
        var result = await feedResult.Task.WaitAsync(TimeSpan.FromSeconds(8));
        Check(result.Type == "inbox" && result.User == "fixture" && result.Items?.Single().Page == id
            && result.Items.Single().Comments, "native feed reads Rust notification shape");
        Check(background && apiRequests == 3, "background session and notification requests");
        await Task.Delay(250);
        await view.ExecuteScriptAsync("document.querySelector('#work-new-task-form input').value='검수 작업';document.querySelector('#work-new-task-form').requestSubmit()");
        await closed.Task.WaitAsync(TimeSpan.FromSeconds(8));
        Check(await view.ExecuteScriptAsync("saved.length===1 && saved[0].my_tasks===true && saved[0].title==='검수 작업'") == "true",
            "one task submitted through the web form to the fixture");
        Check(page.Address?.Contains("?task=" + id) == true, "new task ID reopened by existing web code");
        page.Dispose();
        try { Directory.Delete(profile, recursive: true); } catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }
}
