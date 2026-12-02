using Microsoft.Web.WebView2.Core;
using Microsoft.Win32;
using System.Runtime.InteropServices;

namespace Moa.Work;

internal sealed class MainWindow : Form
{
    private readonly TabControl tabs = new()
    {
        Dock = DockStyle.Fill,
        DrawMode = TabDrawMode.OwnerDrawFixed,
        SizeMode = TabSizeMode.Fixed,
        ItemSize = new Size(192, 36),
        Padding = new Point(12, 4),
    };
    private readonly ToolStrip toolbar = new() { GripStyle = ToolStripGripStyle.Hidden, Padding = new Padding(6, 4, 6, 4) };
    private readonly NotifyIcon tray = new();
    private readonly NoticeFeed feed = new();
    private readonly DesktopSettings settings = DesktopSettings.Load();
    private readonly TabHistory history = new();
    private readonly FocusTimer focusTimer = new();
    private readonly TrayPopupForm trayPopup;
    private readonly System.Windows.Forms.Timer pollTimer = new() { Interval = 45000 };
    private readonly System.Windows.Forms.Timer focusClock = new() { Interval = 1000 };
    private readonly Task<CoreWebView2Environment> environment;
    private readonly Dictionary<WorkPage, AlertLink> activations = [];
    private readonly ToolStripDropDownButton historyButton = new("방문 기록") { DisplayStyle = ToolStripItemDisplayStyle.Text };
    private readonly ToolStripButton focusButton = new("집중") { DisplayStyle = ToolStripItemDisplayStyle.Text };
    private readonly ToolStripMenuItem alertsMenuItem = new("Windows 업무 알림") { CheckOnClick = true };

    private Form? quick;
    private string? currentUser;
    private IReadOnlyList<TrayTask> cachedTasks = [];
    private bool quitting;
    private bool hotkeyPrimary;
    private bool hotkeyNumpad;
    private bool fullScreen;
    private FormBorderStyle savedBorder = FormBorderStyle.Sizable;
    private FormWindowState savedWindowState = FormWindowState.Normal;
    private const int QuickHotkeyPrimary = 3107;
    private const int QuickHotkeyNumpad = 3108;

    private WorkPage? Current => tabs.SelectedTab?.Controls.OfType<WorkPage>().SingleOrDefault();

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool RegisterHotKey(IntPtr window, int id, uint modifiers, uint key);
    [DllImport("user32.dll")]
    private static extern bool UnregisterHotKey(IntPtr window, int id);

    public MainWindow(string? initialUrl = null)
    {
        Text = "모아 업무";
        Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath);
        Font = new Font("맑은 고딕", 9);
        StartPosition = FormStartPosition.Manual;
        MinimumSize = new Size(700, 500);

        var primaryArea = Screen.PrimaryScreen?.WorkingArea ?? new Rectangle(0, 0, 1280, 860);
        var allAreas = Screen.AllScreens.Select(s => s.WorkingArea).ToArray();
        Bounds = WindowBoundsHelper.EnsureVisible(settings.ToRectangle(primaryArea), allAreas, primaryArea);
        if (settings.Maximized) WindowState = FormWindowState.Maximized;

        if (settings.AutoRegisterProtocol && !ProtocolRegistrar.IsRegistered())
            ProtocolRegistrar.Register(Application.ExecutablePath);

        string data = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "MoaWork", "WebView2");
        environment = CoreWebView2Environment.CreateAsync(userDataFolder: data);

        trayPopup = new TrayPopupForm(
            onCreateTask: HandleTrayCreateTask,
            onCompleteTask: HandleTrayCompleteTask,
            onOpenTask: id => OpenExternalTarget(WorkLinks.Target(id, false)),
            onOpenCompose: Compose,
            onOpenMain: Restore,
            onFocusStart: StartFocus,
            onFocusPauseResume: TogglePauseFocus,
            onFocusStop: StopFocus);
        trayPopup.SetPresetMinutes(settings.FocusMinutes);
        trayPopup.UpdateFocus(focusTimer, settings.PauseNotificationsDuringFocus, DateTimeOffset.UtcNow);

        BuildToolbar();
        SetupTabControl();
        Controls.Add(tabs);
        Controls.Add(toolbar);

        var trayMenu = BuildTrayMenu();
        tray.ContextMenuStrip = trayMenu;
        tray.Icon = Icon;
        tray.Text = "모아 업무";
        tray.MouseClick += (_, e) => {
            if (e.Button == MouseButtons.Left)
            {
                Current?.ReadInbox(includeTasks: true);
                trayPopup.UpdateFocus(focusTimer, settings.PauseNotificationsDuringFocus, DateTimeOffset.UtcNow);
                trayPopup.ToggleNearCursor();
            }
            else if (e.Button == MouseButtons.Right)
            {
                trayMenu.Show(Cursor.Position);
            }
        };

        pollTimer.Tick += (_, _) => {
            if (Current != null && activations.ContainsKey(Current)) { Current.ReadInbox(true); return; }
            if (settings.NotificationsEnabled || trayPopup.Visible) Current?.ReadInbox(trayPopup.Visible);
        };
        focusClock.Tick += (_, _) => SyncFocusTick();
        SystemEvents.PowerModeChanged += OnPowerModeChanged;

        string startupTarget = WorkLinks.Trusted(initialUrl) ? initialUrl! : WorkLinks.Home;
        Shown += (_, _) => {
            tray.Visible = true;
            const uint mods = 0x4000 | 0x0002 | 0x0004;
            hotkeyPrimary = RegisterHotKey(Handle, QuickHotkeyPrimary, mods, (uint)Keys.Oemplus);
            hotkeyNumpad = RegisterHotKey(Handle, QuickHotkeyNumpad, mods, (uint)Keys.Add);
            UpdateHotkeyHints();
            Open(startupTarget);
            pollTimer.Start();
            focusClock.Start();
        };
        FormClosing += (_, e) => {
            SaveWindowState();
            if (!quitting && settings.CloseToTray && e.CloseReason == CloseReason.UserClosing)
            {
                e.Cancel = true;
                Hide();
                return;
            }
            pollTimer.Stop();
            focusClock.Stop();
            tray.Visible = false;
            if (hotkeyPrimary) UnregisterHotKey(Handle, QuickHotkeyPrimary);
            if (hotkeyNumpad) UnregisterHotKey(Handle, QuickHotkeyNumpad);
            SystemEvents.PowerModeChanged -= OnPowerModeChanged;
            quick?.Close();
            trayPopup.Close();
        };
        FormClosed += (_, _) => {
            pollTimer.Dispose();
            focusClock.Dispose();
            tray.Dispose();
            trayMenu.Dispose();
            trayPopup.Dispose();
        };
    }

    private void BuildToolbar()
    {
        Command("뒤로", () => Current?.Back(), "뒤로 가기");
        Command("앞으로", () => Current?.Forward(), "앞으로 가기");
        Command("새로 고침", () => Current?.RefreshPage(), "새로 고침 (Ctrl+R / F5)");
        toolbar.Items.Add(new ToolStripSeparator());
        Command("업무 홈", () => Go(WorkLinks.Home));
        Command("내 작업", () => Go(WorkLinks.Mine));
        Command("수신함", () => Go(WorkLinks.Inbox));
        historyButton.ToolTipText = "최근 방문 기록 (최대 15개) 및 닫은 탭 다시 열기";
        historyButton.DropDownOpening += (_, _) => RebuildHistoryDropdown();
        toolbar.Items.Add(historyButton);
        toolbar.Items.Add(new ToolStripSeparator());
        Command("＋ 새 작업", Compose, "빠른 작업 추가 (Ctrl+Shift+=)");
        focusButton.ToolTipText = "집중 타이머 켜기 / 보기";
        focusButton.Click += (_, _) => {
            if (focusTimer.State == FocusState.Idle) StartFocus(settings.FocusMinutes);
            else trayPopup.ToggleNearCursor();
        };
        toolbar.Items.Add(focusButton);
        toolbar.Items.Add(new ToolStripSeparator());
        Command("새 탭", () => Open(WorkLinks.Home), "새 앱 탭 (Ctrl+T)");
        Command("링크 복사", CopyCurrentLink, "현재 모아 링크 복사 (Ctrl+Shift+C)");
        Command("브라우저에서 열기", OpenCurrentInBrowser, "기본 브라우저로 현재 화면 열기");
        Command("설정", ShowSettingsDialog, "데스크톱 설정 및 알림 미리 보기");
    }

    private ContextMenuStrip BuildTrayMenu()
    {
        var menu = new ContextMenuStrip();
        menu.Items.Add("내 작업 미니 창", null, (_, _) => {
            Current?.ReadInbox(true);
            trayPopup.UpdateFocus(focusTimer, settings.PauseNotificationsDuringFocus, DateTimeOffset.UtcNow);
            trayPopup.ToggleNearCursor();
        });
        var capture = menu.Items.Add("새 작업", null, (_, _) => Compose());
        capture.Tag = "capture";
        menu.Items.Add("내 작업 열기", null, (_, _) => { Restore(); Go(WorkLinks.Mine); });
        menu.Items.Add("수신함 열기", null, (_, _) => { Restore(); Go(WorkLinks.Inbox); });
        alertsMenuItem.Checked = settings.NotificationsEnabled;
        alertsMenuItem.CheckedChanged += (_, _) => {
            settings.NotificationsEnabled = alertsMenuItem.Checked;
            settings.Save();
            feed.Reset();
        };
        menu.Items.Add(alertsMenuItem);
        menu.Items.Add(new ToolStripSeparator());
        menu.Items.Add("모아 열기", null, (_, _) => Restore());
        menu.Items.Add("데스크톱 설정…", null, (_, _) => { Restore(); ShowSettingsDialog(); });
        menu.Items.Add("종료", null, (_, _) => { quitting = true; Close(); });
        return menu;
    }

    private void UpdateHotkeyHints()
    {
        bool any = hotkeyPrimary || hotkeyNumpad;
        var trayMenu = tray.ContextMenuStrip;
        if (trayMenu != null)
        {
            var capture = trayMenu.Items.Cast<ToolStripItem>().FirstOrDefault(i => Equals(i.Tag, "capture"));
            if (capture != null)
                capture.Text = any ? "새 작업    Ctrl+Shift+=" : "새 작업    (단축키 사용 중)";
        }
        var btn = toolbar.Items.OfType<ToolStripButton>().FirstOrDefault(b => b.Text == "＋ 새 작업");
        if (btn != null && !any)
            btn.ToolTipText = "다른 앱이 Ctrl+Shift+=를 사용하고 있습니다. 이 버튼이나 트레이에서 작성하세요.";
    }

    private void SetupTabControl()
    {
        tabs.DrawItem += (_, e) => {
            if (e.Index < 0 || e.Index >= tabs.TabPages.Count) return;
            var tab = tabs.TabPages[e.Index];
            bool selected = tabs.SelectedIndex == e.Index;
            var rect = e.Bounds;
            using var bg = new SolidBrush(selected ? Color.White : Color.FromArgb(240, 242, 245));
            e.Graphics.FillRectangle(bg, rect);
            if (selected)
            {
                using var accent = new SolidBrush(Color.FromArgb(15, 118, 110));
                e.Graphics.FillRectangle(accent, rect.Left, rect.Bottom - 3, rect.Width, 3);
            }
            var textRect = new Rectangle(rect.Left + 8, rect.Top + 4, Math.Max(20, rect.Width - 32), rect.Height - 8);
            TextRenderer.DrawText(e.Graphics, tab.Text, Font, textRect,
                selected ? Color.FromArgb(20, 24, 32) : Color.FromArgb(84, 92, 104),
                TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPrefix);
            var closeRect = GetTabCloseRect(rect);
            TextRenderer.DrawText(e.Graphics, "×", Font, closeRect, Color.FromArgb(110, 118, 130),
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
        };
        tabs.MouseDown += (_, e) => {
            for (int i = 0; i < tabs.TabPages.Count; i++)
            {
                var rect = tabs.GetTabRect(i);
                if (!rect.Contains(e.Location)) continue;
                if (e.Button == MouseButtons.Middle || (e.Button == MouseButtons.Left && GetTabCloseRect(rect).Contains(e.Location)))
                {
                    CloseTabAt(i);
                    return;
                }
            }
        };
    }

    private static Rectangle GetTabCloseRect(Rectangle tabRect) =>
        new(tabRect.Right - 22, tabRect.Top + Math.Max(4, (tabRect.Height - 20) / 2), 18, 20);

    private void Command(string name, Action run, string? tip = null) =>
        toolbar.Items.Add(new ToolStripButton(name, null, (_, _) => run())
        {
            DisplayStyle = ToolStripItemDisplayStyle.Text,
            ToolTipText = tip ?? name,
        });

    public void Restore()
    {
        Show();
        if (WindowState == FormWindowState.Minimized) WindowState = FormWindowState.Normal;
        Activate();
    }

    public void OpenExternalTarget(string url)
    {
        if (!WorkLinks.Trusted(url)) return;
        Restore();
        Open(url);
    }

    private WorkPage Open(string url, AlertLink? activation = null)
    {
        var tab = new TabPage("업무") { UseVisualStyleBackColor = true };
        var page = new WorkPage(environment, url, quick: false, initialZoom: settings.ZoomFactor) { Dock = DockStyle.Fill };
        tab.Controls.Add(page);
        tabs.TabPages.Add(tab);
        tabs.SelectedTab = tab;
        if (activation != null) activations[page] = activation;

        page.TitleChanged += () => {
            string title = page.Caption.Trim();
            if (title.Length > 0) tab.Text = title.Length > 20 ? title[..19] + "…" : title;
            history.RecordVisit(page.Address, title);
        };
        page.AddressChanged += () => history.RecordVisit(page.Address, page.Caption);
        page.SignedOut += HandleSignedOut;
        page.OpenTab += address => Open(address);
        page.Ready += p => {
            history.RecordVisit(p.Address, p.Caption);
            if (activations.ContainsKey(p) || ((settings.NotificationsEnabled || trayPopup.Visible) && Current == p))
                p.ReadInbox(includeTasks: p == Current);
        };
        page.FeedResult += data => HandleFeedResult(page, data);
        page.TrayActionResult += data => {
            if (data.Type == "trayTaskResult")
            {
                trayPopup.CompleteCreateResult(data);
                if (data.Ok)
                {
                    RefreshAllWorkTabs();
                    Current?.ReadInbox(includeTasks: true);
                }
            }
            else if (data.Type == "trayCompleteResult")
            {
                trayPopup.CompleteDoneResult(data);
                if (data.Ok)
                {
                    RefreshAllWorkTabs();
                    Current?.ReadInbox(includeTasks: true);
                }
            }
        };
        page.Start();
        return page;
    }

    private void HandleFeedResult(WorkPage page, DesktopEvent data)
    {
        bool resolving = activations.TryGetValue(page, out var link);
        if (data.Type == "inboxUnavailable")
        {
            if (resolving) page.Warn("알림을 확인하려면 로그인 상태와 연결을 확인하세요.");
            return;
        }
        string nextKey = WorkLinks.AccountKey(data.User!);
        if (history.SwitchAccount(nextKey))
        {
            if (currentUser != null) NoticeFeed.ClearOsHistory();
            currentUser = data.User;
            cachedTasks = [];
            trayPopup.SetData(currentUser, cachedTasks);
        }
        else if (currentUser == null)
        {
            currentUser = data.User;
        }

        if (data.Tasks != null)
        {
            cachedTasks = data.Tasks;
            trayPopup.SetData(currentUser, cachedTasks);
        }

        if (resolving && link != null)
        {
            activations.Remove(page);
            var target = NoticeFeed.Resolve(link, data.User!, data.Items!);
            if (!link.IsPreview && target != WorkLinks.Inbox) page.MarkNotificationRead(link.Id);
            if (page.Address != target) page.Navigate(target);
            return;
        }

        if (!settings.NotificationsEnabled || page != Current) return;
        foreach (var item in feed.Update(data.User!, data.Items!))
        {
            string? title = data.Items!.FirstOrDefault(r => r.Id == item.Id)?.Title;
            try { NoticeFeed.Show(item, title); }
            catch (Exception) { page.Warn("Windows 알림을 표시할 수 없습니다. 수신함에서 확인하세요."); break; }
        }
    }

    private void HandleSignedOut()
    {
        if (currentUser == null && cachedTasks.Count == 0 && history.Recent.Count == 0) return;
        currentUser = null;
        cachedTasks = [];
        feed.Reset();
        history.Clear();
        NoticeFeed.ClearOsHistory();
        trayPopup.ResetForSignedOut();
    }

    private void HandleTrayCreateTask(string title, string idempotencyKey)
    {
        var page = Current ?? tabs.TabPages.Cast<TabPage>().SelectMany(t => t.Controls.OfType<WorkPage>()).FirstOrDefault();
        if (page == null)
        {
            trayPopup.CompleteCreateResult(new DesktopEvent("trayTaskResult", null, null, null, Ok: false, Error: "먼저 모아에 로그인해 주세요."));
            return;
        }
        string? req = page.SendTrayCreateTask(title, null, idempotencyKey);
        if (req == null)
        {
            trayPopup.CompleteCreateResult(new DesktopEvent("trayTaskResult", null, null, null, Ok: false, Error: "모아 업무 화면이 열린 상태에서 추가할 수 있습니다."));
            return;
        }
        trayPopup.SetPendingRequest(req);
    }

    private void HandleTrayCompleteTask(Guid taskId)
    {
        var page = Current ?? tabs.TabPages.Cast<TabPage>().SelectMany(t => t.Controls.OfType<WorkPage>()).FirstOrDefault();
        if (page == null || page.SendTrayCompleteTask(taskId) == null)
            trayPopup.CompleteDoneResult(new DesktopEvent("trayCompleteResult", null, null, null, Ok: false, Error: "작업을 완료 처리할 수 없습니다."));
    }

    private void CloseTab() => CloseTabAt(tabs.SelectedIndex);

    private void CloseTabAt(int index)
    {
        if (index < 0 || index >= tabs.TabPages.Count) return;
        var tab = tabs.TabPages[index];
        var page = tab.Controls.OfType<WorkPage>().SingleOrDefault();
        if (tabs.TabCount <= 1)
        {
            if (settings.CloseToTray) Hide();
            return;
        }
        if (page != null)
        {
            activations.Remove(page);
            history.RecordClosed(page.Address ?? page.Destination, page.Caption);
        }
        tabs.TabPages.RemoveAt(index);
        tab.Dispose();
        tabs.SelectedIndex = Math.Min(index, tabs.TabCount - 1);
    }

    private void ReopenClosedTab()
    {
        var item = history.PopClosed();
        if (item != null) Open(item.Url);
    }

    private void CycleTab(int delta)
    {
        if (tabs.TabCount <= 1) return;
        int next = (tabs.SelectedIndex + delta + tabs.TabCount) % tabs.TabCount;
        tabs.SelectedIndex = next;
    }

    private void RebuildHistoryDropdown()
    {
        historyButton.DropDownItems.Clear();
        var closedItem = historyButton.DropDownItems.Add("닫은 탭 다시 열기    Ctrl+Shift+T", null, (_, _) => ReopenClosedTab());
        closedItem.Enabled = history.ClosedCount > 0;
        historyButton.DropDownItems.Add(new ToolStripSeparator());
        if (history.Recent.Count == 0)
        {
            var empty = historyButton.DropDownItems.Add("최근 방문한 업무 화면이 없습니다");
            empty.Enabled = false;
            return;
        }
        foreach (var entry in history.Recent)
        {
            string label = entry.Title.Length > 34 ? entry.Title[..33] + "…" : entry.Title;
            string url = entry.Url;
            historyButton.DropDownItems.Add(label, null, (_, _) => Open(url));
        }
    }

    private void CopyCurrentLink()
    {
        string? url = Current?.Address ?? Current?.Destination;
        if (!WorkLinks.Trusted(url)) return;
        try { Clipboard.SetText(url!); }
        catch { }
    }

    private void OpenCurrentInBrowser()
    {
        string url = WorkLinks.Trusted(Current?.Address) ? Current!.Address! : WorkLinks.Home;
        WorkPage.External(url);
    }

    private void AdjustZoom(double? exact)
    {
        double next = exact ?? settings.ZoomFactor;
        double applied = Current?.SetZoom(next) ?? Math.Clamp(next, 0.5, 2.5);
        settings.ZoomFactor = applied;
        foreach (TabPage tab in tabs.TabPages)
            tab.Controls.OfType<WorkPage>().FirstOrDefault()?.SetZoom(applied);
        settings.Save();
    }

    private void ToggleFullScreen()
    {
        fullScreen = !fullScreen;
        if (fullScreen)
        {
            savedBorder = FormBorderStyle;
            savedWindowState = WindowState;
            FormBorderStyle = FormBorderStyle.None;
            WindowState = FormWindowState.Maximized;
        }
        else
        {
            FormBorderStyle = savedBorder;
            WindowState = savedWindowState;
        }
    }

    private void StartFocus(int minutes)
    {
        settings.FocusMinutes = minutes is 15 or 25 or 50 ? minutes : 25;
        settings.Save();
        focusTimer.Start(TimeSpan.FromMinutes(settings.FocusMinutes), DateTimeOffset.UtcNow);
        SyncFocusTick();
    }

    private void TogglePauseFocus()
    {
        var now = DateTimeOffset.UtcNow;
        if (focusTimer.State == FocusState.Running) focusTimer.Pause(now);
        else if (focusTimer.State == FocusState.Paused) focusTimer.Resume(now);
        SyncFocusTick();
    }

    private void StopFocus()
    {
        focusTimer.Stop();
        SyncFocusTick();
    }

    private void OnPowerModeChanged(object? sender, PowerModeChangedEventArgs e)
    {
        if (e.Mode == PowerModes.Resume && !IsDisposed && IsHandleCreated)
            BeginInvoke(SyncFocusTick);
    }

    private void SyncFocusTick()
    {
        var now = DateTimeOffset.UtcNow;
        bool finished = focusTimer.Tick(now);
        bool pauseAlerts = settings.PauseNotificationsDuringFocus && focusTimer.State == FocusState.Running;
        feed.SetPaused(pauseAlerts);

        focusButton.Text = focusTimer.State switch
        {
            FocusState.Running => $"집중 {FocusTimer.FormatRemaining(focusTimer.Remaining(now))}",
            FocusState.Paused => $"일시정지 {FocusTimer.FormatRemaining(focusTimer.Remaining(now))}",
            _ => "집중",
        };
        tray.Text = focusTimer.State == FocusState.Running
            ? $"모아 업무 · 집중 {FocusTimer.FormatRemaining(focusTimer.Remaining(now))}"
            : "모아 업무";
        trayPopup.UpdateFocus(focusTimer, settings.PauseNotificationsDuringFocus, now);

        if (finished)
        {
            Current?.ReadInbox(includeTasks: true);
            if (settings.NotificationsEnabled)
            {
                try
                {
                    new Microsoft.Toolkit.Uwp.Notifications.ToastContentBuilder()
                        .AddArgument("preview", "1")
                        .AddText("집중 타이머 완료")
                        .AddText("설정한 집중 시간이 끝났습니다. 보류된 알림을 확인합니다.")
                        .Show();
                }
                catch { }
            }
        }
    }

    private void ShowSettingsDialog()
    {
        using var dlg = new DesktopSettingsDialog(
            settings,
            hotkeyPrimary || hotkeyNumpad,
            Current?.WebViewVersion,
            onPreviewAlert: () => {
                try { NoticeFeed.ShowPreview(); }
                catch { Current?.Warn("Windows 알림 미리 보기를 표시할 수 없습니다."); }
            },
            onResetZoom: () => AdjustZoom(1.0),
            onApplied: () => {
                alertsMenuItem.Checked = settings.NotificationsEnabled;
                trayPopup.SetPresetMinutes(settings.FocusMinutes);
                SyncFocusTick();
            });
        dlg.ShowDialog(this);
    }

    private void Go(string address) { if (Current == null) Open(address); else Current.Navigate(address); }

    public void OpenNotification(AlertLink link)
    {
        Restore();
        if (link.IsPreview) { Go(WorkLinks.Inbox); return; }
        Open(WorkLinks.Inbox, link);
    }

    private void RefreshAllWorkTabs()
    {
        foreach (TabPage tab in tabs.TabPages)
            tab.Controls.OfType<WorkPage>().FirstOrDefault()?.WorkChanged();
    }

    private void SaveWindowState()
    {
        if (fullScreen) return;
        bool max = WindowState == FormWindowState.Maximized;
        var rect = WindowState == FormWindowState.Normal ? Bounds : RestoreBounds;
        settings.CaptureFrom(rect, max);
        settings.Save();
    }

    public void Compose()
    {
        if (quick is { IsDisposed: false })
        {
            quick.Show();
            quick.WindowState = FormWindowState.Normal;
            quick.TopMost = true;
            quick.TopMost = false;
            quick.Activate();
            return;
        }
        var dialog = new Form
        {
            Text = "모아 · 새 작업",
            Icon = Icon,
            Size = new Size(741, 791),
            MinimumSize = new Size(420, 400),
            StartPosition = FormStartPosition.CenterScreen,
        };
        quick = dialog;
        var page = new WorkPage(environment, WorkLinks.Mine, quick: true, initialZoom: settings.ZoomFactor) { Dock = DockStyle.Fill };
        dialog.Controls.Add(page);
        page.OpenTab += address => { Restore(); Open(address); };
        page.ComposerClosed += () => {
            RefreshAllWorkTabs();
            dialog.Close();
        };
        dialog.FormClosed += (_, _) => { quick = null; };
        dialog.Show();
        dialog.TopMost = true;
        dialog.TopMost = false;
        dialog.Activate();
        page.Start();
    }

    protected override void WndProc(ref Message m)
    {
        if (m.Msg == 0x0312 && (m.WParam.ToInt32() == QuickHotkeyPrimary || m.WParam.ToInt32() == QuickHotkeyNumpad))
        {
            Compose();
            return;
        }
        base.WndProc(ref m);
    }

    protected override bool ProcessCmdKey(ref Message msg, Keys keys)
    {
        if (keys == (Keys.Control | Keys.T)) { Open(WorkLinks.Home); return true; }
        if (keys == (Keys.Control | Keys.W)) { CloseTab(); return true; }
        if (keys == (Keys.Control | Keys.Shift | Keys.T)) { ReopenClosedTab(); return true; }
        if (keys == (Keys.Control | Keys.Tab)) { CycleTab(1); return true; }
        if (keys == (Keys.Control | Keys.Shift | Keys.Tab)) { CycleTab(-1); return true; }
        if (keys == (Keys.Control | Keys.R) || keys == Keys.F5) { Current?.RefreshPage(); return true; }
        if (keys == (Keys.Control | Keys.Shift | Keys.C)) { CopyCurrentLink(); return true; }
        if (keys == (Keys.Control | Keys.Oemplus) || keys == (Keys.Control | Keys.Add)) { AdjustZoom(settings.ZoomFactor + 0.1); return true; }
        if (keys == (Keys.Control | Keys.OemMinus) || keys == (Keys.Control | Keys.Subtract)) { AdjustZoom(settings.ZoomFactor - 0.1); return true; }
        if (keys == (Keys.Control | Keys.D0) || keys == (Keys.Control | Keys.NumPad0)) { AdjustZoom(1.0); return true; }
        if (keys == Keys.F11) { ToggleFullScreen(); return true; }
        return base.ProcessCmdKey(ref msg, keys);
    }
}
