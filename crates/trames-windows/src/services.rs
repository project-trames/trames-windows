// SPDX-License-Identifier: GPL-3.0-or-later
//! Existing guest process/PTY servers and native presentation share the host hook.
use std::{io, sync::Arc};
use trames_linux::{GuestOutput, HostState, HostWait, HostWake, OutputFd};
pub(super) struct Hosted {
    console: trames_host::console::Console,
    terminals: trames_distro::terminals::NativeTerminals,
    wake: Option<Arc<HostWake>>,
}
impl Hosted {
    pub fn new(
        console: trames_host::console::Console,
        terminals: trames_distro::terminals::NativeTerminals,
    ) -> Self {
        Self {
            console,
            terminals,
            wake: None,
        }
    }
}
impl GuestOutput for Hosted {
    fn source_console(&mut self) -> Arc<dyn trames_vfs::ConsoleIo> {
        self.console.source()
    }
    fn waits_for_host(&self) -> bool {
        true
    }
    fn bind_host_wake(&mut self, wake: Arc<HostWake>) {
        self.console.bind_wake(wake.clone());
        self.wake = Some(wake);
    }
    fn host_interest(&mut self, wait: &mut HostWait) -> io::Result<()> {
        self.console.interest(wait)?;
        wait.retain(self.terminals.subscribe(wait.signal()));
        Ok(())
    }
    fn poll_host(&mut self, _: &trames_vfs::Vfs) -> io::Result<HostState> {
        self.console.poll()?;
        if self.terminals.pump(&mut self.console.channels) {
            if let Some(wake) = &self.wake {
                wake.notify();
            }
        }
        self.console.flush();
        Ok(HostState::Running)
    }
    fn write(&mut self, _: OutputFd, bytes: &[u8]) -> io::Result<usize> {
        self.console.write(bytes)
    }
    fn stdin_ready(&mut self) -> io::Result<bool> {
        Ok(false)
    }
    fn flush_output(&mut self) -> io::Result<bool> {
        self.console.flush();
        Ok(true)
    }
}
pub(super) struct Output<I> {
    pub inner: I,
    pub control: super::control::Server,
    pub exec: trames_host::exec::Server,
    pub init: Option<trames_distro::systemd::Monitor>,
    pub ready: Option<super::native::Ready>,
    pub root_signal: Option<u32>,
}
impl<I> Output<I> {
    pub fn signal_shell_ready(&mut self) -> io::Result<()> {
        if self.init.is_none() {
            if let Some(ready) = self.ready.take() {
                ready.signal()?;
            }
        }
        Ok(())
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
    fn bind_host_wake(&mut self, wake: Arc<HostWake>) {
        self.exec.bind_wake(wake.clone());
        self.control.bind_wake(wake.clone());
        self.inner.bind_host_wake(wake);
    }
    fn waits_for_host(&self) -> bool {
        true
    }
    fn cancellation_requested(&self) -> bool {
        (self.control.stopped && self.init.is_none()) || self.inner.cancellation_requested()
    }
    fn paused(&self) -> bool {
        self.inner.paused()
    }
    fn host_interest(&mut self, wait: &mut HostWait) -> io::Result<()> {
        self.control.interest(wait)?;
        self.exec.interest(wait)?;
        if let Some(init) = &self.init {
            wait.retain([init.subscribe(wait.signal())]);
        }
        self.inner.host_interest(wait)
    }
    fn poll_host(&mut self, vfs: &trames_vfs::Vfs) -> io::Result<HostState> {
        self.control.poll()?;
        self.exec.poll()?;
        self.exec.control(vfs);
        if let Some(init) = &mut self.init {
            if let Some(signal) = init
                .control(self.control.stopped)
                .map_err(|e| io::Error::other(e.to_string()))?
            {
                self.root_signal = Some(signal);
            }
            if init.ready() {
                if let Some(ready) = self.ready.take() {
                    ready.signal()?;
                }
            }
        }
        let state = self.inner.poll_host(vfs)?;
        Ok(if self.control.stopped && self.init.is_none() {
            HostState::Cancelled
        } else {
            state
        })
    }
    fn host_spawn(&mut self) -> Option<trames_linux::HostSpawn> {
        self.exec.spawn().or_else(|| self.inner.host_spawn())
    }
    fn host_signal(&mut self) -> Option<(u32, u32)> {
        self.inner.host_signal()
    }
    fn root_signal(&mut self) -> Option<u32> {
        self.root_signal.take().or_else(|| self.inner.root_signal())
    }
    fn write(&mut self, fd: OutputFd, bytes: &[u8]) -> io::Result<usize> {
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
