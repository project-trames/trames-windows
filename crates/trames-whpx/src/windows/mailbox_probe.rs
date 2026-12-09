// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use trames_execution::{X86_64AvxState, X86_64FpState};

#[test]
fn ring0_fp_and_tls_roundtrip_has_only_the_final_doorbell_exit() {
    let code = include_bytes!(concat!(env!("OUT_DIR"), "/mailbox-probe.bin"));
    assert!(code.len() <= 0x300);
    let mut capability = 0u64;
    let mut written = 0;
    let api = Api::load().unwrap();
    check(
        unsafe {
            api.capability(
                WHvCapabilityCodeProcessorFeatures,
                (&raw mut capability).cast(),
                8,
                &mut written,
            )
        },
        "probe capabilities",
    )
    .unwrap();
    let fsgsbase =
        capability & (1 << 22) != 0 && core::arch::x86_64::__cpuid_count(7, 0).ebx & 1 != 0;
    for xsave in [false, true] {
        if xsave && !features::profile().unwrap().avx {
            continue;
        }
        for fast_tls in [false, true] {
            if fast_tls && !fsgsbase {
                continue;
            }
            let machine = Machine::new().unwrap();
            let mut fp = X86_64FpState::default();
            fp.0[4] = 0xff;
            fp.0[24..28].copy_from_slice(&0x3f80u32.to_le_bytes());
            for i in 0..8 {
                fp.0[32 + i * 16..40 + i * 16].copy_from_slice(
                    &(0x8000_0000_0000_0000u64 + ((i as u64) << 56)).to_le_bytes(),
                );
                fp.0[40 + i * 16..42 + i * 16].copy_from_slice(&0x3fffu16.to_le_bytes());
            }
            let mut avx = X86_64AvxState::default();
            for i in 0..16 {
                fp.0[160 + i * 16..176 + i * 16].fill(i as u8 + 1);
                avx.0[i * 16..(i + 1) * 16].fill(i as u8 + 33);
            }
            machine.cpu.ram.put(MAILBOX + 0x1000, &avx.to_xsave(&fp));
            machine
                .cpu
                .ram
                .put(MAILBOX + 0xe20, &0x1234_5678_9000u64.to_le_bytes());
            machine
                .cpu
                .ram
                .put(MAILBOX + 0xe28, &0x2345_6789_a000u64.to_le_bytes());
            machine
                .cpu
                .ram
                .put(MAILBOX + 0xf00, &0x1f80u32.to_le_bytes());
            machine.cpu.ram.put(0x10000 + 0xd00, code);
            machine
                .set(
                    &[
                        WHvX64RegisterCr4,
                        WHvX64RegisterRip,
                        WHvX64RegisterRdi,
                        WHvX64RegisterR8,
                    ],
                    &[
                        WHV_REGISTER_VALUE {
                            Reg64: 0x620
                                | if xsave { 1 << 18 } else { 0 }
                                | if fast_tls { 1 << 16 } else { 0 },
                        },
                        WHV_REGISTER_VALUE {
                            Reg64: monitor::VIRTUAL_BASE + 0xd00,
                        },
                        WHV_REGISTER_VALUE {
                            Reg64: monitor::MAILBOX_ADDRESS,
                        },
                        WHV_REGISTER_VALUE {
                            Reg64: u64::from(xsave) | (u64::from(fast_tls) << 1),
                        },
                    ],
                )
                .unwrap();
            let mut exit = WHV_RUN_VP_EXIT_CONTEXT::default();
            let began = std::time::Instant::now();
            check(
                unsafe {
                    machine.partition.api.run(
                        machine.partition.handle,
                        machine.cpu.id,
                        (&raw mut exit).cast(),
                        size_of::<WHV_RUN_VP_EXIT_CONTEXT>() as u32,
                    )
                },
                "probe Ring0 run",
            )
            .unwrap();
            assert_eq!(
                exit.ExitReason, WHvRunVpExitReasonX64IoPortAccess,
                "first exit at {:#x}",
                exit.VpContext.Rip
            );
            let io = unsafe { exit.Anonymous.IoPortAccess };
            assert_eq!(
                (io.PortNumber, io.Rax as u8, exit.VpContext.Cs.Selector),
                (0xf4, 0x7e, 8),
                "probe raised an intermediate exception at {:#x}",
                exit.VpContext.Rip
            );
            for at in [0x1400, 0x1800] {
                let mut bytes = [0; X86_64AvxState::XSAVE_SIZE];
                machine.cpu.ram.copy(MAILBOX + at, &mut bytes);
                if xsave {
                    assert_eq!(
                        X86_64AvxState::from_xsave(&bytes, 7),
                        Some((fp.clone(), avx.clone()))
                    );
                } else {
                    let mut actual = X86_64FpState(bytes[..512].try_into().unwrap());
                    actual.sanitize();
                    assert_eq!(actual, fp);
                }
            }
            assert_eq!(machine.cpu.ram.word(MAILBOX + 0xe00), 0x1234_5678_9000);
            assert_eq!(machine.cpu.ram.word(MAILBOX + 0xe08), 0x2345_6789_a000);
            println!("WHPX_RING0_PROBE xsave={xsave} fsgsbase={fast_tls} exits=1 extra_exits=0 state=complete elapsed_ns={}",began.elapsed().as_nanos());
        }
    }
}
