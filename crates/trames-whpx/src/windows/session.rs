// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
#[test]
fn full_runtime_elf_processes_signals_memory_files_pipes_and_timers() {
    let image = include_bytes!(concat!(env!("OUT_DIR"), "/session.elf"));
    for cpus in [1, 4] {
        let mut runtime = trames_session::Runtime::<Cpu>::load(
            image,
            &["native-session".into(), "argument".into()],
            &["PATH=/bin".into()],
        )
        .unwrap();
        runtime.cpu_count = cpus;
        let mut output = trames_linux::CapturedOutput::default();
        let exit = runtime.run(&mut output, u64::MAX).unwrap();
        assert_eq!(
            exit.code,
            0,
            "CPUs={cpus}; output={:?}",
            output.stdout.read(65536)
        );
        assert_eq!(output.stdout.read(65536), b"child\nparent ok\n");
        assert!(output.stderr.read(65536).is_empty());
        let fd = runtime
            .linux
            .vfs
            .open_at(-100, b"/native.txt", 0, 0)
            .unwrap();
        assert_eq!(runtime.linux.vfs.read(fd, 16).unwrap(), b"disk");
        runtime.linux.vfs.close(fd).unwrap();
    }
}
