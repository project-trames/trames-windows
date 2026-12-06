// SPDX-License-Identifier: GPL-3.0-or-later
//! Cancel only the exact synchronous operation retained on its original I/O
//! worker. The native timer is armed only during cancellation, covering the
//! pre-ReadFile race without a Rust pump or polling message bus.
use std::{
    ffi::c_void,
    marker::PhantomData,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    rc::Rc,
    sync::Mutex,
};
use windows_sys::Win32::{
    Foundation::*,
    System::{IO::CancelSynchronousIo, Threading::*},
};
struct Pending {
    thread: Option<OwnedHandle>,
    done: bool,
    closing: bool,
}
struct Context {
    pending: Mutex<Pending>,
}
pub(super) struct Cancellation {
    timer: PTP_TIMER,
    context: Box<Context>,
}
// Native callbacks only inspect the retained handle under its operation gate;
// callback rundown precedes release and another operation on that worker.
unsafe extern "system" fn retry(_: PTP_CALLBACK_INSTANCE, context: *mut c_void, _: PTP_TIMER) {
    let context = unsafe { &*context.cast::<Context>() };
    let pending = context.pending.lock().unwrap();
    if pending.closing && !pending.done {
        if let Some(thread) = &pending.thread {
            unsafe {
                CancelSynchronousIo(thread.as_raw_handle());
            }
        }
    }
}
impl Cancellation {
    pub(super) fn new() -> std::io::Result<Self> {
        let mut context = Box::new(Context {
            pending: Mutex::new(Pending {
                thread: None,
                done: true,
                closing: false,
            }),
        });
        let timer = unsafe {
            CreateThreadpoolTimer(Some(retry), (&raw mut *context).cast(), std::ptr::null())
        };
        if timer == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self { timer, context })
    }
    pub(super) fn begin(&self) -> std::io::Result<Option<Running<'_>>> {
        let mut handle = std::ptr::null_mut();
        if unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                GetCurrentThread(),
                GetCurrentProcess(),
                &mut handle,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let thread = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut pending = self.context.pending.lock().unwrap();
        if pending.closing {
            return Ok(None);
        }
        assert!(
            pending.done && pending.thread.is_none(),
            "one original operation per stream"
        );
        pending.thread = Some(thread);
        pending.done = false;
        Ok(Some(Running {
            cancellation: self,
            _same_thread: PhantomData,
        }))
    }
    pub(super) fn close(&self) {
        let mut pending = self.context.pending.lock().unwrap();
        if pending.closing {
            return;
        }
        pending.closing = true;
        if !pending.done {
            // CancelSynchronousIo is not sticky before an operation starts.
            // Retry only this closing operation until its completing worker
            // marks done and drains the callback before returning to the pool.
            let due = FILETIME {
                dwLowDateTime: u32::MAX,
                dwHighDateTime: u32::MAX,
            };
            unsafe {
                SetThreadpoolTimer(self.timer, &due, 1, 0);
            }
            if let Some(thread) = &pending.thread {
                unsafe {
                    CancelSynchronousIo(thread.as_raw_handle());
                }
            }
        }
    }
    fn finish(&self) {
        self.context.pending.lock().unwrap().done = true;
        unsafe {
            SetThreadpoolTimer(self.timer, std::ptr::null(), 0, 0);
            WaitForThreadpoolTimerCallbacks(self.timer, 1);
        }
        self.context.pending.lock().unwrap().thread = None;
    }
}
pub(super) struct Running<'a> {
    cancellation: &'a Cancellation,
    _same_thread: PhantomData<Rc<()>>,
}
impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.cancellation.finish();
    }
}
impl Drop for Cancellation {
    fn drop(&mut self) {
        debug_assert!(self.context.pending.lock().unwrap().done);
        unsafe {
            SetThreadpoolTimer(self.timer, std::ptr::null(), 0, 0);
            WaitForThreadpoolTimerCallbacks(self.timer, 1);
            CloseThreadpoolTimer(self.timer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::File,
        io::{Read, Write},
        sync::{Arc, mpsc},
        time::Duration,
    };
    fn pipe() -> (File, File) {
        let (mut r, mut w) = (std::ptr::null_mut(), std::ptr::null_mut());
        assert_ne!(
            unsafe {
                windows_sys::Win32::System::Pipes::CreatePipe(
                    &mut r,
                    &mut w,
                    std::ptr::null(),
                    4096,
                )
            },
            0
        );
        unsafe { (File::from_raw_handle(r), File::from_raw_handle(w)) }
    }
    #[test]
    fn cancellation_before_native_read_starts_covers_the_race_and_cannot_cancel_later_worker_io() {
        std::thread::scope(|scope| {
            let (mut read_a, _write_a) = pipe();
            let (mut read_b, mut write_b) = pipe();
            let a = Arc::new(Cancellation::new().unwrap());
            let b = Arc::new(Cancellation::new().unwrap());
            let (ready, started) = mpsc::channel();
            let (begin, wait) = mpsc::channel();
            let (done, finished) = mpsc::channel();
            let worker_a = a.clone();
            let worker = scope.spawn(move || {
                let result = {
                    let _operation = worker_a.begin().unwrap().unwrap();
                    ready.send(1).unwrap();
                    wait.recv().unwrap();
                    read_a.read(&mut [0u8; 1])
                };
                done.send((1, result.map(|count| (count, 0)))).unwrap();
                let result = {
                    let _operation = b.begin().unwrap().unwrap();
                    ready.send(2).unwrap();
                    let mut byte = [0u8; 1];
                    read_b.read(&mut byte).map(|count| (count, byte[0]))
                };
                done.send((2, result)).unwrap();
            });
            assert_eq!(started.recv_timeout(Duration::from_secs(3)).unwrap(), 1);
            a.close(); // Native read has definitely not started yet.
            begin.send(()).unwrap();
            let (tag, result) = finished.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(tag, 1);
            assert_eq!(
                result.unwrap_err().raw_os_error(),
                Some(ERROR_OPERATION_ABORTED as i32)
            );
            assert_eq!(started.recv_timeout(Duration::from_secs(3)).unwrap(), 2);
            a.close();
            std::thread::sleep(Duration::from_millis(20));
            assert!(matches!(
                finished.try_recv(),
                Err(mpsc::TryRecvError::Empty)
            ));
            write_b.write_all(b"z").unwrap();
            let (tag, result) = finished.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(tag, 2);
            assert_eq!(result.unwrap(), (1, b'z'));
            worker.join().unwrap();
        });
    }
}
