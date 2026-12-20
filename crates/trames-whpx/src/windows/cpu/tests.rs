// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::time::{Duration, Instant};
use trames_engine::Cpu as _;
use trames_execution::SyscallRegisters;
use trames_memory::{Access, Permissions};
const CODE: u64 = 0x400000;
const DATA: u64 = 0x1_0000_0000;
fn memory(code: &[u8]) -> Memory {
    let mut memory = Memory::default();
    memory.map(CODE, 4096, Permissions::RW).unwrap();
    memory.write(CODE, code).unwrap();
    memory.protect(CODE, 4096, Permissions::RX).unwrap();
    memory.map(DATA, 4096, Permissions::RW).unwrap();
    memory
}
fn event(cpu: &mut Cpu, engine: &mut Engine, memory: &mut Memory) -> Outcome {
    for _ in 0..64 {
        let result = cpu.run(engine, memory, 0);
        if !matches!(result, Outcome::Yield { .. }) {
            return result;
        }
    }
    panic!("bounded guest did not reach an event")
}
#[test]
fn cpu_trait_uses_canonical_memory_cow_and_permissions() {
    let mut code = vec![0x48, 0xbb]; // movabs DATA,%rbx; incq (%rbx); getpid; UD2
    code.extend_from_slice(&DATA.to_le_bytes());
    code.extend_from_slice(&[
        0x48, 0xff, 0x03, 0x48, 0xc7, 0xc0, 39, 0, 0, 0, 0x0f, 0x05, 0x0f, 0x0b,
    ]);
    let mut parent = memory(&code);
    parent.write_array(DATA, 41u64.to_le_bytes()).unwrap();
    let mut cpu = Cpu::new(CODE, 0x7fff_ffff_e000);
    fn native_task<C: trames_engine::X86_64Cpu>(_: &C) {}
    native_task(&cpu);
    cpu.state.fs_base = DATA + 0x100;
    cpu.state.gs_base = DATA + 0x200;
    cpu.state.trap = 3;
    cpu.state.error_code = 77;
    cpu.state.fault_address = 0x12345678;
    let mut engine = Engine::default();
    assert!(matches!(
        event(&mut cpu, &mut engine, &mut parent),
        Outcome::Syscall { .. }
    ));
    assert_eq!(parent.read_array::<8>(DATA).unwrap(), 42u64.to_le_bytes());
    assert_eq!(cpu.syscall_number(), 39);
    cpu.set_syscall_result(1234);
    assert_eq!((cpu.syscall_number(), cpu.syscall_result()), (39, 1234));
    assert_eq!(
        (cpu.state.regs.rip, cpu.state.regs.rbx, cpu.state.regs.rax),
        (CODE + 22, DATA, 1234)
    );
    assert_eq!(
        (
            cpu.state.trap,
            cpu.state.error_code,
            cpu.state.fault_address
        ),
        (3, 77, 0x12345678),
        "shadow faults stay private"
    );
    assert_eq!(
        (cpu.state.fs_base, cpu.state.gs_base),
        (DATA + 0x100, DATA + 0x200)
    );
    assert!(engine.mapped_bytes() >= 8192 && engine.ram_slots() >= 1);
    assert!(
        matches!(event(&mut cpu,&mut engine,&mut parent),Outcome::Fault(Fault::Exception(e)) if e.vector==6 && e.signal==4)
    );
    assert_eq!(
        cpu.state.orig_rax,
        u64::MAX,
        "user exception is not a syscall entry"
    );
    let mut child = parent.try_fork_for(8).unwrap();
    let mut child_cpu = cpu.clone();
    child_cpu.set_pc(CODE);
    assert!(matches!(
        event(&mut child_cpu, &mut engine, &mut child),
        Outcome::Syscall { .. }
    ));
    assert_eq!(child.read_array::<8>(DATA).unwrap(), 43u64.to_le_bytes());
    assert_eq!(parent.read_array::<8>(DATA).unwrap(), 42u64.to_le_bytes());
    cpu.set_pc(CODE);
    parent.protect(DATA, 4096, Permissions::R).unwrap();
    assert!(
        matches!(event(&mut cpu,&mut engine,&mut parent),Outcome::Fault(Fault::Memory {pc,error:MemoryError::Permission {address,access:Access::Write}}) if pc==CODE+10 && address==DATA)
    );
    // A withdrawn shadow leaf can be non-present even when the canonical
    // VMA is R. Original Memory, not the hardware P bit, proves ACCERR.
    assert_eq!(
        (
            cpu.state.trap,
            cpu.state.error_code & !1,
            cpu.state.fault_address
        ),
        (14, 6, DATA)
    );
    // Losing a worker cannot discard the Memory bytes. A new VM must rehome
    // the old canonical allocation rather than trusting its retired GPA.
    drop(engine);
    assert_eq!(parent.read_array::<8>(DATA).unwrap(), 42u64.to_le_bytes());
    parent.protect(DATA, 4096, Permissions::RW).unwrap();
    cpu.set_pc(CODE);
    let mut replacement = Engine::default();
    assert!(matches!(
        event(&mut cpu, &mut replacement, &mut parent),
        Outcome::Syscall { .. }
    ));
    assert_eq!(parent.read_array::<8>(DATA).unwrap(), 43u64.to_le_bytes());
}
#[test]
fn public_cpu_interrupts_uncooperative_code_and_retires_handles() {
    let mut memory = memory(&[0x49, 0xff, 0xc4, 0xeb, 0xfb]); // inc r12; jmp
    let mut cpu = Cpu::new(CODE, 0x7fff_ffff_e000);
    cpu.state.orig_rax = 39;
    let mut engine = Engine::default();
    let interrupt = Cpu::begin_execution(&mut engine).unwrap().unwrap();
    let mut registry = Registry::default();
    let begin = Instant::now();
    std::thread::scope(|scope| {
        let sender = scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(5));
            interrupt.request_exit();
        });
        let outcome = Cpu::QUIESCED.unwrap()(
            &mut cpu,
            &mut engine,
            &mut memory,
            &mut registry,
            Duration::from_secs(2),
        );
        assert!(matches!(outcome, Outcome::Yield { .. }), "{outcome:?}");
        sender.join().unwrap();
    });
    assert!(begin.elapsed() < Duration::from_secs(1));
    assert!(cpu.state.regs.r12 > 0, "actual hardware loop ran");
    assert_eq!(
        cpu.state.orig_rax,
        u64::MAX,
        "live user interrupt clears old syscall identity"
    );
    let count = cpu.state.regs.r12;
    Cpu::finish_execution(&mut engine);
    assert!(matches!(
        Cpu::QUIESCED.unwrap()(
            &mut cpu,
            &mut engine,
            &mut memory,
            &mut registry,
            Duration::from_millis(20)
        ),
        Outcome::Yield { .. }
    ));
    assert!(cpu.state.regs.r12 > count);
    drop(engine);
    interrupt.request_exit(); // retained stale handle must be inert
    let mut next = Engine::default();
    let before = cpu.state.regs.r12;
    assert!(matches!(
        cpu.run(&mut next, &mut memory, 0),
        Outcome::Yield { .. }
    ));
    assert!(cpu.state.regs.r12 > before);
    let saved = cpu.state.clone();
    Cpu::set_execution_deadline(&mut next, Some(Instant::now() - Duration::from_millis(1)));
    assert!(matches!(
        cpu.run(&mut next, &mut memory, 0),
        Outcome::Yield { .. }
    ));
    assert_eq!(
        cpu.state, saved,
        "expired explicit deadline executes no user work"
    );
}

#[test]
fn media_entry_is_opt_in_task_local_and_returns_through_hardware_ret() {
    use trames_x86_64::native;
    let mut engine = Engine::default();
    for module in [native::AUDIO, native::VIDEO, native::VULKAN] {
        let mut code = native::stub(module as u32, 1).to_vec();
        code.resize(32, 0x90);
        code.extend_from_slice(&[0x48, 0x89, 0xc3, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
        let mut memory = memory(&code);
        memory
            .write_array(DATA + 512, (CODE + 32).to_le_bytes())
            .unwrap();
        let mut cpu = Cpu::new(CODE, DATA + 512);
        cpu.state.regs.rdi = 7;
        cpu.state.regs.rsi = DATA;
        cpu.state.regs.rdx = 128;
        cpu.state.regs.r12 = 0x12345678;
        cpu.state.fs_base = DATA + 64;
        cpu.state.gs_base = DATA + 128;
        cpu.state.orig_rax = 99;
        let fp = cpu.state.fp.clone();
        assert!(matches!(event(&mut cpu, &mut engine, &mut memory),
            Outcome::Fault(Fault::Exception(e)) if e.vector == 6 && e.signal == 4));
        cpu.set_pc(CODE);
        cpu.state.trap = 3;
        cpu.state.error_code = 77;
        cpu.state.fault_address = 0x1234;
        cpu.state.orig_rax = 99;
        match module {
            native::AUDIO => cpu.set_audio_calls(true),
            native::VIDEO => cpu.set_video_calls(true),
            _ => cpu.set_vulkan_calls(true),
        }
        assert!(matches!(event(&mut cpu, &mut engine, &mut memory),
            Outcome::NativeCall {pc, module: accepted, function: 1, instructions: 0}
            if pc == CODE + native::CALL_OFFSET as u64 && accepted == module));
        assert_eq!(native::arguments(&cpu.state.regs), [7, DATA, 128]);
        assert_eq!(
            (
                cpu.state.trap,
                cpu.state.error_code,
                cpu.state.fault_address,
                cpu.state.orig_rax
            ),
            (3, 77, 0x1234, 99)
        );
        assert_eq!(cpu.state.fp, fp);
        assert_eq!(
            (cpu.state.fs_base, cpu.state.gs_base, cpu.state.regs.r12),
            (DATA + 64, DATA + 128, 0x12345678)
        );
        // Sharing this worker/VM cannot grant a fresh task the caller's opt-in.
        let mut denied = Cpu::new(CODE, DATA + 512);
        denied.restore_architectural_state(&cpu.state);
        assert!(matches!(event(&mut denied, &mut engine, &mut memory),
            Outcome::Fault(Fault::Exception(e)) if e.vector == 6 && e.signal == 4));
        // A cloned task retains the pending call and its explicit opt-in.
        let mut resumed = cpu.clone();
        assert!(matches!(
            event(&mut resumed, &mut engine, &mut memory),
            Outcome::NativeCall { .. }
        ));
        native::complete(&mut resumed.state.regs, CODE + 12, 42, true);
        assert!(matches!(
            event(&mut resumed, &mut engine, &mut memory),
            Outcome::Syscall { .. }
        ));
        assert_eq!(
            (
                resumed.state.regs.rbx,
                resumed.state.regs.rdx,
                resumed.state.regs.rsp
            ),
            (42, 1, DATA + 520)
        );
        assert_eq!(resumed.syscall_number(), 39);
    }
}

#[test]
fn media_entry_rejects_unknown_functions_and_changed_marker() {
    use trames_x86_64::native;
    let mut engine = Engine::default();
    for (module, function, corrupt) in [
        (native::AUDIO, 2, false),
        (0x10009, 1, false),
        (native::AUDIO, 1, true),
    ] {
        let mut code = native::stub(module as u32, function);
        if corrupt {
            code[14] ^= 1;
        }
        let mut memory = memory(&code);
        let mut cpu = Cpu::new(CODE, DATA + 512);
        cpu.set_audio_calls(true);
        assert!(matches!(event(&mut cpu, &mut engine, &mut memory),
            Outcome::Fault(Fault::Exception(e)) if e.vector == 6 && e.signal == 4));
    }
}

// WHPX may preempt even a short instruction sequence. Only an actual
// syscall hands the mailbox to its caller. Never replay from the first PC.
fn reach_getpid(
    cpu: &mut Cpu,
    engine: &mut Engine,
    mut enter: impl FnMut(&mut Cpu, &mut Engine) -> Outcome,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "getpid did not complete");
        match enter(cpu, engine) {
            Outcome::Syscall { .. } => {
                assert_eq!(cpu.syscall_number(), 39);
                return;
            }
            Outcome::Yield { .. } => {
                let state = cpu.architectural_state();
                eprintln!("getpid preempted at {:#x}", state.regs.rip);
                Cpu::finish_execution(engine);
                Cpu::begin_execution(engine).unwrap();
                assert_eq!(state, cpu.architectural_state());
            }
            other => panic!("unexpected getpid outcome {other:?}"),
        }
    }
}

#[test]
fn worker_mailbox_state_can_be_cloned_and_migrated_immediately() {
    // movd xmm0,esi; getpid
    let mut memory = memory(&[0x66, 0x0f, 0x6e, 0xc6, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
    let mut registry = Registry::default();
    registry.use_hardware();
    super::super::space::SharedSpace::prepare(&mut memory, &mut registry).unwrap();
    let mut view = memory.parallel_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut cpu = Cpu::new(CODE, 0x7fff_ffff_e000);
    cpu.state.regs.rsi = 0xaabbccdd;
    let mut engine = Engine::default();
    Cpu::begin_execution(&mut engine).unwrap();
    reach_getpid(&mut cpu, &mut engine, |cpu, engine| {
        cpu.run_scheduled(engine, &mut view, None, false)
    });
    let mut other = Engine::default();
    assert_eq!(cpu.clone().architectural_state(), cpu.architectural_state());
    cpu.set_syscall_result(77);
    Cpu::finish_execution(&mut engine);
    let full = cpu.architectural_state();
    assert_eq!(full.regs.rax, 77);
    assert_eq!(&full.fp.0[160..164], &0xaabbccddu32.to_le_bytes());
    let moved = cpu.clone();
    let full = std::thread::spawn(move || moved.architectural_state())
        .join()
        .unwrap();
    assert_eq!(&full.fp.0[160..164], &0xaabbccddu32.to_le_bytes());
    cpu.set_pc(CODE);
    Cpu::begin_execution(&mut other).unwrap();
    reach_getpid(&mut cpu, &mut other, |cpu, engine| {
        cpu.run_scheduled(engine, &mut view, None, false)
    });
    assert_eq!(
        &cpu.architectural_state().fp.0[160..164],
        &0xaabbccddu32.to_le_bytes()
    );
    Cpu::finish_execution(&mut other);
}

#[test]
fn parkable_entry_keeps_the_active_view_until_a_real_mapping_request() {
    struct Uncontended;
    impl trames_engine::MemoryPause for Uncontended {
        fn pause(&mut self, _: &mut Option<Box<View>>) -> bool {
            panic!("unexpected mapping handoff");
        }
    }
    let mut memory = memory(&[0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
    let mut registry = Registry::default();
    Cpu::prepare_hardware_memory(&mut memory, &mut registry).unwrap();
    let mut view = Some(Box::new(memory.parallel_view(&mut registry).unwrap()));
    Cpu::prepare_hardware_view(view.as_deref_mut().unwrap());
    let mut cpu = Cpu::new(CODE, 0x7fff_ffff_e000);
    let mut engine = Engine::default();
    Cpu::begin_execution(&mut engine).unwrap();
    let enter = Cpu::PARKABLE.unwrap();
    reach_getpid(&mut cpu, &mut engine, |cpu, engine| {
        enter(cpu, engine, &mut view, &mut Uncontended)
    });
    assert!(view.is_some());
    Cpu::finish_execution(&mut engine);
    drop(view);
    assert!(memory.parallel_views_quiescent());
}

#[test]
fn ordinary_public_entry_preserves_complete_worker_state() {
    let mut memory = memory(&[0x66, 0x0f, 0x6e, 0xc6, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
    let mut registry = Registry::default();
    registry.use_hardware();
    super::super::space::SharedSpace::prepare(&mut memory, &mut registry).unwrap();
    let mut view = memory.parallel_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut cpu = Cpu::new(CODE, 0x7fff_ffff_e000);
    cpu.state.regs.rsi = 0x12344321;
    let mut engine = Engine::default();
    Cpu::begin_execution(&mut engine).unwrap();
    let original = cpu.architectural_state();
    Cpu::set_execution_deadline(&mut engine, Some(Instant::now()));
    assert!(matches!(
        cpu.run_scheduled(&mut engine, &mut view, None, false),
        Outcome::Yield { .. }
    ));
    assert_eq!(original, cpu.architectural_state());
    Cpu::finish_execution(&mut engine);
    Cpu::begin_execution(&mut engine).unwrap();
    reach_getpid(&mut cpu, &mut engine, |cpu, engine| {
        cpu.run_scheduled(engine, &mut view, None, true)
    });
    cpu.set_pc(CODE);
    reach_getpid(&mut cpu, &mut engine, |cpu, engine| {
        cpu.run_scheduled(engine, &mut view, None, false)
    });
    assert_eq!(
        &cpu.architectural_state().fp.0[160..164],
        &0x12344321u32.to_le_bytes()
    );
    Cpu::finish_execution(&mut engine);
}
