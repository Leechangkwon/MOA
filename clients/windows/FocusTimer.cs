namespace Moa.Work;

internal enum FocusState
{
    Idle,
    Running,
    Paused
}

internal sealed class FocusTimer
{
    public FocusState State { get; private set; } = FocusState.Idle;
    public DateTimeOffset? EndsAtUtc { get; private set; }
    public TimeSpan PausedRemaining { get; private set; } = TimeSpan.Zero;
    public string? FocusTaskTitle { get; private set; }

    public void Start(TimeSpan duration, DateTimeOffset nowUtc, string? taskTitle = null)
    {
        if (duration < TimeSpan.FromSeconds(1)) duration = TimeSpan.FromSeconds(1);
        EndsAtUtc = nowUtc + duration;
        PausedRemaining = TimeSpan.Zero;
        FocusTaskTitle = string.IsNullOrWhiteSpace(taskTitle) ? null : taskTitle.Trim();
        State = FocusState.Running;
    }

    public void Pause(DateTimeOffset nowUtc)
    {
        if (State != FocusState.Running || !EndsAtUtc.HasValue) return;
        var rem = EndsAtUtc.Value - nowUtc;
        if (rem <= TimeSpan.Zero)
        {
            Stop();
            return;
        }
        PausedRemaining = rem;
        EndsAtUtc = null;
        State = FocusState.Paused;
    }

    public void Resume(DateTimeOffset nowUtc)
    {
        if (State != FocusState.Paused || PausedRemaining <= TimeSpan.Zero) return;
        EndsAtUtc = nowUtc + PausedRemaining;
        PausedRemaining = TimeSpan.Zero;
        State = FocusState.Running;
    }

    public void Stop()
    {
        State = FocusState.Idle;
        EndsAtUtc = null;
        PausedRemaining = TimeSpan.Zero;
        FocusTaskTitle = null;
    }

    public TimeSpan Remaining(DateTimeOffset nowUtc) => State switch
    {
        FocusState.Running when EndsAtUtc.HasValue =>
            EndsAtUtc.Value > nowUtc ? EndsAtUtc.Value - nowUtc : TimeSpan.Zero,
        FocusState.Paused => PausedRemaining,
        _ => TimeSpan.Zero,
    };

    public bool Tick(DateTimeOffset nowUtc)
    {
        if (State != FocusState.Running || !EndsAtUtc.HasValue) return false;
        if (EndsAtUtc.Value > nowUtc) return false;
        Stop();
        return true;
    }

    public static string FormatRemaining(TimeSpan ts)
    {
        if (ts < TimeSpan.Zero) ts = TimeSpan.Zero;
        int totalSeconds = (int)Math.Ceiling(ts.TotalSeconds);
        int hours = totalSeconds / 3600;
        int mins = (totalSeconds % 3600) / 60;
        int secs = totalSeconds % 60;
        return hours > 0 ? $"{hours}:{mins:D2}:{secs:D2}" : $"{mins:D2}:{secs:D2}";
    }
}
