using Microsoft.Toolkit.Uwp.Notifications;
using Microsoft.VisualBasic.ApplicationServices;

namespace Moa.Work;

internal sealed class DesktopApplication : WindowsFormsApplicationBase
{
    private MainWindow? shell;
    private readonly Queue<AlertLink> waiting = new();
    private readonly object sync = new();

    public DesktopApplication()
    {
        IsSingleInstance = true;
        ShutdownStyle = ShutdownMode.AfterMainFormCloses;
    }
    protected override void OnCreateMainForm()
    {
        var window = new MainWindow();
        MainForm = window;
        ToastNotificationManagerCompat.OnActivated += args => {
            var link = AlertLink.Parse(args.Argument);
            if (link == null) return;
            lock (sync) {
                if (shell == null) { waiting.Enqueue(link); return; }
                if (!shell.IsDisposed && shell.IsHandleCreated)
                    shell.BeginInvoke(() => shell.OpenNotification(link));
            }
        };
        window.Shown += (_, _) => {
            lock (sync) {
                shell = window;
                while (waiting.TryDequeue(out var link)) window.OpenNotification(link);
            }
        };
        window.FormClosed += (_, _) => { lock (sync) shell = null; };
    }
    protected override void OnStartupNextInstance(StartupNextInstanceEventArgs e)
    {
        base.OnStartupNextInstance(e);
        shell?.Restore();
    }
}

internal static class Program
{
    [STAThread]
    private static void Main(string[] args)
    {
        ApplicationConfiguration.Initialize();
        new DesktopApplication().Run(args);
    }
}
