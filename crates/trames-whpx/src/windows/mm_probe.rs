// SPDX-License-Identifier: GPL-3.0-or-later
//! Native semantic probe; no production checkpoint or scheduler changes.
use super::*;
use std::time::{Duration, Instant};
use trames_execution::{X86_64AvxState, X86_64Registers};
const CODE: u64 = 0x400000;
const HOT: u64 = 0x600000;

fn raw_run(machine: &Machine) -> WHV_RUN_VP_EXIT_CONTEXT {
    let mut exit = WHV_RUN_VP_EXIT_CONTEXT::default();
    check(
        unsafe {
            machine.partition.api.run(
                machine.partition.handle,
                machine.cpu.id,
                (&raw mut exit).cast(),
                size_of::<WHV_RUN_VP_EXIT_CONTEXT>() as u32,
            )
        },
        "mm probe run",
    )
    .unwrap();
    exit
}
fn assert_user_cancel(exit: &WHV_RUN_VP_EXIT_CONTEXT) {
    assert_eq!(exit.ExitReason, WHvRunVpExitReasonCanceled);
    assert_eq!(exit.VpContext.Cs.Selector, 0x33);
    // Public WHV_X64_VP_EXECUTION_STATE: pending bit 6, shadow bit 12.
    // https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/funcs/whvexitcontextdatatypes
    let state = unsafe { exit.VpContext.ExecutionState.AsUINT16 };
    assert_eq!(state & 3, 3);
    assert_eq!(state & ((1 << 6) | (1 << 12)), 0);
    assert!([CODE, CODE + 7].contains(&exit.VpContext.Rip));
}
fn new_machine(state: &X86_64UserState) -> Machine {
    let mut machine = Machine::new().unwrap();
    // incq HOT(%rip); jmp CODE. No GPR, FP or TLS register is modified.
    let mut code = vec![0x48, 0xff, 0x05];
    code.extend_from_slice(&((HOT - CODE - 7) as i32).to_le_bytes());
    code.extend_from_slice(&[0xeb, 0xf7]);
    machine.map_page(CODE, &code, Permissions::RX).unwrap();
    machine.map_page(HOT, &[0; 8], Permissions::RW).unwrap();
    machine.restore_user(state).unwrap();
    machine
}
fn counter(machine: &Machine) -> u64 {
    // The native processor is stopped; this fixture owns its private page.
    unsafe { machine.users[&HOT].0.storage.pointer().cast::<u64>().read() }
}
fn warm(machine: &Machine, timer: &deadline::Timer) {
    for _ in 0..10 {
        let guard = timer.arm(Duration::from_millis(2)).unwrap();
        let exit = raw_run(machine);
        drop(guard);
        assert_eq!(exit.ExitReason, WHvRunVpExitReasonCanceled);
        if exit.VpContext.Cs.Selector == 0x33 {
            assert_user_cancel(&exit);
            assert!(counter(machine) > 0);
            return;
        }
    }
    panic!("native probe never reached CPL3");
}
#[test]
#[ignore = "native mm-shootdown semantic probe; run without competing benchmarks"]
fn canceled_user_resume_preserves_hardware_and_same_cr3_invalidates_hot_ptes() {
    assert!(
        features::profile().unwrap().avx,
        "AVX probe needs AVX hardware"
    );
    let mut state = X86_64UserState::for_exec(CODE, 0x701ff0);
    state.regs = X86_64Registers {
        rax: 0x1001,
        rbx: 0x2002,
        rcx: 0x3003,
        rdx: 0x4004,
        rsi: 0x5005,
        rdi: 0x6006,
        rbp: 0x7007,
        rsp: state.regs.rsp,
        r8: 0x8008,
        r9: 0x9009,
        r10: 0xa00a,
        r11: 0xb00b,
        r12: 0xc00c,
        r13: 0xd00d,
        r14: 0xe00e,
        r15: 0xf00f,
        rip: CODE,
        rflags: 0x202,
    };
    state.fs_base = 0x1234_5678_9000;
    state.gs_base = 0x2345_6789_a000;
    let mut avx = X86_64AvxState::default();
    for i in 0..16 {
        state.fp.0[160 + i * 16..176 + i * 16].fill(i as u8 + 1);
        avx.0[i * 16..(i + 1) * 16].fill(i as u8 + 33);
    }
    state.avx = Some(avx);
    let mut machine = new_machine(&state);
    let timer = deadline::Timer::new(machine.cancellation()).unwrap();
    warm(&machine, &timer);
    let before = counter(&machine);
    machine.register_traffic.clear();
    let xsave_gets = profile::test_calls("get_xsave");
    let xsave_sets = profile::test_calls("set_xsave");
    let began = Instant::now();
    let mut cancels = 0;
    while cancels < 10_000 && began.elapsed() < Duration::from_secs(16) {
        let guard = timer.arm(Duration::from_micros(100)).unwrap();
        let exit = raw_run(&machine);
        drop(guard);
        assert_user_cancel(&exit);
        cancels += 1;
    }
    assert!(cancels >= 1_000);
    assert!(counter(&machine) > before);
    assert_eq!(machine.register_traffic.gets.get(), 0);
    assert_eq!(machine.register_traffic.sets.get(), 0);
    assert_eq!(profile::test_calls("get_xsave"), xsave_gets);
    assert_eq!(profile::test_calls("set_xsave"), xsave_sets);
    let elapsed = began.elapsed();
    // Capture only once, after the measured zero-register-API resume loop.
    let actual = machine
        .capture(trames_x86_64::checkpoint::Location::User)
        .unwrap();
    assert_eq!(actual.regs.rflags & !0x8d4, state.regs.rflags & !0x8d4);
    let mut expected = state.regs;
    expected.rip = actual.regs.rip;
    expected.rflags = actual.regs.rflags; // incq changes arithmetic flags.
    assert_eq!(actual.regs, expected);
    assert_eq!(actual.fp, state.fp);
    assert_eq!(actual.avx, state.avx);
    assert_eq!(
        (actual.fs_base, actual.gs_base),
        (state.fs_base, state.gs_base)
    );
    println!("WHPX_MM_RESUME cancels={cancels} get=0 set=0 get_xsave=0 set_xsave=0 all_gpr_xmm_ymm_tls=passed elapsed_ns={}", elapsed.as_nanos());
    drop(timer);
    drop(machine);
    for readonly in [false, true] {
        let mut passed = 0;
        let began = Instant::now();
        for _ in 0..256 {
            let initial = X86_64UserState::for_exec(CODE, 0x701ff0);
            let mut machine = new_machine(&initial);
            let timer = deadline::Timer::new(machine.cancellation()).unwrap();
            warm(&machine, &timer);
            // The processor is stopped and the fixture retains the hot RAM.
            if readonly {
                let gpa = machine.users[&HOT].0.physical_address();
                unsafe {
                    machine
                        .tables
                        .map_user(HOT, gpa, false, false, || page(&machine.cpu))
                }
                .unwrap();
            } else {
                assert!(unsafe { machine.tables.unmap_user(HOT) });
            }
            let root = machine.tables.root_address();
            machine.set64(WHvX64RegisterCr3, root).unwrap();
            let guard = timer.arm(Duration::from_millis(100)).unwrap();
            let exit = raw_run(&machine);
            drop(guard);
            let fault = exit.ExitReason == WHvRunVpExitReasonX64IoPortAccess
                && unsafe { exit.Anonymous.IoPortAccess.PortNumber } == 0xf4
                && machine.cpu.ram.word(MAILBOX + 0xb8) == 14
                && machine.cpu.ram.word(MAILBOX + 0xb0) == HOT
                && machine.cpu.ram.word(MAILBOX + 0xa0) & 7 == if readonly { 7 } else { 6 };
            passed += usize::from(fault);
            if !fault {
                println!(
                    "WHPX_MM_TLB_FAILURE readonly={readonly} reason={} rip={:#x}",
                    exit.ExitReason, exit.VpContext.Rip
                );
                break;
            }
        }
        println!("WHPX_MM_TLB strategy=same_cr3 readonly={readonly} passed={passed} trials=256 elapsed_ns={}",began.elapsed().as_nanos());
        assert_eq!(
            passed, 256,
            "same CR3 is insufficient; probe two-root flush next"
        );
    }
}
