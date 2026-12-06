// SPDX-License-Identifier: GPL-3.0-or-later
use trames_execution::X86_64UserState;
use trames_whpx::{Error, Exit, Machine, Permissions, Result};
const TEXT: u64 = 0x400000;
const STACK: u64 = 0x7fff_ffff_e000;
const IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/smoke.bin"));
fn require(condition: bool, message: &str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(Error(message.into()))
    }
}
fn syscall(vm: &mut Machine) -> Result<X86_64UserState> {
    require(
        matches!(vm.run()?, Exit::Syscall),
        "expected syscall doorbell",
    )?;
    vm.checkpoint_user()
}
pub fn run() -> Result<()> {
    println!("{}", trames_whpx::probe()?);
    let mut vm = Machine::new()?;
    vm.map_page(TEXT, IMAGE, Permissions::RX)?;
    vm.map_page(STACK - 4096, &[], Permissions::RW)?;
    vm.map_page(0x601000, &[], Permissions::READ)?;
    vm.map_page(0x602000, &[0x0f, 0x0b], Permissions::RW)?;
    let mut tls = [0u8; 16];
    tls[..8].copy_from_slice(&0x0123_4567_89ab_cdefu64.to_le_bytes());
    tls[8..].copy_from_slice(&0xfedc_ba98_7654_3210u64.to_le_bytes());
    vm.map_page(0x600000, &tls, Permissions::RW)?;
    vm.restore_user(&X86_64UserState::for_exec(TEXT, STACK))?;
    let first = syscall(&mut vm)?;
    require(
        first.regs.rax == 39
            && first.orig_rax == 39
            && first.cs == 0x33
            && first.ss == 0x2b
            && first.regs.r12 == 0x1122_3344_5566_7788
            && first.regs.r13 == 0x8877_6655_4433_2211,
        "CPL3 syscall registers differ",
    )?;
    vm.syscall_return(0x1234)?;
    let exit = syscall(&mut vm)?;
    require(
        exit.regs.rax == 60 && exit.regs.rdi == 0,
        "syscall return/resume failed",
    )?;
    println!("PASS native CPL3 + syscall arguments + return + GPR preservation");

    vm.restore_user(&X86_64UserState::for_exec(TEXT + 0x700, STACK))?;
    let state = syscall(&mut vm)?;
    require(
        state.regs.rax == 60 && state.regs.rdi == 0,
        "CPUID baseline leaked unsupported features",
    )?;
    println!("PASS conservative CPUID profile");

    let mut original = X86_64UserState::for_exec(TEXT + 0x800, STACK);
    original.fs_base = 0x600000;
    original.gs_base = 0x600000;
    vm.restore_user(&original)?;
    let saved = syscall(&mut vm)?;
    require(
        saved.regs.r12 == 0x0123_4567_89ab_cdef
            && saved.regs.r13 == 0xfedc_ba98_7654_3210
            && saved.fp.0[400..416] == [255; 16]
            && saved.fp.0[4] != 0,
        "TLS/SIMD/x87 capture failed",
    )?;
    // Replace this vCPU's user context, then restore the original task. This
    // catches lazy preservation that works only without an intervening task.
    vm.restore_user(&X86_64UserState::for_exec(TEXT, STACK))?;
    let _other = syscall(&mut vm)?;
    vm.restore_user(&saved)?;
    let restored = syscall(&mut vm)?;
    require(
        restored.regs.r14 == saved.regs.r12
            && restored.regs.r15 == saved.regs.r13
            && restored.fp == saved.fp
            && restored.fs_base == saved.fs_base
            && restored.gs_base == saved.gs_base,
        "task context restore failed",
    )?;
    println!("PASS task switch + FS/GS + XMM15 + x87 checkpoints");

    for (offset, vector, address, error_bits, name) in [
        (0x100, 6, 0, 0, "UD2"),
        (0x200, 14, 0x700000, 4, "unmapped read"),
        (0x300, 14, 0x601000, 7, "read-only write"),
        (0x400, 14, 0x602000, 21, "NX execute"),
        (0x500, 14, 0xffff_ffff_ffff_0000, 5, "supervisor access"),
        (0x600, 13, 0, 0, "user OUT"),
    ] {
        vm.restore_user(&X86_64UserState::for_exec(TEXT + offset, STACK))?;
        match vm.run()? {
            Exit::Exception {
                vector: actual,
                error,
                address: fault,
            } => {
                require(
                    actual == vector
                        && (vector != 14 || fault == address && error & 31 == error_bits),
                    &format!("{name}: vector={actual} error={error:#x} address={fault:#x}"),
                )?;
                let context = vm.checkpoint_user()?;
                require(
                    context.cs == 0x33 && context.orig_rax == u64::MAX && context.trap == vector,
                    "exception checkpoint misclassified",
                )?;
            }
            other => return Err(Error(format!("{name}: unexpected {other:?}"))),
        }
        println!("PASS {name}");
    }
    vm.restore_user(&X86_64UserState::for_exec(TEXT + 0xa00, STACK))?;
    let hello = syscall(&mut vm)?;
    require(
        hello.regs.rax == 1 && hello.regs.rdi == 1 && hello.regs.rdx < 4096,
        "hello write ABI differs",
    )?;
    let mut output = vec![0; hello.regs.rdx as usize];
    vm.read_user(hello.regs.rsi, &mut output)?;
    use std::io::Write;
    std::io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|e| Error(e.to_string()))?;
    vm.syscall_return(output.len() as u64)?;
    let exit = syscall(&mut vm)?;
    require(
        exit.regs.rax == 60 && exit.regs.rdi == 0,
        "hello exit ABI differs",
    )?;
    println!("PASS native amd64 hello/write/exit bring-up harness");

    vm.restore_user(&X86_64UserState::for_exec(TEXT + 0x900, STACK))?;
    let cancellation = vm.cancellation();
    // Acceptance-only helper. Production adds no cancellation/timer thread.
    let canceler = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        cancellation.cancel()
    });
    let interrupted = vm.run();
    canceler
        .join()
        .map_err(|_| Error("test cancellation thread panicked".into()))??;
    require(
        matches!(interrupted?, Exit::Canceled),
        "running vCPU did not cancel",
    )?;
    require(
        vm.checkpoint_user().is_err() && vm.restore_user(&original).is_err(),
        "arbitrary interrupted monitor was accepted as a complete task",
    )?;
    println!("PASS cross-thread WHPX cancellation + incomplete-checkpoint rejection");
    Ok(())
}
