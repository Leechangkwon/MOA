namespace Moa.Work;

internal sealed class DesktopSettingsDialog : Form
{
    private readonly CheckBox protocolCheck = new() { AutoSize = true, Text = "moawork: 업무 앱 링크 연결 등록 (브라우저 → PC 앱 열기)" };
    private readonly CheckBox closeToTrayCheck = new() { AutoSize = true, Text = "창 닫기 시 트레이에 계속 대기" };
    private readonly CheckBox alertsCheck = new() { AutoSize = true, Text = "Windows 업무 알림 사용" };
    private readonly CheckBox pauseFocusAlertsCheck = new() { AutoSize = true, Text = "집중 타이머 작동 중 Windows 알림 일시 중지" };
    private readonly ComboBox focusMinutesBox = new() { DropDownStyle = ComboBoxStyle.DropDownList, Width = 100 };

    public DesktopSettingsDialog(
        DesktopSettings settings,
        bool hotkeyActive,
        string? webViewVersion,
        Action onPreviewAlert,
        Action onResetZoom,
        Action onApplied)
    {
        Text = "모아 업무 · 데스크톱 설정";
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false;
        MinimizeBox = false;
        ShowInTaskbar = false;
        StartPosition = FormStartPosition.CenterParent;
        Size = new Size(490, 420);
        Font = new Font("맑은 고딕", 9);

        var body = new FlowLayoutPanel
        {
            Dock = DockStyle.Fill,
            FlowDirection = FlowDirection.TopDown,
            WrapContents = false,
            Padding = new Padding(18),
            AutoScroll = true,
        };

        string appVersion = typeof(DesktopSettingsDialog).Assembly.GetName().Version?.ToString(3) ?? "0.2.0";
        body.Controls.Add(new Label
        {
            AutoSize = true,
            Font = new Font("맑은 고딕", 10, FontStyle.Bold),
            Text = $"모아 업무 Windows x64 · v{appVersion}",
            Margin = new Padding(0, 0, 0, 4),
        });
        body.Controls.Add(new Label
        {
            AutoSize = true,
            ForeColor = Color.FromArgb(90, 98, 110),
            Text = $"WebView2 런타임: {(string.IsNullOrWhiteSpace(webViewVersion) ? "확인됨" : webViewVersion)} · 빠른 작성 단축키: {(hotkeyActive ? "Ctrl+Shift+= 활성" : "다른 앱에서 사용 중")}",
            Margin = new Padding(0, 0, 0, 12),
        });

        protocolCheck.Checked = ProtocolRegistrar.IsRegistered();
        closeToTrayCheck.Checked = settings.CloseToTray;
        alertsCheck.Checked = settings.NotificationsEnabled;
        pauseFocusAlertsCheck.Checked = settings.PauseNotificationsDuringFocus;
        focusMinutesBox.Items.AddRange(["15분", "25분", "50분"]);
        focusMinutesBox.SelectedIndex = settings.FocusMinutes switch { 15 => 0, 50 => 2, _ => 1 };

        protocolCheck.Margin = new Padding(0, 4, 0, 6);
        closeToTrayCheck.Margin = new Padding(0, 4, 0, 6);
        alertsCheck.Margin = new Padding(0, 4, 0, 6);
        pauseFocusAlertsCheck.Margin = new Padding(0, 4, 0, 10);

        var focusRow = new FlowLayoutPanel { AutoSize = true, FlowDirection = FlowDirection.LeftToRight, Margin = new Padding(0, 0, 0, 10) };
        focusRow.Controls.Add(new Label { AutoSize = true, Text = "기본 집중 시간:", Padding = new Padding(0, 5, 8, 0) });
        focusRow.Controls.Add(focusMinutesBox);

        var toolRow = new FlowLayoutPanel { AutoSize = true, FlowDirection = FlowDirection.LeftToRight, Margin = new Padding(0, 6, 0, 6) };
        var previewBtn = new Button { Text = "Windows 알림 미리 보기", AutoSize = true, Padding = new Padding(8, 4, 8, 4) };
        previewBtn.Click += (_, _) => onPreviewAlert();
        var resetZoomBtn = new Button { Text = "화면 배율 100% 초기화", AutoSize = true, Padding = new Padding(8, 4, 8, 4) };
        resetZoomBtn.Click += (_, _) => onResetZoom();
        toolRow.Controls.Add(previewBtn);
        toolRow.Controls.Add(resetZoomBtn);

        body.Controls.Add(protocolCheck);
        body.Controls.Add(closeToTrayCheck);
        body.Controls.Add(alertsCheck);
        body.Controls.Add(pauseFocusAlertsCheck);
        body.Controls.Add(focusRow);
        body.Controls.Add(toolRow);

        var footer = new FlowLayoutPanel
        {
            Dock = DockStyle.Bottom,
            Height = 50,
            FlowDirection = FlowDirection.RightToLeft,
            Padding = new Padding(14, 10, 14, 10),
        };
        var cancelBtn = new Button { Text = "닫기", DialogResult = DialogResult.Cancel, AutoSize = true };
        var saveBtn = new Button { Text = "저장", AutoSize = true };
        saveBtn.Click += (_, _) => {
            settings.CloseToTray = closeToTrayCheck.Checked;
            settings.NotificationsEnabled = alertsCheck.Checked;
            settings.PauseNotificationsDuringFocus = pauseFocusAlertsCheck.Checked;
            settings.FocusMinutes = focusMinutesBox.SelectedIndex switch { 0 => 15, 2 => 50, _ => 25 };
            settings.AutoRegisterProtocol = protocolCheck.Checked;
            if (protocolCheck.Checked) ProtocolRegistrar.Register(Application.ExecutablePath);
            else ProtocolRegistrar.Unregister();
            settings.Save();
            onApplied();
            DialogResult = DialogResult.OK;
            Close();
        };
        footer.Controls.Add(cancelBtn);
        footer.Controls.Add(saveBtn);

        Controls.Add(body);
        Controls.Add(footer);
        AcceptButton = saveBtn;
        CancelButton = cancelBtn;
    }
}
