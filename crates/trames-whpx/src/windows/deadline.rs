// SPDX-License-Identifier: GPL-3.0-or-later
//! Native one-shot cancellation on the original vCPU. No Rust timer thread.
use super::*;
use std::{
    ffi::c_void,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::Duration,
};
use windows_sys::Win32::{Foundation::FILETIME, System::Threading::*};
pub(super) struct Timer(Arc<State>);
struct Context {
    cancellation: Cancellation,
    expired: AtomicBool,
}
struct State {
    handle: PTP_TIMER,
    context: Box<Context>,
    armed: AtomicBool,
}
// SAFETY: immutable native handle/context, explicit callback rundown before
// close, and each arm's unique guard excludes another native arm/cancel.
unsafe impl Send for State {}
unsafe impl Sync for State {}
unsafe extern "system" fn expire(_: PTP_CALLBACK_INSTANCE, context: *mut c_void, _: PTP_TIMER) {
    let context = unsafe { &*context.cast::<Context>() };
    context.expired.store(true, Relaxed);
    let _ = context.cancellation.cancel();
}
impl Timer {
    pub fn new(cancellation: Cancellation) -> Result<Self> {
        let mut context = Box::new(Context {
            cancellation,
            expired: AtomicBool::new(false),
        });
        let handle = unsafe {
            CreateThreadpoolTimer(Some(expire), (&raw mut *context).cast(), std::ptr::null())
        };
        if handle == 0 {
            return Err(Error(format!(
                "CreateThreadpoolTimer: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(Self(Arc::new(State {
            handle,
            context,
            armed: AtomicBool::new(false),
        })))
    }
    pub fn expired(&self) -> bool {
        self.0.context.expired.load(Relaxed)
    }
    pub fn arm(&self, delay: Duration) -> Result<Deadline> {
        if self.0.armed.swap(true, Relaxed) {
            return Err(Error("overlapping WHPX deadline arms".into()));
        }
        self.0.context.expired.store(false, Relaxed);
        let ticks = delay.as_nanos().div_ceil(100).max(1).min(i64::MAX as u128) as i64;
        let due = (-ticks) as u64;
        let time = FILETIME {
            dwLowDateTime: due as u32,
            dwHighDateTime: (due >> 32) as u32,
        };
        unsafe {
            SetThreadpoolTimer(self.0.handle, &time, 0, 0);
        }
        Ok(Deadline(self.0.clone()))
    }
}
pub(super) struct Deadline(Arc<State>);
impl Drop for Deadline {
    fn drop(&mut self) {
        // Drain an already-running callback before another task can arm this
        // timer. The callback only cancels the retained CPU, never a guest lock.
        unsafe {
            SetThreadpoolTimer(self.0.handle, std::ptr::null(), 0, 0);
            WaitForThreadpoolTimerCallbacks(self.0.handle, 1);
        }
        self.0.armed.store(false, Relaxed);
    }
}
impl Drop for State {
    fn drop(&mut self) {
        unsafe {
            CloseThreadpoolTimer(self.handle);
        }
    }
}
pub(super) struct Interrupt {
    cancellation: Cancellation,
    requested: crate::run_request::Requests,
    retired: AtomicBool,
}
impl Interrupt {
    pub fn new(cancellation: Cancellation) -> Arc<Self> {
        Arc::new(Self {
            cancellation,
            requested: Default::default(),
            retired: AtomicBool::new(false),
        })
    }
    pub const MEMORY: u8 = crate::run_request::MEMORY;
    pub const TLB: u8 = crate::run_request::TLB;
    pub fn request_tlb(&self) -> Result<bool> {
        let running = self.requested.request_tlb();
        if running {
            self.cancellation.cancel()?;
        }
        Ok(running)
    }
    pub fn take_tlb(&self) -> bool {
        self.requested.take_tlb()
    }
    pub fn running(&self) -> bool {
        self.requested.running()
    }

    pub fn take_requests(&self) -> u8 {
        self.requested.take()
    }
    pub fn peek_requests(&self) -> u8 {
        self.requested.peek()
    }
    pub fn ordinary_requested(&self) -> bool {
        self.requested.ordinary()
    }
    pub fn enter_run(&self) -> Option<crate::run_request::Running<'_>> {
        self.requested.enter()
    }
    pub fn retire(&self) {
        self.retired.store(true, Relaxed);
    }
}
impl trames_execution::ExecutionInterrupt for Interrupt {
    fn request_memory_exit(&self) {
        if !self.retired.load(Relaxed) && self.requested.request(Self::MEMORY) {
            let _ = self.cancellation.cancel();
        }
    }
    fn request_exit(&self) {
        if !self.retired.load(Relaxed) && self.requested.request(crate::run_request::ORDINARY) {
            let _ = self.cancellation.cancel();
        }
    }
}

impl trames_memory::TlbInterrupt for Interrupt {
    type Error = Error;
    fn request_tlb(&self) -> Result<bool> {
        Interrupt::request_tlb(self)
    }
    fn running(&self) -> bool {
        Interrupt::running(self)
    }
}
