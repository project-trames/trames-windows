// SPDX-License-Identifier: GPL-3.0-or-later
//! TRMEXEC1 forwarding on the original console and HostWait, without a terminal emulator.
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU32, Ordering},
    },
};
use trames_host::ipc::Watch;
use trames_linux::{GuestOutput, HostWait, HostWake, OutputFd, TerminalEvent};
use trames_platform::local_net::UnixStream;
use windows_sys::Win32::System::Console::*;
const LIMIT: usize = trames_host::exec::LIMIT;
struct SignalState {
    pending: AtomicU32,
    wake: Arc<HostWake>,
}
static SIGNALS: Mutex<Weak<SignalState>> = Mutex::new(Weak::new());
struct Signals(Arc<SignalState>);
unsafe extern "system" fn control(kind: u32) -> i32 {
    let signal = match kind {
        CTRL_C_EVENT => 2,
        CTRL_BREAK_EVENT => 3,
        _ => return 0,
    };
    if let Some(state) = SIGNALS.lock().unwrap().upgrade() {
        state.pending.fetch_or(1 << signal, Ordering::Relaxed);
        state.wake.notify();
        1
    } else {
        0
    }
}
impl Signals {
    fn new(wake: Arc<HostWake>) -> io::Result<Self> {
        let state = Arc::new(SignalState {
            pending: AtomicU32::new(0),
            wake,
        });
        let mut target = SIGNALS.lock().unwrap();
        if target.upgrade().is_some() {
            return Err(io::Error::other("one foreground exec per CLI process"));
        }
        if unsafe { SetConsoleCtrlHandler(Some(control), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        *target = Arc::downgrade(&state);
        Ok(Self(state))
    }
}
impl Drop for Signals {
    fn drop(&mut self) {
        *SIGNALS.lock().unwrap() = Weak::new();
        unsafe {
            SetConsoleCtrlHandler(Some(control), 0);
        }
    }
}
fn queue(out: &mut VecDeque<u8>, kind: u8, bytes: &[u8]) {
    out.push_back(kind);
    out.extend((bytes.len() as u32).to_be_bytes());
    out.extend(bytes);
}
fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}
pub(super) fn status(status: i32) -> u8 {
    if matches!(status, -2 | -20) {
        127
    } else if status < 0 {
        126
    } else if status & 127 == 0 {
        (status >> 8) as u8
    } else {
        128 + (status & 127) as u8
    }
}
pub(super) fn run(
    mut socket: UnixStream,
    mut request: trames_host::exec::Request,
    tty: Option<bool>,
) -> io::Result<u8> {
    let mut output = super::console::Output::client()?;
    request.tty = tty.unwrap_or_else(|| output.is_terminal());
    let result = forward(&mut socket, &request, &mut output);
    let drained = output.close_client();
    match result {
        Ok(code) => {
            drained?;
            Ok(code)
        }
        Err(error) => Err(error),
    }
}
fn forward(
    socket: &mut UnixStream,
    request: &trames_host::exec::Request,
    output: &mut super::console::Output,
) -> io::Result<u8> {
    let mut wait = HostWait::new()?;
    let signals = Signals::new(wait.wake())?;
    let initial = output.terminal_event();
    let mut request = request.clone();
    if request.tty {
        request.size = Some(match initial {
            Some(TerminalEvent::Resize { rows, columns }) => (rows, columns),
            _ => (24, 80),
        });
    }
    let bytes = serde_json::to_vec(&request)?;
    if bytes.len() > LIMIT {
        return Err(io::Error::other("exec request exceeds 64 KiB"));
    }
    socket.set_nonblocking(true)?;
    let mut outgoing = VecDeque::new();
    outgoing.extend(trames_host::exec::MAGIC);
    outgoing.extend((bytes.len() as u32).to_be_bytes());
    outgoing.extend(bytes);
    let mut incoming = Vec::new();
    let mut pending_size = None;
    let mut input_open = true;
    let mut exited = None;
    loop {
        wait.begin();
        output.host_interest(&mut wait)?;
        socket.interest(
            &mut wait,
            exited.is_none() && incoming.len() < LIMIT + 5,
            !outgoing.is_empty(),
        )?;
        let mut progress = false;
        // Coalesce native control events while the transport is backpressured.
        if exited.is_none() && outgoing.len() < LIMIT - 32 {
            let pending = signals.0.pending.swap(0, Ordering::Relaxed);
            for signal in [2u8, 3] {
                if pending & (1 << signal) != 0 {
                    queue(&mut outgoing, 2, &[signal]);
                    progress = true;
                }
            }
        }
        if let Some(TerminalEvent::Resize { rows, columns }) = output.terminal_event() {
            if request.tty {
                pending_size = Some((rows, columns));
            }
        }
        if exited.is_none() && outgoing.len() < LIMIT - 32 {
            if let Some((rows, columns)) = pending_size.take() {
                let mut size = rows.to_be_bytes().to_vec();
                size.extend(columns.to_be_bytes());
                queue(&mut outgoing, 3, &size);
                progress = true;
            }
        }
        if exited.is_none() && input_open && outgoing.len() < LIMIT - 4101 {
            let mut bytes = [0; 4096];
            match output.read_stdin(&mut bytes) {
                Ok(n) => {
                    // Real console Ctrl+C becomes a signal for pipe-mode jobs;
                    // redirected bytes, including 0x03, remain unmodified.
                    if n > 0 && output.is_terminal() && !request.tty {
                        for chunk in bytes[..n].split_inclusive(|b| *b == 3) {
                            let control = chunk.last() == Some(&3);
                            let data = if control {
                                &chunk[..chunk.len() - 1]
                            } else {
                                chunk
                            };
                            if !data.is_empty() {
                                queue(&mut outgoing, 0, data);
                            }
                            if control {
                                queue(&mut outgoing, 2, &[2]);
                            }
                        }
                    } else {
                        queue(&mut outgoing, if n == 0 { 1 } else { 0 }, &bytes[..n]);
                    }
                    if n == 0 {
                        input_open = false;
                    }
                    progress = true;
                }
                Err(e) if retry(&e) => {}
                Err(e) => return Err(e),
            }
        }
        if !outgoing.is_empty() {
            match socket.write(outgoing.as_slices().0) {
                Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
                Ok(n) => {
                    outgoing.drain(..n);
                    progress = true;
                }
                Err(e) if retry(&e) => {}
                Err(e) => return Err(e),
            }
        }
        // Parse only after a complete frame, retaining any backpressured console bytes.
        while incoming.len() >= 5 {
            let kind = incoming[0];
            let n = u32::from_be_bytes(incoming[1..5].try_into().unwrap()) as usize;
            if n > LIMIT {
                return Err(io::Error::other("invalid exec response length"));
            }
            if incoming.len() < n + 5 {
                break;
            }
            match kind {
                1 | 2 | 4 => {
                    let fd = if kind == 1 {
                        OutputFd::Stdout
                    } else {
                        OutputFd::Stderr
                    };
                    let mut at = 0;
                    while at < n {
                        match output.write(fd, &incoming[5 + at..5 + n]) {
                            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                            Ok(count) => {
                                at += count;
                                progress = true;
                            }
                            Err(e) if retry(&e) => break,
                            Err(e) => return Err(e),
                        }
                    }
                    if at < n {
                        if at > 0 {
                            incoming.drain(5..5 + at);
                            incoming[1..5].copy_from_slice(&((n - at) as u32).to_be_bytes());
                        }
                        break;
                    }
                }
                3 if n == 4 => {
                    exited = Some(status(i32::from_be_bytes(
                        incoming[5..9].try_into().unwrap(),
                    )));
                    input_open = false;
                    outgoing.clear();
                    output.finish_host();
                }
                _ => return Err(io::Error::other("invalid exec response kind")),
            }
            incoming.drain(..n + 5);
            progress = true;
        }
        if let Some(code) = exited {
            if output.flush_output()? {
                return Ok(code);
            }
        } else if incoming.len() < LIMIT + 5 {
            let mut bytes = [0; 4096];
            let count = bytes.len().min(LIMIT + 5 - incoming.len());
            match socket.read(&mut bytes[..count]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "exec connection closed before exit status",
                    ));
                }
                Ok(n) => {
                    incoming.extend(&bytes[..n]);
                    progress = true;
                }
                Err(e) if retry(&e) => {}
                Err(e) => return Err(e),
            }
        }
        if !progress {
            wait.wait()?;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linux_wait_status_and_spawn_errors_keep_shell_exit_codes() {
        for (input, expected) in [
            (0, 0),
            (37 << 8, 37),
            (255 << 8, 255),
            (2, 130),
            (11 | 128, 139),
            (-2, 127),
            (-20, 127),
            (-13, 126),
        ] {
            assert_eq!(status(input), expected);
        }
    }
}

struct ForegroundConsole {
    output: super::console::Output,
    signals: Signals,
    finishing: bool,
}
impl trames_host::terminal::Frontend for ForegroundConsole {
    fn interest(&mut self, wait: &mut HostWait, _: bool, _: bool) -> io::Result<()> {
        self.output.host_interest(wait)
    }
    fn event(&mut self) -> Option<TerminalEvent> {
        for signal in [2, 3] {
            let bit = 1 << signal;
            if self.signals.0.pending.fetch_and(!bit, Ordering::Relaxed) & bit != 0 {
                return Some(TerminalEvent::Signal(signal));
            }
        }
        self.output.terminal_event()
    }
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.output.read_stdin(bytes)
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.output.write(OutputFd::Stdout, bytes)
    }
    fn finish(&mut self) -> io::Result<bool> {
        if !self.finishing {
            self.output.finish_host();
            self.finishing = true;
        }
        self.output.flush_output()
    }
}

pub(super) fn terminal(
    command: trames_distro::resident::Foreground<'_>,
    config: &trames_distro::environment::Manifest,
    directory: &std::path::Path,
    vfs: trames_vfs::Vfs,
    available: usize,
) -> trames_distro::environment::Result<u8> {
    let mut wait = HostWait::new()?;
    let mut console = ForegroundConsole {
        signals: Signals::new(wait.wake())?,
        output: super::console::Output::client()?,
        finishing: false,
    };
    let size = match console.output.terminal_event() {
        Some(TerminalEvent::Resize { rows, columns }) => (rows, columns),
        _ => (24, 80),
    };
    let result = command.run_with_terminal(config, directory, vfs, available, size, |stream| {
        trames_host::terminal::forward(stream, &mut wait, &mut console)
    });
    let drained = console.output.close_client();
    let code = result?;
    drained?;
    Ok(code)
}
