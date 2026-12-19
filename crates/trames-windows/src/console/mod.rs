// SPDX-License-Identifier: GPL-3.0-or-later
//! Original standard handles on Runtime's existing I/O pool. Readiness reflects
//! bounded byte queues and actual native completion, never guessed pipe flags.
mod cancel;
mod keys;
use cancel::Cancellation;
use std::{
    collections::VecDeque,
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle},
    sync::{Arc, Mutex, OnceLock, Weak},
};
use trames_linux::{FileExecutor, GuestOutput, HostFileAdmission, HostFileTask, OutputFd};
use trames_shared::{HostEvents, IoSignal, IoSubscription, Readiness, ReadinessDriver};
use trames_vfs::{ConsoleIo, ConsoleStream, Errno};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{
        Console::*,
        Pipes::{GetNamedPipeHandleStateW, PIPE_NOWAIT},
        Threading::*,
    },
};
const CAPACITY: usize = 65536;
const CHUNK: usize = 4096;
#[derive(Clone, Copy)]
enum InputMode {
    Bytes,
    Text,
    Records,
}
struct Repeat {
    bytes: Vec<u8>,
    left: usize,
}
#[derive(Default)]
struct State {
    bytes: VecDeque<u8>,
    repeat: Option<Repeat>,
    decoder: keys::Decoder,
    resize: Option<(u16, u16)>,
    eof: bool,
    closed: bool,
    running: bool,
    finishing: bool,
    error: Option<Errno>,
    epoch: u64,
}
struct Stream {
    file: Option<Arc<File>>,
    index: usize,
    input_mode: InputMode,
    screen: Option<Arc<File>>,
    console: bool,
    state: Mutex<State>,
    cancellation: Cancellation,
    readiness: Arc<Readiness>,
    executor: Arc<OnceLock<Executor>>,
}
enum Executor {
    Runtime(Weak<dyn FileExecutor>),
    Native,
}
struct Console {
    streams: [Arc<Stream>; 3],
    readiness: Arc<Readiness>,
    executor: Arc<OnceLock<Executor>>,
}
struct Mode {
    file: Arc<File>,
    original: u32,
}
#[derive(Default)]
struct Modes(Vec<Mode>);
impl Drop for Modes {
    fn drop(&mut self) {
        while let Some(mode) = self.0.pop() {
            drop(mode);
        }
    }
}
impl Drop for Mode {
    fn drop(&mut self) {
        unsafe {
            SetConsoleMode(self.file.as_raw_handle(), self.original);
        }
    }
}
pub(super) struct Output {
    console: Arc<Console>,
    terminal: bool,
    _modes: Modes,
}
fn errno(error: io::Error) -> Errno {
    Errno(match error.raw_os_error() {
        Some(5) => 13,
        Some(6) => 9,
        Some(8 | 14) => 12,
        Some(109 | 232 | 233) => 32,
        Some(995) => 4,
        _ => match error.kind() {
            io::ErrorKind::WouldBlock => 11,
            io::ErrorKind::Interrupted => 4,
            io::ErrorKind::BrokenPipe => 32,
            io::ErrorKind::StorageFull => 28,
            io::ErrorKind::FileTooLarge => 27,
            io::ErrorKind::OutOfMemory => 12,
            io::ErrorKind::NotFound => 2,
            io::ErrorKind::InvalidInput => 22,
            _ => 5,
        },
    })
}
fn io_error(error: Errno) -> io::Error {
    io::Error::from(match error.0 {
        11 => io::ErrorKind::WouldBlock,
        4 => io::ErrorKind::Interrupted,
        32 => io::ErrorKind::BrokenPipe,
        9 | 13 => io::ErrorKind::PermissionDenied,
        _ => io::ErrorKind::Other,
    })
}
fn standard(which: STD_HANDLE) -> io::Result<Option<Arc<File>>> {
    let original = unsafe { GetStdHandle(which) };
    if original.is_null() || original == INVALID_HANDLE_VALUE {
        return Ok(None);
    }
    let mut handle = std::ptr::null_mut();
    if unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            original,
            GetCurrentProcess(),
            &mut handle,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Some(Arc::new(unsafe { File::from_raw_handle(handle) })))
}
fn mode(file: Option<&Arc<File>>) -> Option<u32> {
    let file = file?;
    let mut mode = 0;
    (unsafe { GetConsoleMode(file.as_raw_handle(), &mut mode) } != 0).then_some(mode)
}
fn viewport(file: Option<&Arc<File>>) -> Option<(u16, u16)> {
    let file = file?;
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    if unsafe { GetConsoleScreenBufferInfo(file.as_raw_handle(), &mut info) } == 0 {
        return None;
    }
    let rows = i32::from(info.srWindow.Bottom) - i32::from(info.srWindow.Top) + 1;
    let columns = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
    if rows <= 0 || columns <= 0 {
        return None;
    }
    Some((u16::try_from(rows).ok()?, u16::try_from(columns).ok()?))
}
impl Output {
    pub(super) fn new() -> io::Result<Self> {
        let files = [
            standard(STD_INPUT_HANDLE)?,
            standard(STD_OUTPUT_HANDLE)?,
            standard(STD_ERROR_HANDLE)?,
        ];
        Self::with_files(files)
    }
    fn with_files(files: [Option<Arc<File>>; 3]) -> io::Result<Self> {
        let input = mode(files[0].as_ref());
        let terminal = input.is_some() && mode(files[1].as_ref()).is_some();
        let mut modes = Modes::default();
        for (index, file) in files.iter().enumerate() {
            if let (Some(file), Some(original)) = (file, mode(file.as_ref())) {
                let next = if index == 0 {
                    if !terminal {
                        continue;
                    }
                    // Read keyboard and resize records only. Leave drag selection,
                    // paste and wheel scrollback to Windows Terminal / conhost.
                    (original
                        | ENABLE_EXTENDED_FLAGS
                        | ENABLE_WINDOW_INPUT
                        | ENABLE_QUICK_EDIT_MODE)
                        & !(ENABLE_LINE_INPUT
                            | ENABLE_ECHO_INPUT
                            | ENABLE_PROCESSED_INPUT
                            | ENABLE_MOUSE_INPUT
                            | ENABLE_VIRTUAL_TERMINAL_INPUT)
                } else {
                    original | ENABLE_VIRTUAL_TERMINAL_PROCESSING
                };
                if unsafe { SetConsoleMode(file.as_raw_handle(), next) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                modes.0.push(Mode {
                    file: file.clone(),
                    original,
                });
            }
        }
        if let Some(file) = &files[0] {
            if unsafe { GetFileType(file.as_raw_handle()) } == FILE_TYPE_PIPE {
                let mut state = 0;
                if unsafe {
                    GetNamedPipeHandleStateW(
                        file.as_raw_handle(),
                        &mut state,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        0,
                    )
                } != 0
                    && state & PIPE_NOWAIT != 0
                {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "stdin requires a synchronous blocking pipe handle",
                    ));
                }
            }
        }
        let readiness = Arc::new(Readiness::default());
        let executor = Arc::new(OnceLock::new());
        let mut streams = Vec::new();
        let screen = files[1].clone();
        for (index, file) in files.into_iter().enumerate() {
            let console = mode(file.as_ref()).is_some();
            let mut state = State::default();
            if file.is_none() {
                if index == 0 {
                    state.eof = true;
                } else {
                    state.error = Some(Errno(9));
                }
            }
            streams.push(Arc::new(Stream {
                file,
                index,
                screen: if index == 0 { screen.clone() } else { None },
                console,
                input_mode: if terminal {
                    InputMode::Records
                } else if input.is_some() {
                    InputMode::Text
                } else {
                    InputMode::Bytes
                },
                state: Mutex::new(state),
                cancellation: Cancellation::new()?,
                readiness: readiness.clone(),
                executor: executor.clone(),
            }));
        }
        let console = Arc::new(Console {
            streams: streams.try_into().ok().unwrap(),
            readiness,
            executor,
        });
        let driver: Arc<dyn ReadinessDriver> = console.clone();
        console.readiness.set_driver(Arc::downgrade(&driver));
        if terminal {
            console.streams[0].state.lock().unwrap().resize = viewport(screen.as_ref());
        }
        Ok(Self {
            console,
            terminal,
            _modes: modes,
        })
    }
    pub(super) fn client() -> io::Result<Self> {
        let output = Self::new()?;
        assert!(output.console.executor.set(Executor::Native).is_ok());
        Ok(output)
    }
    pub(super) fn close_client(&mut self) -> io::Result<()> {
        self.abort_host();
        let mut wait = trames_linux::HostWait::new()?;
        loop {
            wait.begin();
            self.host_interest(&mut wait)?;
            if !self.console.external() {
                return Ok(());
            }
            wait.wait()?;
        }
    }
    pub(super) fn is_terminal(&self) -> bool {
        self.terminal
    }
}
fn complete_utf8_prefix(bytes: &[u8]) -> usize {
    let mut at = 0;
    while at < bytes.len() {
        match std::str::from_utf8(&bytes[at..]) {
            Ok(_) => return bytes.len(),
            Err(error) => {
                at += error.valid_up_to();
                match error.error_len() {
                    Some(count) => at += count,
                    None => return at,
                }
            }
        }
    }
    bytes.len()
}
impl State {
    fn refill(&mut self) {
        let Some(repeat) = &mut self.repeat else {
            return;
        };
        let count = ((CAPACITY - self.bytes.len()) / repeat.bytes.len()).min(repeat.left);
        self.bytes.extend(repeat.bytes.repeat(count));
        repeat.left -= count;
        if repeat.left == 0 {
            self.repeat = None;
        }
    }
}
enum Packet {
    EmptyMessage,
    Bytes(Vec<u8>),
    Text(Vec<u16>),
    Record(INPUT_RECORD),
    Resize(Option<(u16, u16)>),
    Written(usize),
}
impl State {
    fn reserve(&mut self, index: usize, console: bool) -> Option<Vec<u8>> {
        self.refill();
        if self.running || self.closed || self.eof || self.error.is_some() {
            return None;
        }
        let chunk = if index == 0 {
            if self.repeat.is_some() || self.bytes.len() > CAPACITY - CHUNK {
                return None;
            }
            Vec::new()
        } else {
            if self.bytes.is_empty() {
                return None;
            }
            let mut chunk: Vec<u8> = self.bytes.iter().take(CHUNK).copied().collect();
            if console && !self.finishing {
                chunk.truncate(complete_utf8_prefix(&chunk));
                if chunk.is_empty() {
                    return None;
                }
            }
            chunk
        };
        // The byte decision and operation reservation are one original
        // resource mutation, before another writer can publish a job.
        self.running = true;
        Some(chunk)
    }
}
impl Stream {
    fn kick(self: &Arc<Self>) {
        let Some(executor) = self.executor.get() else {
            return;
        };
        let runtime = match executor {
            Executor::Runtime(source) => match source.upgrade() {
                Some(source) => Some(source),
                None => return,
            },
            Executor::Native => None,
        };
        let chunk = self.state.lock().unwrap().reserve(self.index, self.console);
        if let Some(chunk) = chunk {
            self.submit(chunk, runtime);
        }
    }
    fn submit(self: &Arc<Self>, chunk: Vec<u8>, runtime: Option<Arc<dyn FileExecutor>>) {
        let job = Box::new(Job {
            stream: self.clone(),
            chunk,
            completed: false,
        });
        if let Some(executor) = runtime {
            executor.submit_host(job, None);
        } else {
            let job = Box::into_raw(job);
            if unsafe { TrySubmitThreadpoolCallback(Some(client_io), job.cast(), std::ptr::null()) }
                == 0
            {
                unsafe { Box::from_raw(job) }.fail();
            }
        }
    }
    fn close(&self) {
        {
            let mut state = self.state.lock().unwrap();
            state.closed = true;
            state.eof = true;
            state.bytes.clear();
            state.repeat = None;
            state.epoch = state.epoch.wrapping_add(1);
        }
        self.cancellation.close();
        self.readiness.notify_atomic();
    }
    fn native(&self, chunk: &[u8]) -> io::Result<Packet> {
        let Some(_running) = self.cancellation.begin()? else {
            return Err(io::ErrorKind::Interrupted.into());
        };
        let file = self.file.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        let mut count = 0;
        if self.index != 0 {
            if self.console {
                // WriteConsoleW preserves Unicode without changing the shared
                // console code page. Keep incomplete UTF-8 until another write
                // or the original terminal producer's final drain.
                let text: Vec<u16> = String::from_utf8_lossy(chunk).encode_utf16().collect();
                let mut at = 0;
                while at < text.len() {
                    if unsafe {
                        WriteConsoleW(
                            file.as_raw_handle(),
                            text[at..].as_ptr().cast(),
                            (text.len() - at) as u32,
                            &mut count,
                            std::ptr::null(),
                        )
                    } == 0
                    {
                        return Err(io::Error::last_os_error());
                    }
                    if count == 0 {
                        return Err(io::ErrorKind::WriteZero.into());
                    }
                    at += count as usize;
                }
            } else {
                if unsafe {
                    WriteFile(
                        file.as_raw_handle(),
                        chunk.as_ptr(),
                        chunk.len() as u32,
                        &mut count,
                        std::ptr::null_mut(),
                    )
                } == 0
                {
                    return Err(io::Error::last_os_error());
                }
                if count == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                return Ok(Packet::Written(count as usize));
            }
            return Ok(Packet::Written(chunk.len()));
        }
        match self.input_mode {
            InputMode::Bytes => {
                let mut bytes = vec![0; CHUNK];
                if unsafe {
                    ReadFile(
                        file.as_raw_handle(),
                        bytes.as_mut_ptr(),
                        CHUNK as u32,
                        &mut count,
                        std::ptr::null_mut(),
                    )
                } == 0
                {
                    let error = io::Error::last_os_error();
                    if error.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
                        return Ok(Packet::Bytes(Vec::new()));
                    }
                    if error.raw_os_error() != Some(ERROR_MORE_DATA as i32) {
                        return Err(error);
                    }
                }
                if count == 0 && unsafe { GetFileType(file.as_raw_handle()) } == FILE_TYPE_PIPE {
                    return Ok(Packet::EmptyMessage);
                }
                bytes.truncate(count as usize);
                Ok(Packet::Bytes(bytes))
            }
            InputMode::Text => {
                let mut text = vec![0u16; 1024];
                if unsafe {
                    ReadConsoleW(
                        file.as_raw_handle(),
                        text.as_mut_ptr().cast(),
                        1024,
                        &mut count,
                        std::ptr::null(),
                    )
                } == 0
                {
                    return Err(io::Error::last_os_error());
                }
                text.truncate(count as usize);
                Ok(Packet::Text(text))
            }
            InputMode::Records => {
                let mut record = INPUT_RECORD::default();
                if unsafe { ReadConsoleInputW(file.as_raw_handle(), &mut record, 1, &mut count) }
                    == 0
                {
                    return Err(io::Error::last_os_error());
                }
                if count == 0 {
                    Ok(Packet::Bytes(Vec::new()))
                } else if u32::from(record.EventType) == WINDOW_BUFFER_SIZE_EVENT {
                    Ok(Packet::Resize(viewport(self.screen.as_ref())))
                } else {
                    Ok(Packet::Record(record))
                }
            }
        }
    }
    fn complete(self: &Arc<Self>, result: Result<Packet, Errno>) {
        let next = {
            let mut state = self.state.lock().unwrap();
            state.running = false;
            state.epoch = state.epoch.wrapping_add(1);
            if !state.closed {
                match result {
                    Ok(Packet::EmptyMessage) => {}
                    Ok(Packet::Resize(size)) => {
                        state.resize = size;
                    }
                    Ok(Packet::Written(count)) => {
                        assert!(count <= state.bytes.len());
                        state.bytes.drain(..count);
                    }
                    Ok(Packet::Bytes(bytes)) => {
                        if bytes.is_empty() {
                            state.eof = true;
                        } else {
                            state.bytes.extend(bytes);
                        }
                    }
                    Ok(Packet::Text(text)) => {
                        if text.is_empty() {
                            state.eof = true;
                        } else {
                            let bytes = state.decoder.text(&text);
                            state.bytes.extend(bytes);
                        }
                    }
                    Ok(Packet::Record(record)) => {
                        let input = state.decoder.record(record);
                        if let Some(size) = input.size {
                            state.resize = Some(size);
                        }
                        if !input.bytes.is_empty() {
                            state.repeat = Some(Repeat {
                                bytes: input.bytes,
                                left: input.repeats,
                            });
                            state.refill();
                        }
                    }
                    Err(error) => state.error = Some(error),
                }
            }
            // Reserve the next output under the same lock that retires this
            // completion. Readiness must never observe an idle gap between
            // two chunks of one queued native output stream.
            if self.index != 0 {
                state.reserve(self.index, self.console)
            } else {
                None
            }
        };
        if let Some(chunk) = next {
            match self.executor.get() {
                Some(Executor::Native) => self.submit(chunk, None),
                Some(Executor::Runtime(source)) => match source.upgrade() {
                    Some(source) => self.submit(chunk, Some(source)),
                    None => self.complete(Err(Errno(5))),
                },
                None => unreachable!("completed console job owns its executor"),
            }
        }
        self.readiness.notify_atomic();
    }
}
// Standalone exec has no guest executor: use the Windows native I/O workers,
// with the same bounded queues, readiness and exact-operation cancellation.
unsafe extern "system" fn client_io(
    instance: PTP_CALLBACK_INSTANCE,
    context: *mut std::ffi::c_void,
) {
    unsafe {
        CallbackMayRunLong(instance);
    }
    unsafe { Box::from_raw(context.cast::<Job>()) }.run(None);
}
struct Job {
    stream: Arc<Stream>,
    chunk: Vec<u8>,
    completed: bool,
}
impl HostFileTask for Job {
    fn run(mut self: Box<Self>, _: Option<HostFileAdmission>) {
        let result = self.stream.native(&self.chunk).map_err(errno);
        self.completed = true;
        self.stream.complete(result);
    }
    fn fail(mut self: Box<Self>) {
        self.completed = true;
        self.stream.complete(Err(Errno(5)));
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        if !self.completed {
            self.stream.complete(Err(Errno(5)));
        }
    }
}
impl ReadinessDriver for Console {
    fn notification_only(&self) -> bool {
        true
    }
    fn external(&self) -> bool {
        self.streams
            .iter()
            .any(|stream| stream.state.lock().unwrap().running)
    }
    fn attach(&self, _: Arc<HostEvents>) -> io::Result<()> {
        Ok(())
    }
}
impl ConsoleIo for Console {
    fn read(&self, count: usize) -> Result<Vec<u8>, Errno> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let source = &self.streams[0];
        source.kick();
        let bytes = {
            let mut state = source.state.lock().unwrap();
            state.refill();
            let count = count.min(state.bytes.len());
            if count == 0 {
                if let Some(error) = state.error {
                    return Err(error);
                }
                if state.eof || state.closed {
                    return Ok(Vec::new());
                }
                return Err(Errno(11));
            }
            let bytes = state.bytes.drain(..count).collect();
            state.refill();
            state.epoch = state.epoch.wrapping_add(1);
            bytes
        };
        source.kick();
        source.readiness.notify_atomic();
        Ok(bytes)
    }
    fn write(&self, which: ConsoleStream, bytes: &[u8]) -> Result<usize, Errno> {
        let index = match which {
            ConsoleStream::Output => 1,
            ConsoleStream::Error => 2,
            ConsoleStream::Input => return Err(Errno(9)),
        };
        if bytes.is_empty() {
            return Ok(0);
        }
        let source = &self.streams[index];
        let count = {
            let mut state = source.state.lock().unwrap();
            if let Some(error) = state.error {
                return Err(error);
            }
            if state.closed {
                return Err(Errno(32));
            }
            let count = bytes.len().min(CAPACITY - state.bytes.len());
            if count == 0 {
                return Err(Errno(11));
            }
            state.bytes.extend(&bytes[..count]);
            state.epoch = state.epoch.wrapping_add(1);
            count
        };
        source.kick();
        Ok(count)
    }
    fn poll(&self, which: ConsoleStream, events: u16) -> (u16, [u64; 2]) {
        let index = match which {
            ConsoleStream::Input => 0,
            ConsoleStream::Output => 1,
            ConsoleStream::Error => 2,
        };
        let source = &self.streams[index];
        if index == 0 {
            source.kick();
        }
        let state = source.state.lock().unwrap();
        let ready = if state.error.is_some() {
            8
        } else if index == 0 {
            (if !state.bytes.is_empty() || state.eof {
                events & 0x41
            } else {
                0
            }) | if state.eof || state.closed { 16 } else { 0 }
        } else if state.closed {
            16 | 8
        } else if state.bytes.len() < CAPACITY {
            events & 0x104
        } else {
            0
        };
        (ready, [state.epoch; 2])
    }
    fn subscribe(&self, signal: &Arc<IoSignal>) -> Vec<IoSubscription> {
        vec![self.readiness.subscribe(signal)]
    }
}
impl GuestOutput for Output {
    fn bind_host_files(
        &mut self,
        executor: Arc<dyn FileExecutor>,
        _: Arc<trames_linux::FileLayouts>,
    ) {
        assert!(
            self.console
                .executor
                .set(Executor::Runtime(Arc::downgrade(&executor)))
                .is_ok(),
            "one original I/O pool per console"
        );
    }
    fn source_console(&mut self) -> Arc<dyn ConsoleIo> {
        self.console.clone()
    }
    fn waits_for_host(&self) -> bool {
        self.console.external()
    }
    fn host_interest(&mut self, wait: &mut trames_linux::HostWait) -> io::Result<()> {
        wait.retain(self.console.subscribe(wait.signal()));
        Ok(())
    }
    fn terminal_event(&mut self) -> Option<trames_linux::TerminalEvent> {
        self.console.streams[0]
            .state
            .lock()
            .unwrap()
            .resize
            .take()
            .map(|(rows, columns)| trames_linux::TerminalEvent::Resize { rows, columns })
    }
    fn finish_host(&mut self) {
        self.console.streams[0].close();
    }
    fn abort_host(&mut self) {
        for stream in &self.console.streams {
            stream.close();
        }
    }
    fn flush_output(&mut self) -> io::Result<bool> {
        // The original PTY adapter calls here after all of its accepted bytes
        // reach this resource, so a final incomplete character can now drain.
        for source in &self.console.streams[1..] {
            source.state.lock().unwrap().finishing = true;
            source.kick();
        }
        let mut empty = true;
        for source in &self.console.streams[1..] {
            let state = source.state.lock().unwrap();
            if let Some(error) = state.error.filter(|_| !state.bytes.is_empty()) {
                return Err(io_error(error));
            }
            empty &= state.bytes.is_empty() && !state.running;
        }
        Ok(empty)
    }
    fn write(&mut self, fd: OutputFd, bytes: &[u8]) -> io::Result<usize> {
        self.console
            .write(
                match fd {
                    OutputFd::Stdout => ConsoleStream::Output,
                    OutputFd::Stderr => ConsoleStream::Error,
                },
                bytes,
            )
            .map_err(io_error)
    }
    fn read_stdin(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let data = self.console.read(bytes.len()).map_err(io_error)?;
        bytes[..data.len()].copy_from_slice(&data);
        Ok(data.len())
    }
    fn stdin_ready(&mut self) -> io::Result<bool> {
        Ok(self.console.poll(ConsoleStream::Input, 1).0 != 0)
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        self.abort_host();
    }
}

#[cfg(test)]
mod tests;
