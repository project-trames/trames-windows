// SPDX-License-Identifier: GPL-3.0-or-later
namespace Trames.WinUI;

internal sealed class SingleInstance : IDisposable
{
    private readonly Mutex mutex;
    private readonly EventWaitHandle wakeEvent;
    private RegisteredWaitHandle? registration;

    private static string MutexName => $"Local\\ProjectTrames.Manager.{AppChannel.Name}";
    private static string WakeEventName => $"Local\\ProjectTrames.Manager.Wake.{AppChannel.Name}";

    private SingleInstance(Mutex mutex, EventWaitHandle wakeEvent)
    {
        this.mutex = mutex;
        this.wakeEvent = wakeEvent;
    }

    public static SingleInstance? TryAcquire(bool signalExisting)
    {
        var mutex = new Mutex(true, MutexName, out var createdNew);
        if (!createdNew)
        {
            mutex.Dispose();
            if (signalExisting)
            {
                try
                {
                    using var existing = EventWaitHandle.OpenExisting(WakeEventName);
                    existing.Set();
                }
                catch { }
            }
            return null;
        }

        var wakeEvent = new EventWaitHandle(false, EventResetMode.AutoReset, WakeEventName);
        return new SingleInstance(mutex, wakeEvent);
    }

    public void ListenForWakeup(Action onWake)
    {
        registration?.Unregister(null);
        registration = ThreadPool.RegisterWaitForSingleObject(
            wakeEvent,
            (_, timedOut) => { if (!timedOut) onWake(); },
            null,
            Timeout.Infinite,
            executeOnlyOnce: false);
    }

    public void Dispose()
    {
        try { registration?.Unregister(null); } catch { }
        registration = null;
        try { wakeEvent.Dispose(); } catch { }
        try { mutex.ReleaseMutex(); } catch { }
        try { mutex.Dispose(); } catch { }
    }
}
