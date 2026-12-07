// SPDX-License-Identifier: GPL-3.0-or-later
//! Host memory metadata and actual Windows pressure events on the existing wait.
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::Arc,
};
use trames_linux::{GuestOutput, HostMemoryInfo};
use windows_sys::Win32::System::{Memory::*, SystemInformation::*};
fn snapshot(total: usize) -> HostMemoryInfo {
    let mut info = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut info) } == 0 {
        return HostMemoryInfo {
            total,
            free: 0,
            available: 0,
        };
    }
    let available = usize::try_from(info.ullAvailPhys)
        .unwrap_or(usize::MAX)
        .min(total);
    HostMemoryInfo {
        total,
        free: available,
        available,
    }
}
struct Pressure {
    total: usize,
    low: OwnedHandle,
    high: OwnedHandle,
    pressured: bool,
    resource: Option<Arc<trames_memory::MemoryPressure>>,
}
impl Pressure {
    fn new() -> io::Result<Self> {
        let mut info = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let total = usize::try_from(info.ullTotalPhys).map_err(io::Error::other)?;
        if total == 0 {
            return Err(io::Error::other("native physical memory size is zero"));
        }
        fn event(kind: MEMORY_RESOURCE_NOTIFICATION_TYPE) -> io::Result<OwnedHandle> {
            let handle = unsafe { CreateMemoryResourceNotification(kind) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
        }
        Ok(Self {
            total,
            low: event(LowMemoryResourceNotification)?,
            high: event(HighMemoryResourceNotification)?,
            pressured: false,
            resource: None,
        })
    }
    fn interest(&self, wait: &mut trames_linux::HostWait) -> io::Result<()> {
        let handle = if self.pressured {
            &self.high
        } else {
            &self.low
        };
        wait.watch_owned(
            trames_platform::fd::OwnedFd::from(handle.try_clone()?).into(),
            false,
        )
    }
    fn poll(&mut self) -> io::Result<()> {
        let handle = if self.pressured {
            &self.high
        } else {
            &self.low
        };
        let mut signaled = 0;
        if unsafe { QueryMemoryResourceNotification(handle.as_raw_handle(), &mut signaled) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if signaled != 0 {
            self.pressured = !self.pressured;
            if let Some(resource) = &self.resource {
                resource.source_changed();
            }
        }
        Ok(())
    }
}
pub(super) struct Output<I> {
    pub inner: I,
    pressure: Option<Pressure>,
}
impl<I> Output<I> {
    pub(super) fn new(inner: I, managed: bool) -> io::Result<Self> {
        Ok(Self {
            inner,
            pressure: managed.then(Pressure::new).transpose()?,
        })
    }
}
impl<I: GuestOutput> GuestOutput for Output<I> {
    fn source_console(&mut self) -> Arc<dyn trames_vfs::ConsoleIo> {
        self.inner.source_console()
    }
    fn initialize(&mut self, vfs: &mut trames_vfs::Vfs) -> io::Result<()> {
        self.inner.initialize(vfs)
    }
    fn bind_host_files(
        &mut self,
        executor: Arc<dyn trames_linux::FileExecutor>,
        layouts: Arc<trames_linux::FileLayouts>,
    ) {
        self.inner.bind_host_files(executor, layouts);
    }
    fn bind_host_wake(&mut self, wake: Arc<trames_linux::HostWake>) {
        self.inner.bind_host_wake(wake);
    }
    fn bind_memory_pressure(&mut self, pressure: Arc<trames_memory::MemoryPressure>) {
        if let Some(memory) = &mut self.pressure {
            memory.resource = Some(pressure.clone());
        }
        self.inner.bind_memory_pressure(pressure);
    }
    fn host_memory_source(&self) -> Option<Arc<dyn Fn() -> HostMemoryInfo + Send + Sync>> {
        if let Some(memory) = &self.pressure {
            let total = memory.total;
            Some(Arc::new(move || snapshot(total)))
        } else {
            self.inner.host_memory_source()
        }
    }
    fn waits_for_host(&self) -> bool {
        self.inner.waits_for_host()
    }
    fn paused(&self) -> bool {
        self.inner.paused()
    }
    fn cancellation_requested(&self) -> bool {
        self.inner.cancellation_requested()
    }
    fn host_interest(&mut self, wait: &mut trames_linux::HostWait) -> io::Result<()> {
        if let Some(pressure) = &self.pressure {
            pressure.interest(wait)?;
        }
        self.inner.host_interest(wait)
    }
    fn poll_host(&mut self, vfs: &trames_vfs::Vfs) -> io::Result<trames_linux::HostState> {
        if let Some(pressure) = &mut self.pressure {
            pressure.poll()?;
        }
        self.inner.poll_host(vfs)
    }
    fn host_spawn(&mut self) -> Option<trames_linux::HostSpawn> {
        self.inner.host_spawn()
    }
    fn host_signal(&mut self) -> Option<(u32, u32)> {
        self.inner.host_signal()
    }
    fn root_signal(&mut self) -> Option<u32> {
        self.inner.root_signal()
    }
    fn write(&mut self, fd: trames_linux::OutputFd, bytes: &[u8]) -> io::Result<usize> {
        self.inner.write(fd, bytes)
    }
    fn read_stdin(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.inner.read_stdin(bytes)
    }
    fn poll_stdin(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.inner.poll_stdin(bytes)
    }
    fn stdin_ready(&mut self) -> io::Result<bool> {
        self.inner.stdin_ready()
    }
    fn terminal_event(&mut self) -> Option<trames_linux::TerminalEvent> {
        self.inner.terminal_event()
    }
    fn finish_host(&mut self) {
        self.inner.finish_host();
    }
    fn abort_host(&mut self) {
        self.inner.abort_host();
    }
    fn flush_output(&mut self) -> io::Result<bool> {
        self.inner.flush_output()
    }
}
