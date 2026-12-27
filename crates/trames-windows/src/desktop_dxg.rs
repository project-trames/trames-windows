// SPDX-License-Identifier: GPL-3.0-or-later
//! WHPX imports live D3DKMT pages into exclusively offered guest frames.
use super::monitor::Monitor;
use std::sync::Arc;
use trames_memory::SharedMapping;
use trames_platform::dxg::{self, MappedMemory};
use trames_vfs::dxg::wire::{Aperture, Server};
use trames_vulkan::transport::GuestRam;

type Map = unsafe extern "C" fn(usize, *mut u8, usize, u32) -> i32;
struct Window {
    ram: Arc<dyn GuestRam>,
    map: Map,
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
impl Aperture for Window {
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
    let server = Server::new(native, Arc::new(Window { ram, map }));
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
