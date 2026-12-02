namespace Moa.Work;

internal sealed class TrayPopupForm : Form
{
    private readonly Label userLabel = new() { AutoSize = true, Font = new Font("맑은 고딕", 9.5f, FontStyle.Bold) };
    private readonly CheckBox pinCheck = new()
    {
        Text = "고정",
        Appearance = Appearance.Button,
        AutoSize = true,
        FlatStyle = FlatStyle.Flat,
    };
    private readonly ComboBox focusPreset = new() { DropDownStyle = ComboBoxStyle.DropDownList, Width = 72 };
    private readonly Label focusClockLabel = new() { AutoSize = true, Font = new Font("맑은 고딕", 9.5f, FontStyle.Bold), Text = "25:00" };
    private readonly Button focusToggleBtn = new() { Text = "집중 시작", AutoSize = true };
    private readonly Button focusStopBtn = new() { Text = "종료", AutoSize = true, Enabled = false };
    private readonly Label focusHintLabel = new() { AutoSize = true, ForeColor = Color.FromArgb(90, 98, 110), Text = "집중 중 Windows 알림 일시 중지" };
    private readonly TextBox quickInput = new() { PlaceholderText = "빠른 작업 추가 (Enter)", Dock = DockStyle.Fill, MaxLength = 200 };
    private readonly Button quickSubmitBtn = new() { Text = "추가", AutoSize = true, Enabled = false };
    private readonly Label statusLabel = new() { AutoSize = true, MaximumSize = new Size(344, 0), Visible = false };
    private readonly FlowLayoutPanel taskList = new()
    {
        Dock = DockStyle.Fill,
        FlowDirection = FlowDirection.TopDown,
        WrapContents = false,
        AutoScroll = true,
        Padding = new Padding(4),
    };

    private readonly Action<string, string> onCreateTask;
    private readonly Action<Guid> onCompleteTask;
    private readonly Action<Guid> onOpenTask;
    private readonly Action onOpenCompose;
    private readonly Action onOpenMain;
    private readonly Action<int> onFocusStart;
    private readonly Action onFocusPauseResume;
    private readonly Action onFocusStop;

    private string? draftKey;
    private bool submitting;
    private string? activeRequest;

    public bool Pinned => pinCheck.Checked;

    public TrayPopupForm(
        Action<string, string> onCreateTask,
        Action<Guid> onCompleteTask,
        Action<Guid> onOpenTask,
        Action onOpenCompose,
        Action onOpenMain,
        Action<int> onFocusStart,
        Action onFocusPauseResume,
        Action onFocusStop)
    {
        this.onCreateTask = onCreateTask;
        this.onCompleteTask = onCompleteTask;
        this.onOpenTask = onOpenTask;
        this.onOpenCompose = onOpenCompose;
        this.onOpenMain = onOpenMain;
        this.onFocusStart = onFocusStart;
        this.onFocusPauseResume = onFocusPauseResume;
        this.onFocusStop = onFocusStop;

        Text = "모아 업무 · 트레이";
        FormBorderStyle = FormBorderStyle.SizableToolWindow;
        ShowInTaskbar = false;
        StartPosition = FormStartPosition.Manual;
        Size = new Size(396, 540);
        MinimumSize = new Size(340, 420);
        Font = new Font("맑은 고딕", 9);
        BackColor = Color.White;
        KeyPreview = true;

        var header = new Panel { Dock = DockStyle.Top, Height = 44, Padding = new Padding(10, 8, 10, 6), BackColor = Color.FromArgb(245, 247, 250) };
        var openComposeBtn = new Button { Text = "＋ 새 창", AutoSize = true, Anchor = AnchorStyles.Top | AnchorStyles.Right };
        var openMainBtn = new Button { Text = "모아 열기", AutoSize = true, Anchor = AnchorStyles.Top | AnchorStyles.Right };
        pinCheck.Anchor = AnchorStyles.Top | AnchorStyles.Right;
        userLabel.Location = new Point(10, 12);
        userLabel.Text = "계정 확인 중…";
        var headerRight = new FlowLayoutPanel
        {
            Dock = DockStyle.Right,
            AutoSize = true,
            FlowDirection = FlowDirection.LeftToRight,
            WrapContents = false,
            Margin = new Padding(0),
        };
        openComposeBtn.Click += (_, _) => onOpenCompose();
        openMainBtn.Click += (_, _) => onOpenMain();
        headerRight.Controls.Add(pinCheck);
        headerRight.Controls.Add(openComposeBtn);
        headerRight.Controls.Add(openMainBtn);
        header.Controls.Add(userLabel);
        header.Controls.Add(headerRight);

        var focusBar = new FlowLayoutPanel
        {
            Dock = DockStyle.Top,
            Height = 62,
            Padding = new Padding(10, 6, 10, 4),
            BackColor = Color.FromArgb(249, 250, 252),
            FlowDirection = FlowDirection.LeftToRight,
            WrapContents = true,
        };
        focusPreset.Items.AddRange(["15분", "25분", "50분"]);
        focusPreset.SelectedIndex = 1;
        focusToggleBtn.Click += (_, _) => {
            if (focusStopBtn.Enabled) onFocusPauseResume();
            else onFocusStart(SelectedMinutes());
        };
        focusStopBtn.Click += (_, _) => onFocusStop();
        focusBar.Controls.Add(focusPreset);
        focusBar.Controls.Add(focusClockLabel);
        focusBar.Controls.Add(focusToggleBtn);
        focusBar.Controls.Add(focusStopBtn);
        focusBar.Controls.Add(focusHintLabel);

        var quickPanel = new Panel { Dock = DockStyle.Top, Height = 46, Padding = new Padding(10, 6, 10, 6) };
        var quickLayout = new TableLayoutPanel { Dock = DockStyle.Fill, ColumnCount = 2 };
        quickLayout.ColumnStyles.Add(new ColumnStyle(SizeType.Percent, 100));
        quickLayout.ColumnStyles.Add(new ColumnStyle(SizeType.AutoSize));
        quickLayout.Controls.Add(quickInput, 0, 0);
        quickLayout.Controls.Add(quickSubmitBtn, 1, 0);
        quickPanel.Controls.Add(quickLayout);

        statusLabel.Dock = DockStyle.Top;
        statusLabel.Padding = new Padding(12, 4, 12, 6);

        quickInput.TextChanged += (_, _) => {
            if (!submitting) draftKey = null;
            quickSubmitBtn.Enabled = !submitting && !string.IsNullOrWhiteSpace(quickInput.Text);
        };
        quickInput.KeyDown += (_, e) => {
            if (e.KeyCode == Keys.Enter)
            {
                e.SuppressKeyPress = true;
                SubmitQuickTask();
            }
        };
        quickSubmitBtn.Click += (_, _) => SubmitQuickTask();

        Controls.Add(taskList);
        Controls.Add(statusLabel);
        Controls.Add(quickPanel);
        Controls.Add(focusBar);
        Controls.Add(header);

        KeyDown += (_, e) => { if (e.KeyCode == Keys.Escape) { e.SuppressKeyPress = true; Hide(); } };
        Deactivate += (_, _) => { if (!pinCheck.Checked) Hide(); };
        FormClosing += (_, e) => {
            if (e.CloseReason == CloseReason.UserClosing)
            {
                e.Cancel = true;
                Hide();
            }
        };
    }

    public int SelectedMinutes() => focusPreset.SelectedIndex switch { 0 => 15, 2 => 50, _ => 25 };

    public void SetPresetMinutes(int mins) => focusPreset.SelectedIndex = mins switch { 15 => 0, 50 => 2, _ => 1 };

    public void ToggleNearCursor()
    {
        if (Visible)
        {
            Hide();
            return;
        }
        var screen = Screen.FromPoint(Cursor.Position).WorkingArea;
        int x = Math.Clamp(Cursor.Position.X - Width + 24, screen.Left + 8, Math.Max(screen.Left + 8, screen.Right - Width - 8));
        int y = Math.Clamp(Cursor.Position.Y - Height - 12, screen.Top + 8, Math.Max(screen.Top + 8, screen.Bottom - Height - 8));
        Location = new Point(x, y);
        Show();
        Activate();
        quickInput.Focus();
    }

    public void UpdateFocus(FocusTimer timer, bool pauseAlerts, DateTimeOffset nowUtc)
    {
        var rem = timer.Remaining(nowUtc);
        if (timer.State == FocusState.Running)
        {
            focusClockLabel.Text = FocusTimer.FormatRemaining(rem);
            focusToggleBtn.Text = "일시정지";
            focusStopBtn.Enabled = true;
            focusPreset.Enabled = false;
            focusHintLabel.Text = pauseAlerts ? "집중 중 · Windows 알림 일시 중지됨" : "집중 타이머 실행 중";
            focusHintLabel.ForeColor = Color.FromArgb(15, 118, 110);
        }
        else if (timer.State == FocusState.Paused)
        {
            focusClockLabel.Text = FocusTimer.FormatRemaining(rem);
            focusToggleBtn.Text = "계속";
            focusStopBtn.Enabled = true;
            focusPreset.Enabled = false;
            focusHintLabel.Text = "일시정지됨";
            focusHintLabel.ForeColor = Color.FromArgb(146, 64, 14);
        }
        else
        {
            focusClockLabel.Text = $"{SelectedMinutes():D2}:00";
            focusToggleBtn.Text = "집중 시작";
            focusStopBtn.Enabled = false;
            focusPreset.Enabled = true;
            focusHintLabel.Text = pauseAlerts ? "집중 중 Windows 알림 일시 중지" : "집중 중에도 알림 유지";
            focusHintLabel.ForeColor = Color.FromArgb(90, 98, 110);
        }
    }

    public void SetData(string? user, IReadOnlyList<TrayTask> tasks)
    {
        userLabel.Text = string.IsNullOrWhiteSpace(user) ? "로그인 필요" : $"@{user}";
        taskList.SuspendLayout();
        try
        {
            while (taskList.Controls.Count > 0)
            {
                var c = taskList.Controls[0];
                taskList.Controls.RemoveAt(0);
                c.Dispose();
            }
            if (tasks.Count == 0)
            {
                taskList.Controls.Add(new Label
                {
                    AutoSize = true,
                    Padding = new Padding(8, 12, 8, 12),
                    ForeColor = Color.FromArgb(100, 108, 120),
                    Text = string.IsNullOrWhiteSpace(user) ? "로그인하면 내 작업이 표시됩니다." : "표시할 미완료 작업이 없습니다.",
                });
                return;
            }
            foreach (var t in tasks)
            {
                var row = new Panel
                {
                    Width = Math.Max(310, taskList.ClientSize.Width - 24),
                    Height = 52,
                    Margin = new Padding(2, 2, 2, 4),
                    Padding = new Padding(6, 6, 6, 6),
                    BackColor = Color.FromArgb(248, 250, 252),
                };
                var doneBtn = new Button
                {
                    Text = "✓",
                    Width = 28,
                    Height = 28,
                    Location = new Point(6, 11),
                    FlatStyle = FlatStyle.Flat,
                };
                var taskId = t.Id;
                doneBtn.Click += (_, _) => {
                    doneBtn.Enabled = false;
                    onCompleteTask(taskId);
                };
                var openBtn = new LinkLabel
                {
                    AutoSize = false,
                    Location = new Point(42, 6),
                    Size = new Size(row.Width - 52, 20),
                    Text = t.Title,
                    LinkBehavior = LinkBehavior.HoverUnderline,
                    AutoEllipsis = true,
                };
                openBtn.LinkClicked += (_, _) => {
                    if (!pinCheck.Checked) Hide();
                    onOpenTask(taskId);
                };
                string meta = string.Join(" · ", new[] { t.Bucket, t.ProjectTitle, t.Due != null ? "마감 " + t.Due : null }
                    .Where(s => !string.IsNullOrWhiteSpace(s)));
                var metaLabel = new Label
                {
                    Location = new Point(42, 28),
                    Size = new Size(row.Width - 52, 18),
                    ForeColor = Color.FromArgb(95, 104, 118),
                    Font = new Font("맑은 고딕", 8.2f),
                    Text = meta,
                    AutoEllipsis = true,
                };
                row.Controls.Add(doneBtn);
                row.Controls.Add(openBtn);
                row.Controls.Add(metaLabel);
                taskList.Controls.Add(row);
            }
        }
        finally
        {
            taskList.ResumeLayout();
        }
    }

    public void ResetForSignedOut()
    {
        submitting = false;
        draftKey = null;
        activeRequest = null;
        statusLabel.Visible = false;
        SetData(null, []);
    }

    public void SetPendingRequest(string req) => activeRequest = req;

    public void CompleteCreateResult(DesktopEvent ev)
    {
        if (activeRequest != null && ev.Request != null && ev.Request != activeRequest) return;
        submitting = false;
        activeRequest = null;
        if (ev.Ok)
        {
            draftKey = null;
            quickInput.Text = "";
            ShowStatus("작업을 추가했습니다.", isError: false);
        }
        else
        {
            ShowStatus($"저장 실패(초안 유지): {ev.Error ?? "다시 시도하세요."}", isError: true);
        }
        quickSubmitBtn.Enabled = !string.IsNullOrWhiteSpace(quickInput.Text);
    }

    public void CompleteDoneResult(DesktopEvent ev)
    {
        if (!ev.Ok) ShowStatus(ev.Error ?? "완료 처리하지 못했습니다.", isError: true);
        else ShowStatus("작업을 완료했습니다.", isError: false);
    }

    private void SubmitQuickTask()
    {
        string title = quickInput.Text.Trim();
        if (submitting || string.IsNullOrEmpty(title)) return;
        draftKey ??= Guid.NewGuid().ToString("D");
        submitting = true;
        quickSubmitBtn.Enabled = false;
        ShowStatus("저장 중…", isError: false);
        onCreateTask(title, draftKey);
    }

    public void ShowStatus(string text, bool isError)
    {
        statusLabel.Text = text;
        statusLabel.ForeColor = isError ? Color.FromArgb(180, 35, 24) : Color.FromArgb(15, 118, 110);
        statusLabel.BackColor = isError ? Color.FromArgb(254, 242, 242) : Color.FromArgb(240, 253, 250);
        statusLabel.Visible = !string.IsNullOrWhiteSpace(text);
    }
}
