using Microsoft.Toolkit.Uwp.Notifications;
using Microsoft.VisualBasic.ApplicationServices;

namespace Moa.Work;

internal sealed class DesktopApplication : WindowsFormsApplicationBase
{
    private readonly string? initialTarget;
    private MainWindow? shell;
    private readonly Queue<AlertLink> waitingAlerts = new();
    private readonly Queue<string> waitingUrls = new();
    private readonly object sync = new();

    public DesktopApplication(string? initialTarget)
    {
        this.initialTarget = initialTarget;
        IsSingleInstance = true;
        ShutdownStyle = ShutdownMode.AfterMainFormCloses;
    }

    protected override void OnCreateMainForm()
    {
        var window = new MainWindow(initialTarget);
        MainForm = window;
        ToastNotificationManagerCompat.OnActivated += args => {
            var link = AlertLink.Parse(args.Argument);
            if (link == null) return;
            lock (sync)
            {
                if (shell == null) { waitingAlerts.Enqueue(link); return; }
                if (!shell.IsDisposed && shell.IsHandleCreated)
                    shell.BeginInvoke(() => shell.OpenNotification(link));
            }
        };
        window.Shown += (_, _) => {
            lock (sync)
            {
                shell = window;
                while (waitingAlerts.TryDequeue(out var link)) window.OpenNotification(link);
                while (waitingUrls.TryDequeue(out var url)) window.OpenExternalTarget(url);
            }
        };
        window.FormClosed += (_, _) => { lock (sync) shell = null; };
    }

    protected override void OnStartupNextInstance(StartupNextInstanceEventArgs e)
    {
        base.OnStartupNextInstance(e);
        string? target = WorkLinks.ParseCommandLine(e.CommandLine);
        lock (sync)
        {
            if (shell == null)
            {
                if (target != null) waitingUrls.Enqueue(target);
                return;
            }
            if (!shell.IsDisposed && shell.IsHandleCreated)
            {
                shell.BeginInvoke(() => {
                    if (target != null) shell.OpenExternalTarget(target);
                    else shell.Restore();
                });
            }
        }
    }
}

internal static class Program
{
    [STAThread]
    private static int Main(string[] args)
    {
        if (args.Any(a => a.Equals("--register-protocol", StringComparison.OrdinalIgnoreCase)))
            return ProtocolRegistrar.Register(Application.ExecutablePath) ? 0 : 1;
        if (args.Any(a => a.Equals("--unregister-protocol", StringComparison.OrdinalIgnoreCase)))
            return ProtocolRegistrar.Unregister() ? 0 : 1;

        ApplicationConfiguration.Initialize();
        string? initialTarget = WorkLinks.ParseCommandLine(args);
        new DesktopApplication(initialTarget).Run(args);
        return 0;
    }
}
