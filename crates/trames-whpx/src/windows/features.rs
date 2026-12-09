// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional instructions confined to the existing x87/SSE/AVX task state bank.
use super::*;

pub(super) const BASELINE_NAMES: &str = "fpu tsc msr pae cx8 cmov mmx fxsr sse sse2 syscall nx lm";
pub(super) struct Profile {
    pub basic: u32,
    pub structured: u32,
    pub structured1: u32,
    pub extended: u32,
    pub rdtscp: u32,
    pub names: String,
    pub avx: bool,
}
// WinHvPlatformDefs.h WHV_PROCESSOR_FEATURES bits, not CPUID bit positions.
// Microsoft WHvGetCapability documents this independent capability namespace.
const OPTIONAL: &[(u8, u8, u8, &str)] = &[
    (0, 0, 0, "pni"),
    (17, 0, 1, "pclmulqdq"),
    (2, 0, 9, "ssse3"),
    (8, 0, 13, "cx16"),
    (3, 0, 19, "sse4_1"),
    (4, 0, 20, "sse4_2"),
    (29, 0, 22, "movbe"),
    (7, 0, 23, "popcnt"),
    (16, 0, 25, "aes"),
    (21, 0, 30, "rdrand"),
    (22, 1, 0, "fsgsbase"),
    (25, 1, 3, "bmi1"),
    (26, 1, 8, "bmi2"),
    (33, 1, 19, "adx"),
    (1, 2, 0, "lahf_lm"),
    (10, 2, 5, "abm"),
    (38, 3, 27, "rdtscp"),
];
impl Profile {
    fn select(capabilities: u64, host: [u32; 4]) -> Self {
        let mut masks = [0u32; 4];
        let mut names = BASELINE_NAMES.to_owned();
        for &(capability, bank, bit, name) in OPTIONAL {
            if capabilities & (1u64 << capability) != 0 && host[bank as usize] & (1u32 << bit) != 0
            {
                masks[bank as usize] |= 1u32 << bit;
                names.push(' ');
                names.push_str(name);
            }
        }
        Self {
            basic: masks[0],
            structured: masks[1],
            structured1: 0,
            extended: masks[2],
            rdtscp: masks[3],
            names,
            avx: false,
        }
    }
    fn enable_avx(
        &mut self,
        processor: u64,
        xsave: u64,
        host_basic: u32,
        host_structured: u32,
        host_structured1: u32,
    ) {
        if xsave & 5 != 5 || host_basic & ((1 << 26) | (1 << 28)) != (1 << 26) | (1 << 28) {
            return;
        }
        self.avx = true;
        self.basic |= (1 << 26) | (1 << 27) | (1 << 28);
        self.names.push_str(" xsave osxsave avx");
        if host_basic & (1 << 12) != 0 && xsave & (1 << 4) != 0 {
            self.basic |= 1 << 12;
            self.names.push_str(" fma");
        }
        if host_basic & (1 << 29) != 0 && processor & (1 << 20) != 0 {
            self.basic |= 1 << 29;
            self.names.push_str(" f16c");
        }
        if host_structured & (1 << 5) != 0 && xsave & (1 << 3) != 0 {
            self.structured |= 1 << 5;
            self.names.push_str(" avx2");
        }
        // WinHvPlatformDefs.h: WHV_PROCESSOR_XSAVE_FEATURES.AvxVnniSupport.
        // VEX AVX-VNNI uses the already enabled XMM/YMM state, no new component.
        if xsave & (1 << 30) != 0 && host_structured1 & (1 << 4) != 0 {
            self.structured1 = 1 << 4;
            self.names.push_str(" avx_vnni");
        }
    }
    fn load() -> Result<Self> {
        let api = Api::load()?;
        let mut capabilities = 0u64;
        let mut written = 0;
        // SAFETY: initialized 64-bit SDK processor-feature output.
        check(
            unsafe {
                api.capability(
                    WHvCapabilityCodeProcessorFeatures,
                    (&raw mut capabilities).cast(),
                    8,
                    &mut written,
                )
            },
            "WHvGetCapability(ProcessorFeatures)",
        )?;
        if written != 8 {
            return Err(Error("invalid WHP processor-feature size".into()));
        }
        let basic = core::arch::x86_64::__cpuid(1);
        let max = core::arch::x86_64::__cpuid(0).eax;
        let structured = if max >= 7 {
            core::arch::x86_64::__cpuid_count(7, 0).ebx
        } else {
            0
        };
        let structured1 = if max >= 7 && core::arch::x86_64::__cpuid_count(7, 0).eax >= 1 {
            core::arch::x86_64::__cpuid_count(7, 1).eax
        } else {
            0
        };
        let extended = core::arch::x86_64::__cpuid(0x8000_0001);
        let mut profile = Self::select(
            capabilities,
            [basic.ecx, structured, extended.ecx, extended.edx],
        );
        if api.xsave.is_some() {
            let mut platform = 0u64;
            written = 0;
            // SAFETY: exact initialized public capability buffers. Older WHP
            // implementations may omit either optional XSAVE capability.
            let available = unsafe {
                api.capability(
                    WHvCapabilityCodeFeatures,
                    (&raw mut platform).cast(),
                    8,
                    &mut written,
                )
            } >= 0
                && written == 8
                && platform & 4 != 0;
            if available {
                let mut xsave = 0u64;
                written = 0;
                if unsafe {
                    api.capability(
                        WHvCapabilityCodeProcessorXsaveFeatures,
                        (&raw mut xsave).cast(),
                        8,
                        &mut written,
                    )
                } >= 0
                    && written == 8
                {
                    profile.enable_avx(capabilities, xsave, basic.ecx, structured, structured1);
                }
            }
        }
        Ok(profile)
    }
}
pub(super) fn profile() -> Result<&'static Profile> {
    static PROFILE: OnceLock<std::result::Result<Profile, String>> = OnceLock::new();
    PROFILE
        .get_or_init(|| Profile::load().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| Error(e.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_cpuid_reports_the_selected_profile_and_rdtscp_follows_runtime_slots() {
        let profile = profile().unwrap();
        let mut machine = Machine::new().unwrap();
        // CPUID; save EAX/EBX/ECX/EDX before SYSCALL changes RCX/R11.
        let code = [
            0x0f, 0xa2, 0x41, 0x89, 0xc4, 0x41, 0x89, 0xda, 0x41, 0x89, 0xc8, 0x41, 0x89, 0xd1,
            0xb8, 39, 0, 0, 0, 0x0f, 0x05,
        ];
        machine.map_page(0x400000, &code, Permissions::RX).unwrap();
        let mut query = |leaf| {
            let mut state = X86_64UserState::for_exec(0x400000, 0x701000);
            state.regs.rax = leaf;
            machine.restore_user(&state).unwrap();
            assert!(matches!(machine.run().unwrap(), Exit::Syscall));
            let state = machine.checkpoint_user().unwrap();
            [
                state.regs.r12 as u32,
                state.regs.r10 as u32,
                state.regs.r8 as u32,
                state.regs.r9 as u32,
            ]
        };
        let basic = query(1);
        assert_eq!(basic[2], profile.basic);
        let structured = query(7);
        assert_eq!(structured[0], u32::from(profile.structured1 != 0));
        assert_eq!(structured[1], profile.structured);
        let extended = query(0x8000_0001);
        assert_eq!(extended[2], profile.extended);
        assert_eq!(extended[3] & (1 << 27), profile.rdtscp);
        assert_eq!(
            query(0x0d),
            if profile.avx {
                [7, 832, 832, 0]
            } else {
                [0; 4]
            }
        );
        assert_eq!(query(0)[0], 0x16);
        assert_eq!(query(0x8000_0000)[0], 0x8000_0004);
        let brand: Vec<u8> = (0x8000_0002..=0x8000_0004)
            .flat_map(|leaf| query(leaf).into_iter().flat_map(u32::to_le_bytes))
            .collect();
        assert!(brand.iter().any(|&b| b != 0));
        println!(
            "WHPX_NATIVE_ISA {} brand={}",
            profile.names,
            String::from_utf8_lossy(&brand)
        );
        let mut state = X86_64UserState::for_exec(0x400000, 0x701000);
        state.regs.rax = 7;
        state.regs.rcx = 1;
        machine.restore_user(&state).unwrap();
        assert!(matches!(machine.run().unwrap(), Exit::Syscall));
        let state = machine.checkpoint_user().unwrap();
        assert_eq!(
            [state.regs.r12, state.regs.r10, state.regs.r8, state.regs.r9],
            [u64::from(profile.structured1), 0, 0, 0]
        );
        for (slot, count) in [(0, 1), (0, 20), (19, 20)] {
            machine.set_topology(slot, count).unwrap();
            for (leaf, subleaf, expected) in [
                (0x0b, 0, [0, 1, 0x100, slot]),
                (
                    0x0b,
                    1,
                    [u32::BITS - (count - 1).leading_zeros(), count, 0x201, slot],
                ),
                (0x0b, 2, [0, 0, 2, slot]),
            ] {
                let mut state = X86_64UserState::for_exec(0x400000, 0x701000);
                state.regs.rax = leaf;
                state.regs.rcx = subleaf;
                machine.restore_user(&state).unwrap();
                assert!(matches!(machine.run().unwrap(), Exit::Syscall));
                let state = machine.checkpoint_user().unwrap();
                assert_eq!(
                    [
                        state.regs.r12 as u32,
                        state.regs.r10 as u32,
                        state.regs.r8 as u32,
                        state.regs.r9 as u32
                    ],
                    expected
                );
            }
        }
        for subleaf in 0..32 {
            let mut state = X86_64UserState::for_exec(0x400000, 0x701000);
            state.regs.rax = 4;
            state.regs.rcx = subleaf;
            machine.restore_user(&state).unwrap();
            assert!(matches!(machine.run().unwrap(), Exit::Syscall));
            let state = machine.checkpoint_user().unwrap();
            let eax = state.regs.r12 as u32;
            if eax & 31 == 0 {
                assert_eq!(
                    [state.regs.r12, state.regs.r10, state.regs.r8, state.regs.r9],
                    [0; 4]
                );
                break;
            }
            assert_eq!((eax >> 26) + 1, 20);
            assert_eq!(
                ((eax >> 14) & 4095) + 1,
                if (eax >> 5) & 7 >= 3 { 20 } else { 1 }
            );
        }
        if profile.rdtscp != 0 {
            let code = [
                0x0f, 0x01, 0xf9, 0x41, 0x89, 0xc8, 0xb8, 39, 0, 0, 0, 0x0f, 0x05,
            ];
            machine.map_page(0x401000, &code, Permissions::RX).unwrap();
            for slot in 0..20 {
                machine.set_processor(slot).unwrap();
                machine
                    .restore_user(&X86_64UserState::for_exec(0x401000, 0x701000))
                    .unwrap();
                assert!(matches!(machine.run().unwrap(), Exit::Syscall));
                assert_eq!(machine.checkpoint_user().unwrap().regs.r8, u64::from(slot));
            }
        }
    }
    #[test]
    fn avx_profile_requires_full_state_support_and_individual_optional_capabilities() {
        let mut profile = Profile::select(0, [0; 4]);
        profile.enable_avx(u64::MAX, 1, u32::MAX, u32::MAX, u32::MAX);
        assert!(!profile.avx);
        profile.enable_avx(0, 5, (1 << 26) | (1 << 28), 0, 0);
        assert!(profile.avx);
        assert_eq!(profile.basic, (1 << 26) | (1 << 27) | (1 << 28));
        assert_eq!(profile.structured, 0);
        profile.enable_avx(1 << 20, 0x1d, u32::MAX, u32::MAX, 0);
        assert_ne!(profile.basic & (1 << 12), 0);
        assert_ne!(profile.basic & (1 << 29), 0);
        assert_eq!(profile.structured, 1 << 5);
    }
    #[test]
    fn vnni_requires_existing_ymm_host_bit_and_public_whp_capability() {
        for (xsave, host, basic, expected) in [
            (0x1d, 16, u32::MAX, false),
            (0x1d | (1 << 30), 0, u32::MAX, false),
            (0x1d | (1 << 30), 16, 0, false),
            (0x1d | (1 << 30), 16, u32::MAX, true),
        ] {
            let mut profile = Profile::select(0, [0; 4]);
            profile.enable_avx(u64::MAX, xsave, basic, u32::MAX, host);
            assert_eq!(profile.structured1, if expected { 16 } else { 0 });
            assert_eq!(
                profile.names.split_whitespace().any(|s| s == "avx_vnni"),
                expected
            );
        }
    }
    #[test]
    fn optional_profile_requires_both_host_and_whp_and_never_advertises_xstate() {
        let absent = Profile::select(0, [u32::MAX; 4]);
        assert_eq!(
            [
                absent.basic,
                absent.structured,
                absent.extended,
                absent.rdtscp
            ],
            [0; 4]
        );
        assert_eq!(absent.names, BASELINE_NAMES);
        let absent = Profile::select(u64::MAX, [0; 4]);
        assert_eq!(absent.names, BASELINE_NAMES);
        let selected = Profile::select((1 << 16) | (1 << 25), [u32::MAX; 4]);
        assert_eq!(selected.basic, 1 << 25);
        assert_eq!(selected.structured, 1 << 3);
        assert_eq!(selected.names, format!("{BASELINE_NAMES} aes bmi1"));
        let all = Profile::select(u64::MAX, [u32::MAX; 4]);
        assert_eq!(
            all.basic & ((1 << 12) | (0xf << 26)),
            0,
            "no FMA/XSAVE/AVX/F16C"
        );
        assert_eq!(all.structured & (1 << 5), 0, "no AVX2");
        assert!(!all.names.contains("avx"));
    }
}
