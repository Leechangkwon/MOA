using Microsoft.Web.WebView2.Core;
using Microsoft.Toolkit.Uwp.Notifications;
using System.Runtime.InteropServices;

namespace Moa.Work;

internal sealed class MainWindow : Form
{
    private readonly TabControl tabs = new() { Dock = DockStyle.Fill, Padding = new Point(20, 7) };
    private readonly ToolStrip toolbar = new() { GripStyle = ToolStripGripStyle.Hidden, Padding = new Padding(8, 5, 6, 5) };
    private readonly NotifyIcon tray = new();
    private readonly NoticeFeed feed = new();
    private readonly System.Windows.Forms.Timer timer = new() { Interval = 45000 };
    private readonly Task<CoreWebView2Environment> environment;
    private readonly Dictionary<WorkPage, AlertLink> activations = [];
    private Form? quick;
    private bool quitting;
    private bool hotkey;
    private bool notifications = true;
    private const int QuickHotkey = 3107;
    private WorkPage? Current => tabs.SelectedTab?.Controls.OfType<WorkPage>().SingleOrDefault();

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool RegisterHotKey(IntPtr window, int id, uint modifiers, uint key);
    [DllImport("user32.dll")]
    private static extern bool UnregisterHotKey(IntPtr window, int id);

    public MainWindow()
    {
        Text = "모아 업무";
        Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath);
        Font = new Font("맑은 고딕", 9);
        StartPosition = FormStartPosition.CenterScreen;
        Size = new Size(1280, 860);
        MinimumSize = new Size(700, 500);
        string data = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "MoaWork", "WebView2");
        environment = CoreWebView2Environment.CreateAsync(userDataFolder: data);
        Controls.Add(tabs);
        Controls.Add(toolbar);
        Command("뒤로", () => Current?.Back());
        Command("앞으로", () => Current?.Forward());
        Command("새로 고침", () => Current?.RefreshPage());
        toolbar.Items.Add(new ToolStripSeparator());
        Command("업무 홈", () => Go(WorkLinks.Home));
        Command("내 작업", () => Go(WorkLinks.Mine));
        Command("수신함", () => Go(WorkLinks.Inbox));
        Command("＋ 새 작업", Compose);
        toolbar.Items.Add(new ToolStripSeparator());
        Command("새 탭", () => Open(WorkLinks.Home));
        Command("탭 닫기", CloseTab);
        var menu = new ContextMenuStrip();
        var capture = menu.Items.Add("새 작업", null, (_, _) => Compose());
        menu.Items.Add("내 작업", null, (_, _) => { Restore(); Go(WorkLinks.Mine); });
        menu.Items.Add("수신함", null, (_, _) => { Restore(); Go(WorkLinks.Inbox); });
        var alerts = new ToolStripMenuItem("Windows 업무 알림") { Checked = true, CheckOnClick = true };
        alerts.CheckedChanged += (_, _) => { notifications = alerts.Checked; feed.Reset(); };
        menu.Items.Add(alerts);
        menu.Items.Add(new ToolStripSeparator());
        menu.Items.Add("모아 열기", null, (_, _) => Restore());
        menu.Items.Add("종료", null, (_, _) => { quitting = true; Close(); });
        tray.ContextMenuStrip = menu;
        tray.Icon = Icon;
        tray.Text = "모아 업무";
        tray.MouseClick += (_, e) => { if (e.Button == MouseButtons.Left) menu.Show(Cursor.Position); };
        timer.Tick += (_, _) => {
            if (Current != null && activations.ContainsKey(Current)) { Current.ReadInbox(); return; }
            if (notifications) Current?.ReadInbox();
        };
        Shown += (_, _) => {
            tray.Visible = true;
            hotkey = RegisterHotKey(Handle, QuickHotkey, 0x4000 | 0x0002 | 0x0004, (uint)Keys.Oemplus);
            capture.Text = hotkey ? "새 작업    Ctrl+Shift+=" : "새 작업    (단축키 사용 중)";
            if (!hotkey) toolbar.Items.OfType<ToolStripButton>().Single(b => b.Text == "＋ 새 작업").ToolTipText =
                "다른 앱이 Ctrl+Shift+=를 사용하고 있습니다. 이 버튼이나 트레이에서 작성하세요.";
            Open(WorkLinks.Home);
            timer.Start();
        };
        FormClosing += (_, e) => {
            if (!quitting && e.CloseReason == CloseReason.UserClosing) { e.Cancel = true; Hide(); return; }
            timer.Stop(); tray.Visible = false;
            if (hotkey) UnregisterHotKey(Handle, QuickHotkey);
            quick?.Close();
        };
        FormClosed += (_, _) => { timer.Dispose(); tray.Dispose(); menu.Dispose(); };
    }

    private void Command(string name, Action run) =>
        toolbar.Items.Add(new ToolStripButton(name, null, (_, _) => run()) { DisplayStyle = ToolStripItemDisplayStyle.Text });

    public void Restore()
    {
        Show();
        if (WindowState == FormWindowState.Minimized) WindowState = FormWindowState.Normal;
        Activate();
    }

    private WorkPage Open(string url, AlertLink? activation = null)
    {
        var tab = new TabPage("업무") { UseVisualStyleBackColor = true };
        var page = new WorkPage(environment, url) { Dock = DockStyle.Fill };
        tab.Controls.Add(page);
        tabs.TabPages.Add(tab);
        tabs.SelectedTab = tab;
        if (activation != null) activations[page] = activation;
        page.TitleChanged += () => {
            string title = page.Caption.Trim();
            if (title.Length > 0) tab.Text = title.Length > 24 ? title[..23] + "…" : title;
        };
        page.OpenTab += address => Open(address);
        page.Ready += p => { if (activations.ContainsKey(p) || notifications && Current == p) p.ReadInbox(); };
        page.FeedResult += data => {
            bool resolving = activations.TryGetValue(page, out var link);
            if (data.Type == "inboxUnavailable") {
                if (resolving) page.Warn("알림을 확인하려면 로그인 상태와 연결을 확인하세요.");
                return;
            }
            if (resolving && link != null) {
                activations.Remove(page);
                var target = NoticeFeed.Resolve(link, data.User!, data.Items!);
                if (page.Address != target) page.Navigate(target);
                return;
            }
            if (!notifications || page != Current) return;
            foreach (var item in feed.Update(data.User!, data.Items!)) {
                try { NoticeFeed.Show(item); }
                catch (Exception) { page.Warn("Windows 알림을 표시할 수 없습니다. 수신함에서 확인하세요."); break; }
            }
        };
        page.Start();
        return page;
    }

    private void CloseTab()
    {
        if (tabs.TabCount <= 1) { Hide(); return; }
        var tab = tabs.SelectedTab!;
        if (Current != null) activations.Remove(Current);
        int index = tabs.SelectedIndex;
        tabs.TabPages.Remove(tab);
        tab.Dispose();
        tabs.SelectedIndex = Math.Min(index, tabs.TabCount - 1);
    }
    private void Go(string address) { if (Current == null) Open(address); else Current.Navigate(address); }
    public void OpenNotification(AlertLink link) { Restore(); Open(WorkLinks.Inbox, link); }

    public void Compose()
    {
        if (quick is { IsDisposed: false }) { quick.Show(); quick.WindowState = FormWindowState.Normal; quick.Activate(); return; }
        var dialog = new Form { Text = "모아 · 새 작업", Icon = Icon, Size = new Size(745, 790),
            MinimumSize = new Size(420, 400), StartPosition = FormStartPosition.CenterScreen };
        quick = dialog;
        var page = new WorkPage(environment, WorkLinks.Mine, quick: true) { Dock = DockStyle.Fill };
        dialog.Controls.Add(page);
        page.OpenTab += address => { Restore(); Open(address); };
        page.ComposerClosed += () => {
            foreach (TabPage tab in tabs.TabPages) tab.Controls.OfType<WorkPage>().FirstOrDefault()?.WorkChanged();
            dialog.Close();
        };
        dialog.FormClosed += (_, _) => { quick = null; };
        dialog.Show();
        page.Start();
    }

    protected override void WndProc(ref Message m)
    {
        if (m.Msg == 0x0312 && m.WParam.ToInt32() == QuickHotkey) { Compose(); return; }
        base.WndProc(ref m);
    }
    protected override bool ProcessCmdKey(ref Message msg, Keys keys)
    {
        if (keys == (Keys.Control | Keys.T)) { Open(WorkLinks.Home); return true; }
        if (keys == (Keys.Control | Keys.W)) { CloseTab(); return true; }
        return base.ProcessCmdKey(ref msg, keys);
    }
}
