// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::time::{Duration, Instant};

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
        "doorbell probe run",
    )
    .unwrap();
    exit
}

#[test]
#[ignore = "native 100k roundtrip measurement; run without competing benchmarks"]
fn compare_public_doorbells_on_one_native_processor() {
    // Increment R12 before every exit. Repeatedly returning the same exit must
    // not be mistaken for a resumed guest. No user state or app instance exists.
    for (name, instruction, reason) in [
        ("out", &[0xe6, 0xf4][..], WHvRunVpExitReasonX64IoPortAccess),
        ("hlt", &[0xf4][..], WHvRunVpExitReasonX64Halt),
        (
            "unmapped_gpa",
            &[0xc6, 0x07, 0x00][..],
            WHvRunVpExitReasonMemoryAccess,
        ),
        ("cpuid", &[0x0f, 0xa2][..], WHvRunVpExitReasonX64Cpuid),
    ] {
        let mut machine = Machine::new().unwrap();
        let fault_address = monitor::VIRTUAL_BASE + 0x3000;
        // A valid supervisor PTE naming an intentionally unregistered GPA.
        unsafe {
            machine
                .tables
                .map_supervisor(fault_address, 0xf000_00000, true, false, || {
                    page(&machine.cpu)
                })
        }
        .unwrap();
        machine.set64(WHvX64RegisterRdi, fault_address).unwrap();
        let address = monitor::VIRTUAL_BASE + 0xd00;
        let timer = deadline::Timer::new(machine.cancellation()).unwrap();

        let mut code = vec![0x49, 0xff, 0xc4]; // inc r12
        code.extend_from_slice(instruction);
        code.extend_from_slice(&[0xeb, (-(code.len() as i8) - 2) as u8]);
        machine.cpu.ram.put(0x10000 + 0xd00, &code);
        machine
            .set(
                &[WHvX64RegisterRip, WHvX64RegisterR12],
                &[
                    WHV_REGISTER_VALUE { Reg64: address },
                    WHV_REGISTER_VALUE { Reg64: 0 },
                ],
            )
            .unwrap();
        let guard = timer.arm(Duration::from_secs(2)).unwrap();
        let first = raw_run(&machine);
        assert_eq!(first.ExitReason, reason, "{name}");
        let initial_rip = first.VpContext.Rip;
        let second = raw_run(&machine);
        drop(guard);
        let completed = machine.get64(WHvX64RegisterR12).unwrap();
        let direct = second.ExitReason == reason && completed == 2;
        eprintln!("WHPX_DOORBELL_PROBE name={name} exit_rip_delta={} direct_resume={direct} second_reason={} iterations={completed}", initial_rip-address,second.ExitReason);
        // Measure reliable public resume strategies. HLT may need activity
        // reset; RIP-only and RIP+activity are both explicit candidates.
        let strategies: &[&str] = if direct {
            &["direct", "rip"]
        } else if name == "hlt" {
            &["rip", "rip_activity"]
        } else {
            &["rip"]
        };
        for &strategy in strategies {
            if strategy == "rip_activity" {
                if let Err(error) = machine.set64(WHvRegisterInternalActivityState, 0) {
                    eprintln!(
                        "WHPX_DOORBELL_UNAVAILABLE name={name} strategy={strategy} error={error}"
                    );
                    continue;
                }
            }
            machine
                .set(
                    &[WHvX64RegisterRip, WHvX64RegisterR12],
                    &[
                        WHV_REGISTER_VALUE { Reg64: address },
                        WHV_REGISTER_VALUE { Reg64: 0 },
                    ],
                )
                .unwrap();
            let guard = timer.arm(Duration::from_secs(10)).unwrap();
            let mut success = true;
            let start = Instant::now();
            for _ in 0..100_000 {
                if strategy == "rip" {
                    machine.set64(WHvX64RegisterRip, address).unwrap();
                } else if strategy == "rip_activity" {
                    machine
                        .set(
                            &[WHvX64RegisterRip, WHvRegisterInternalActivityState],
                            &[
                                WHV_REGISTER_VALUE { Reg64: address },
                                WHV_REGISTER_VALUE { Reg64: 0 },
                            ],
                        )
                        .unwrap();
                }
                if raw_run(&machine).ExitReason != reason {
                    success = false;
                    break;
                }
            }
            let elapsed = start.elapsed();
            drop(guard);
            let completed = machine.get64(WHvX64RegisterR12).unwrap();
            success &= completed == 100_000;
            eprintln!("WHPX_DOORBELL_ROUNDTRIP name={name} strategy={strategy} completed={completed} valid={success} total_ns={} ns_per_roundtrip={}",elapsed.as_nanos(),elapsed.as_nanos()/100_000);
        }
    }
}
