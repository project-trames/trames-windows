// SPDX-License-Identifier: GPL-3.0-or-later
//! Native power notifications invalidate the existing read-only vDSO clock.
//! No timer, message loop, sampling worker, or hot guest-entry check.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Weak,
};
use trames_shared::monotonic::ClockObserver;
use windows_sys::Win32::{System::Power::*, UI::WindowsAndMessaging::*};

#[derive(Default)]
pub(super) struct Power {
    suspended: AtomicBool,
    observers: Mutex<Vec<Weak<dyn ClockObserver>>>,
}
impl Power {
    pub fn shared() -> Result<&'static Self> {
        static POWER: OnceLock<std::result::Result<&'static Power, String>> = OnceLock::new();
        POWER
            .get_or_init(|| Self::register().map_err(|e| e.to_string()))
            .as_ref()
            .copied()
            .map_err(|e| Error(e.clone()))
    }
    fn register() -> Result<&'static Self> {
        let mut state = Box::<Self>::default();
        let parameters = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(notification),
            Context: (&raw mut *state).cast(),
        };
        let mut registration = std::ptr::null_mut();
        let status = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                (&raw const parameters).cast_mut().cast(),
                &mut registration,
            )
        };
        if status != 0 {
            return Err(Error(format!(
                "PowerRegisterSuspendResumeNotification: {status}"
            )));
        }
        // Exactly one registration and stable callback context live with the
        // process-owned WHP partition. Windows releases its handle at exit.
        Ok(Box::leak(state))
    }
    pub fn suspended(&self) -> bool {
        self.suspended.load(Ordering::Acquire)
    }
    pub fn observe(&self, observer: Arc<dyn ClockObserver>) {
        let mut observers = self.observers.lock().unwrap();
        observers.retain(|p| p.strong_count() != 0);
        observers.push(Arc::downgrade(&observer));
        drop(observers);
        // Cover registration racing a power notification; publication samples
        // the current suspended flag under the Clock's existing writer lock.
        observer.clock_changed();
    }
    fn changed(&self, event: u32) {
        let suspended = match event {
            PBT_APMSUSPEND => true,
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND | PBT_APMRESUMECRITICAL => false,
            _ => return,
        };
        self.suspended.store(suspended, Ordering::Release);
        let live = {
            let mut observers = self.observers.lock().unwrap();
            let live: Vec<_> = observers.iter().filter_map(Weak::upgrade).collect();
            observers.retain(|p| p.strong_count() != 0);
            live
        };
        // Suspend publishes frequency=0 before acknowledging Windows. Resume
        // republishes host wall/boot time, even if TSC did not advance in sleep.
        for observer in live {
            observer.clock_changed();
        }
    }
}
unsafe extern "system" fn notification(
    context: *const std::ffi::c_void,
    event: u32,
    _: *const std::ffi::c_void,
) -> u32 {
    // SAFETY: one process-lifetime registration owns this stable Power object.
    unsafe { &*context.cast::<Power>() }.changed(event);
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use trames_engine::Cpu as _;
    #[test]
    fn power_notifications_invalidate_and_rebase_the_original_clock_page() {
        let mut memory = trames_memory::Memory::default();
        let base = trames_linux::vdso::install(&mut memory).unwrap();
        let clock = trames_linux::vdso::bind(
            &mut memory,
            base,
            Arc::new(|| {
                let Some(sample) = Cpu::clock_sample() else {
                    return Default::default();
                };
                trames_linux::vdso::TimeBase {
                    counter_includes_suspend: true,
                    counter: sample.ticks,
                    frequency: sample.frequency,
                    realtime_seconds: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_secs(),
                    ..Default::default()
                }
            }),
        )
        .unwrap()
        .unwrap();
        Cpu::observe_clock(clock);
        let power = Power::shared().unwrap();
        let read = |offset| {
            u64::from_le_bytes(
                memory
                    .read_array::<8>(base + trames_linux::vdso::DATA + offset)
                    .unwrap(),
            )
        };
        let sequence = read(0);
        assert!(read(16) > 0);
        // Exercise the registered callback itself without sleeping the user's PC.
        unsafe {
            notification(
                (power as *const Power).cast(),
                PBT_APMSUSPEND,
                std::ptr::null(),
            )
        };
        let suspended_frequency = read(16);
        let suspended_sequence = read(0);
        unsafe {
            notification(
                (power as *const Power).cast(),
                PBT_APMRESUMEAUTOMATIC,
                std::ptr::null(),
            )
        };
        assert_eq!(suspended_frequency, 0);
        assert!(suspended_sequence > sequence);
        assert!(read(0) > suspended_sequence && read(16) > 0);
        assert!(read(48) > 1_700_000_000);
        assert!(memory
            .check(
                base + trames_linux::vdso::DATA,
                8,
                trames_memory::Access::Write
            )
            .is_err());
    }
}
