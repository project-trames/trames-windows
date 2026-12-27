// SPDX-License-Identifier: GPL-3.0-or-later
//! WHPX imports live D3DKMT pages into exclusively offered guest frames.
use super::monitor::Monitor;
use std::sync::Arc;
use trames_memory::SharedMapping;
use trames_platform::dxg::{self, Completion, MappedMemory};
use trames_platform::fd::{AsRawFd, OwnedFd};
use trames_vfs::dxg::wire::{Aperture, Server};
use trames_vulkan::transport::GuestRam;
use trames_wayland::device::Events;
use windows_sys::Win32::System::Threading::{
    CloseThreadpoolWait, CreateThreadpoolWait, SetThreadpoolWait, WaitForThreadpoolWaitCallbacks,
    PTP_CALLBACK_INSTANCE, PTP_WAIT,
};

type Map = unsafe extern "C" fn(usize, *mut u8, usize, u32) -> i32;
struct Window {
    ram: Arc<dyn GuestRam>,
    map: Map,
    irq: Arc<dyn Events>,
}
struct Binding {
    pin: SharedMapping,
    offset: usize,
    map: Map,
}
impl Drop for Binding {
    fn drop(&mut self) {
        // SAFETY: the CPU owner has revoked every guest user mapping, and
        // the monitor retains this pin and the native mapping through return.
        let ok = unsafe {
            (self.map)(
                self.offset,
                self.pin.allocation_pointer(),
                self.pin.allocation_len(),
                2,
            )
        };
        if ok == 0 {
            // Continuing would give the allocator a stale native mapping.
            std::process::abort();
        }
    }
}
struct Sysmem(SharedMapping);
// SAFETY: the shared RAM broker retains the exclusively offered frames
// through the last native resource and acknowledges retirement afterwards.
unsafe impl dxg::Sysmem for Sysmem {
    fn pointer(&self) -> *mut u8 {
        self.0.allocation_pointer()
    }
    fn length(&self) -> usize {
        self.0.allocation_len()
    }
}
// One-shot Windows wait. The monitor's existing GPU interrupt ring wakes
// the original Linux task or eventfd. No vCPU is held while the GPU runs.
struct Signal {
    irq: Arc<dyn Events>,
    token: u64,
    _completion: Arc<dyn Completion>,
    _fd: OwnedFd,
}
struct Wait {
    wait: PTP_WAIT,
    _signal: Box<Signal>,
}
unsafe extern "system" fn signal(
    _: PTP_CALLBACK_INSTANCE,
    context: *mut std::ffi::c_void,
    _: PTP_WAIT,
    _: u32,
) {
    // SAFETY: Wait owns this allocation through disarm and callback drain.
    let signal = unsafe { &*context.cast::<Signal>() };
    signal
        .irq
        .post(trames_shared::display_wire::WakeItem::wake(signal.token));
}
impl Drop for Wait {
    fn drop(&mut self) {
        // SAFETY: last registration owner, still retaining both the handle
        // and the callback context. No capability-table lock is held here.
        unsafe {
            SetThreadpoolWait(self.wait, std::ptr::null_mut(), std::ptr::null());
            WaitForThreadpoolWaitCallbacks(self.wait, 1);
            CloseThreadpoolWait(self.wait);
        }
    }
}
impl Aperture for Window {
    fn watch(&self, token: u64, source: Arc<dyn Completion>) -> dxg::Result<Arc<dyn Send + Sync>> {
        let fd = source.descriptor().map_err(|_| 5u32)?;
        let handle = fd.as_raw_fd().handle().map_err(|_| 5u32)?;
        let context = Box::new(Signal {
            irq: self.irq.clone(),
            token,
            _completion: source,
            _fd: fd,
        });
        // SAFETY: the boxed context is stable. A manual-reset KMT event
        // remains signalled even when the driver finished before we armed.
        let wait = unsafe {
            CreateThreadpoolWait(
                Some(signal),
                std::ptr::from_ref(&*context).cast_mut().cast(),
                std::ptr::null(),
            )
        };
        if wait == 0 {
            return Err(12);
        }
        let registration = Arc::new(Wait {
            wait,
            _signal: context,
        });
        unsafe { SetThreadpoolWait(wait, handle as _, std::ptr::null()) };
        Ok(registration)
    }
    fn pin(&self, token: u64, offset: u64, len: usize) -> dxg::Result<Arc<dyn dxg::Sysmem>> {
        let pin = self.ram.pin_buffer(token, offset, len).ok_or(22u32)?;
        Ok(Arc::new(Sysmem(pin)))
    }
    fn bind(
        &self,
        token: u64,
        at: u64,
        memory: &dyn MappedMemory,
    ) -> dxg::Result<Box<dyn Send + Sync>> {
        let offset = usize::try_from(at).map_err(|_| 22u32)?;
        let pin = self
            .ram
            .pin_buffer(token, at, memory.length())
            .ok_or(22u32)?;
        // SAFETY: the pin excludes other imports and the owning DXG page
        // retains the native mapping until the binding restores the grant.
        if unsafe {
            (self.map)(
                offset,
                memory.base(),
                memory.length(),
                memory.writable().into(),
            )
        } == 0
        {
            return Err(1);
        }
        Ok(Box::new(Binding {
            pin,
            offset,
            map: self.map,
        }))
    }
}

/// # Safety
/// Called with exclusive access before any vCPU starts. The board owns the
/// mapping callback and partition until after session_gpu_close returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn session_gpu_dxg(monitor: &mut Monitor, map: Map) -> i32 {
    if std::env::var("TRAMES_SESSION_DXG").as_deref() != Ok("1") {
        return 1;
    }
    let (Some(native), Some(ram)) = (dxg::backend(), monitor.service.ram.clone()) else {
        eprintln!("native DXG provider unavailable");
        return 0;
    };
    let server = Server::new(
        native,
        Arc::new(Window {
            ram,
            map,
            irq: monitor.interrupts(),
        }),
    );
    let trace = std::env::var("TRAMES_DXG_TRACE").as_deref() == Ok("1");
    monitor.service.dxg = Some(Arc::new(move |op, id, args, input, out| {
        let status = server.request(op, id, args, input, out);
        if trace {
            eprintln!(
                "DXG guest op={op} object={id} in={} out={} status={}",
                input.len(),
                out.len(),
                status as i64
            )
        }
        status
    }));
    1
}
