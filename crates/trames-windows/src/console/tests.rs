// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::{
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
#[test]
fn split_console_utf8_keeps_incomplete_suffixes_but_malformed_bytes_make_progress() {
    let text = "中🚀".as_bytes();
    for end in 0..=text.len() {
        let expected = if end < 3 {
            0
        } else if end < 7 {
            3
        } else {
            7
        };
        assert_eq!(complete_utf8_prefix(&text[..end]), expected);
    }
    assert_eq!(complete_utf8_prefix(&[0xff, 0xe4, 0xb8]), 1);
    assert_eq!(complete_utf8_prefix(&[0xff, b'x']), 2);
}
#[test]
fn maximum_native_unicode_repeat_stays_bounded_and_does_not_drop_input() {
    let mut state = State {
        repeat: Some(Repeat {
            bytes: "🚀".as_bytes().to_vec(),
            left: 65535,
        }),
        ..State::default()
    };
    let mut bytes = Vec::new();
    while state.repeat.is_some() || !state.bytes.is_empty() {
        state.refill();
        assert!(state.bytes.len() <= CAPACITY);
        let count = state.bytes.len().min(317);
        bytes.extend(state.bytes.drain(..count));
    }
    assert_eq!(bytes, "🚀".repeat(65535).as_bytes());
}
#[test]
fn native_console_unicode_original_pty_viewport_and_cancellation() {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "console::tests::native_console_child",
            "--nocapture",
        ])
        .env("TRAMES_TEST_OWNED_CONSOLE", "1")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut timed_out = false;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            timed_out = true;
            child.kill().unwrap();
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        !timed_out && output.status.success(),
        "owned-console test: timeout={timed_out}, stdout={}, stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
struct OwnedConsole([HANDLE; 3]);
impl OwnedConsole {
    fn allocate() -> Self {
        let saved = unsafe {
            [
                GetStdHandle(STD_INPUT_HANDLE),
                GetStdHandle(STD_OUTPUT_HANDLE),
                GetStdHandle(STD_ERROR_HANDLE),
            ]
        };
        unsafe {
            FreeConsole();
        }
        assert_ne!(
            unsafe { AllocConsole() },
            0,
            "{}",
            io::Error::last_os_error()
        );
        let console = Self(saved);
        console.restore();
        console
    }
    fn restore(&self) {
        for (which, handle) in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .into_iter()
            .zip(self.0)
        {
            assert_ne!(unsafe { SetStdHandle(which, handle) }, 0);
        }
    }
}
impl Drop for OwnedConsole {
    fn drop(&mut self) {
        unsafe {
            FreeConsole();
        }
        self.restore();
    }
}
fn key(unit: u16) -> INPUT_RECORD {
    let mut key = KEY_EVENT_RECORD {
        bKeyDown: 1,
        wRepeatCount: 1,
        ..Default::default()
    };
    key.uChar.UnicodeChar = unit;
    INPUT_RECORD {
        EventType: KEY_EVENT as u16,
        Event: INPUT_RECORD_0 { KeyEvent: key },
    }
}
fn inject(input: &File, records: &[INPUT_RECORD]) {
    let mut written = 0;
    assert_ne!(
        unsafe {
            WriteConsoleInputW(
                input.as_raw_handle(),
                records.as_ptr(),
                records.len() as u32,
                &mut written,
            )
        },
        0
    );
    assert_eq!(written as usize, records.len());
}
#[test]
#[ignore = "isolated helper; the parent allocates its own console and enforces a deadline"]
fn native_console_child() {
    assert_eq!(
        std::env::var("TRAMES_TEST_OWNED_CONSOLE").as_deref(),
        Ok("1")
    );
    let _owned = OwnedConsole::allocate();
    let input = Arc::new(
        File::options()
            .read(true)
            .write(true)
            .open("CONIN$")
            .unwrap(),
    );
    let screen = Arc::new(
        File::options()
            .read(true)
            .write(true)
            .open("CONOUT$")
            .unwrap(),
    );
    let window = SMALL_RECT {
        Left: 0,
        Top: 0,
        Right: 79,
        Bottom: 19,
    };
    assert_ne!(
        unsafe { SetConsoleWindowInfo(screen.as_raw_handle(), 1, &window) },
        0
    );
    let original = mode(Some(&screen)).unwrap();
    let input_mode = mode(Some(&input)).unwrap();
    let captured =
        (input_mode | ENABLE_EXTENDED_FLAGS | ENABLE_MOUSE_INPUT) & !ENABLE_QUICK_EDIT_MODE;
    assert_ne!(
        unsafe { SetConsoleMode(input.as_raw_handle(), captured) },
        0
    );
    let before = mode(Some(&input)).unwrap();
    let mut output = Output::with_files([
        Some(input.clone()),
        Some(screen.clone()),
        Some(screen.clone()),
    ])
    .unwrap();
    assert!(output.is_terminal());
    let active = mode(Some(&input)).unwrap();
    assert_ne!(active & ENABLE_QUICK_EDIT_MODE, 0);
    assert_eq!(active & ENABLE_MOUSE_INPUT, 0);
    assert_ne!(active & ENABLE_WINDOW_INPUT, 0);
    assert_eq!(
        active & (ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT),
        0
    );
    assert_eq!(viewport(Some(&screen)), Some((20, 80)));
    assert_ne!(unsafe { FlushConsoleInputBuffer(input.as_raw_handle()) }, 0);
    inject(
        &input,
        &[INPUT_RECORD {
            EventType: WINDOW_BUFFER_SIZE_EVENT as u16,
            Event: INPUT_RECORD_0 {
                WindowBufferSizeEvent: WINDOW_BUFFER_SIZE_RECORD {
                    dwSize: COORD { X: 80, Y: 9001 },
                },
            },
        }],
    );
    let source = &output.console.streams[0];
    source.complete(source.native(&[]).map_err(errno));
    assert!(matches!(
        output.terminal_event(),
        Some(trames_linux::TerminalEvent::Resize {
            rows: 20,
            columns: 80
        })
    ));
    inject(&input, &[key(0x4e2d), key(0xd83d), key(0xde80), key(13)]);
    let mut runtime = trames_session::Runtime::<trames_whpx::Cpu>::load(
        include_bytes!(concat!(env!("OUT_DIR"), "/tty.elf")),
        &["native-tty".into()],
        &["TERM=xterm-256color".into()],
    )
    .unwrap();
    runtime.enable_terminal(Default::default()).unwrap();
    let exit = runtime.run(&mut output, u64::MAX).unwrap();
    assert_eq!(exit.code, 0);
    let mut text = [0u16; 32];
    let mut read = 0;
    assert_ne!(
        unsafe {
            ReadConsoleOutputCharacterW(
                screen.as_raw_handle(),
                text.as_mut_ptr(),
                text.len() as u32,
                COORD { X: 0, Y: 0 },
                &mut read,
            )
        },
        0
    );
    let text = &text[..read as usize];
    let actual = text.to_vec();
    // Compare with the same native host's direct Unicode output. Legacy
    // conhost cell queries can omit supplementary-plane glyphs entirely.
    let reference: Vec<u16> = "\x1b[2J\x1b[H中🚀\u{fffd}".encode_utf16().collect();
    let mut written = 0;
    assert_ne!(
        unsafe {
            WriteConsoleW(
                screen.as_raw_handle(),
                reference.as_ptr().cast(),
                reference.len() as u32,
                &mut written,
                std::ptr::null(),
            )
        },
        0
    );
    assert_eq!(written as usize, reference.len());
    let mut expected = [0u16; 32];
    assert_ne!(
        unsafe {
            ReadConsoleOutputCharacterW(
                screen.as_raw_handle(),
                expected.as_mut_ptr(),
                expected.len() as u32,
                COORD { X: 0, Y: 0 },
                &mut read,
            )
        },
        0
    );
    assert_eq!(
        actual,
        expected[..read as usize],
        "original PTY must match native Unicode console cells"
    );
    assert!(actual.contains(&0x4e2d) && actual.contains(&0xfffd));
    drop(output);
    assert_eq!(mode(Some(&input)), Some(before));
    assert_eq!(
        mode(Some(&screen)),
        Some(original),
        "stdout/stderr alias restores original mode"
    );
    // A fresh resource must cancel an actual blocking ReadConsoleInputW too.
    let output =
        Output::with_files([Some(input.clone()), Some(screen.clone()), Some(screen)]).unwrap();
    assert_ne!(unsafe { FlushConsoleInputBuffer(input.as_raw_handle()) }, 0);
    let stream = output.console.streams[0].clone();
    let (started, ready) = std::sync::mpsc::channel();
    let (done, completed) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        started.send(()).unwrap();
        done.send(
            stream
                .native(&[])
                .err()
                .map(|e| (e.raw_os_error(), e.kind())),
        )
        .unwrap();
    });
    ready.recv_timeout(Duration::from_secs(2)).unwrap();
    output.console.streams[0].close();
    let result = completed.recv_timeout(Duration::from_secs(3));
    if result.is_err() {
        inject(&input, &[key(b'x' as u16)]);
    }
    worker.join().unwrap();
    assert!(matches!(
        result.unwrap(),
        Some((Some(995), _)) | Some((None, io::ErrorKind::Interrupted))
    ));
}
