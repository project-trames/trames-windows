// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
#[test]
fn full_runtime_elf_processes_signals_memory_files_pipes_and_timers() {
    let image = include_bytes!(concat!(env!("OUT_DIR"), "/session.elf"));
    for cpus in [1, 20] {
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

#[test]
fn host_error_and_unwind_cancel_original_io_before_the_pool_joins() {
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc, Arc,
    };
    struct Pending {
        ready: mpsc::Sender<()>,
        cancel: mpsc::Receiver<()>,
        released: Arc<AtomicBool>,
    }
    impl trames_linux::HostFileTask for Pending {
        fn run(self: Box<Self>, _: Option<trames_linux::HostFileAdmission>) {
            self.ready.send(()).unwrap();
            self.released.store(
                self.cancel
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .is_ok(),
                Relaxed,
            );
        }
        fn fail(self: Box<Self>) {
            panic!("original I/O admission failed");
        }
    }
    struct Host {
        panic: bool,
        cancel: Option<mpsc::Sender<()>>,
        released: Arc<AtomicBool>,
        aborts: Arc<AtomicUsize>,
    }
    impl trames_linux::GuestOutput for Host {
        fn source_console(&mut self) -> Arc<dyn trames_vfs::ConsoleIo> {
            Arc::new(trames_vfs::CapturedConsole::default())
        }
        fn bind_host_files(
            &mut self,
            executor: Arc<dyn trames_linux::FileExecutor>,
            _: Arc<trames_linux::FileLayouts>,
        ) {
            let (ready, started) = mpsc::channel();
            let (cancel, receive) = mpsc::channel();
            self.cancel = Some(cancel);
            executor.submit_host(
                Box::new(Pending {
                    ready,
                    cancel: receive,
                    released: self.released.clone(),
                }),
                None,
            );
            started
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
        }
        fn host_interest(&mut self, _: &mut trames_linux::HostWait) -> std::io::Result<()> {
            if self.panic {
                panic!("test host unwind");
            }
            Err(std::io::Error::other("test host I/O error"))
        }
        fn abort_host(&mut self) {
            self.aborts.fetch_add(1, Relaxed);
            let _ = self.cancel.take().unwrap().send(());
        }
        fn write(&mut self, _: trames_linux::OutputFd, _: &[u8]) -> std::io::Result<usize> {
            unreachable!()
        }
    }
    for panic in [false, true] {
        let mut runtime = trames_session::Runtime::<Cpu>::load(
            include_bytes!(concat!(env!("OUT_DIR"), "/session.elf")),
            &["scope".into()],
            &[],
        )
        .unwrap();
        runtime.cpu_count = 1;
        let mut host = Host {
            panic,
            cancel: None,
            released: Arc::default(),
            aborts: Arc::default(),
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime.run(&mut host, u64::MAX)
        }));
        assert_eq!(result.is_err(), panic);
        if let Ok(result) = result {
            assert!(result.is_err());
        }
        assert_eq!(host.aborts.load(Relaxed), 1);
        assert!(
            host.released.load(Relaxed),
            "the original pending operation must cancel before worker join"
        );
    }
}

#[test]
fn standard_vdso_entries_clock_entropy_and_getcpu_use_real_guest_fast_paths() {
    let mut runtime = trames_session::Runtime::<Cpu>::load(
        include_bytes!(concat!(env!("OUT_DIR"), "/vdso.elf")),
        &["native-vdso".into()],
        &[],
    )
    .unwrap();
    runtime.cpu_count = 20;
    let mut output = trames_linux::CapturedOutput::default();
    let exit = runtime.run(&mut output, u64::MAX).unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout.read(65536)).into_owned();
    eprintln!("WHPX_VDSO_GUEST\n{stdout}");
    assert_eq!(
        exit.code,
        0,
        "{stdout}; stderr={:?}",
        output.stderr.read(65536)
    );
    assert!(stdout.contains("exports,12\n"));
    assert!(stdout.contains("runtime_slots,20\n"));
    assert!(stdout.contains("denied_syscalls_fast_returns,10000\n"));
    assert!(stdout.contains("wall_denied_syscalls_fast_returns,50000\n"));
    assert!(stdout.contains("passed,1\n"));
}

#[test]
fn uncontended_yield_coalesces_native_assignments() {
    for cpus in [1, 20] {
        let mut runtime = trames_session::Runtime::<Cpu>::load(
            include_bytes!(concat!(env!("OUT_DIR"), "/yield.elf")),
            &["native-yield".into()],
            &[],
        )
        .unwrap();
        runtime.cpu_count = cpus;
        let exit = runtime
            .run(&mut trames_linux::CapturedOutput::default(), u64::MAX)
            .unwrap();
        assert_eq!(exit.code, 0);
        assert!(runtime.metrics.worker_syscalls >= 4096);
        // Real WHP assignments retain their bounded physical quantum. Those
        // deadline cancellations are required even with no guest competitor;
        // explicit yields must no longer cause one assignment per syscall.
        assert!(runtime.metrics.worker_slices < 256);
        eprintln!(
            "WHPX_YIELD cpus={cpus} syscalls={} assignments={} yields={}",
            runtime.metrics.worker_syscalls,
            runtime.metrics.worker_slices,
            runtime.metrics.worker_task_yields,
        );
    }
}

#[test]
#[ignore = "20-core native mapping stress; run under the bounded validation harness"]
fn twenty_core_mapping_shootdown_preserves_registers_and_synchronous_faults() {
    let mut runtime = trames_session::Runtime::<Cpu>::load(
        include_bytes!(concat!(env!("OUT_DIR"), "/mm-shootdown.elf")),
        &["mm-shootdown".into()],
        &[],
    )
    .unwrap();
    runtime.cpu_count = 20;
    let resumed = profile::test_calls("mm_resume");
    let withdrawn = profile::test_calls("mapping_withdraw");
    let shootdowns = profile::test_calls("tlb_shootdown");
    let mut output = trames_linux::CapturedOutput::default();
    let exit = runtime.run(&mut output, u64::MAX).unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout.read(65536)).into_owned();
    let resumed = profile::test_calls("mm_resume") - resumed;
    let withdrawn = profile::test_calls("mapping_withdraw") - withdrawn;
    let shootdowns = profile::test_calls("tlb_shootdown") - shootdowns;
    eprintln!(
        "{stdout}WHPX_MM_STRESS resumes={resumed} withdrawals={withdrawn} shootdowns={shootdowns} assignments={} syscalls={}",
        runtime.metrics.worker_slices, runtime.metrics.worker_syscalls
    );
    assert_eq!(exit.code, 0, "{stdout}");
    assert!(stdout.contains("MM_STRESS threads=20 faults=4000 canaries=17 gpr=16 ymm=16 PASS"));
    assert!(
        withdrawn >= 12_000,
        "anonymous operations fell back to full checkpoints: {withdrawn}"
    );
    assert!(
        shootdowns > 0,
        "test never withdrew a present native translation"
    );
    assert!(runtime.metrics.vm_local_syscalls >= 12_000);
}

#[test]
fn avx_vnni_dot_products_survive_signal_frames_and_twenty_runtime_slots() {
    if features::profile().unwrap().structured1 == 0 {
        return;
    }
    assert!(
        <Cpu as trames_engine::Cpu<trames_execution::X86_64Abi>>::feature_names()
            .split_whitespace()
            .any(|name| name == "avx_vnni")
    );
    let mut runtime = trames_session::Runtime::<Cpu>::load(
        include_bytes!(concat!(env!("OUT_DIR"), "/avx-vnni.elf")),
        &["avx-vnni".into()],
        &[],
    )
    .unwrap();
    runtime.cpu_count = 20;
    let mut output = trames_linux::CapturedOutput::default();
    let exit = runtime.run(&mut output, u64::MAX).unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout.read(65536)).into_owned();
    assert_eq!(
        exit.code,
        0,
        "{stdout}; stderr={:?}",
        output.stderr.read(65536)
    );
    assert_eq!(
        stdout,
        "AVX_VNNI slots=20 signals=20 lanes=8 result=16 PASS\n"
    );
    eprintln!("{stdout}");
}
