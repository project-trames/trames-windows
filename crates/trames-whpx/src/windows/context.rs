// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use trames_execution::{X86_64AvxState, X86_64FpState};
use trames_x86_64::checkpoint;

/// Values observed on this stopped processor. No task or guest-byte ownership;
/// execution and explicit register writes withdraw the observation.
pub(super) struct LoadedContext {
    fp: X86_64FpState,
    avx: Option<trames_execution::X86_64AvxState>,
    fs: (u16, u64),
    gs: (u16, u64),
    cr2: u64,
}

pub(super) fn require_profile() -> Result<()> {
    let basic = core::arch::x86_64::__cpuid(1);
    let extended = core::arch::x86_64::__cpuid(0x8000_0001);
    if basic.edx & 0x0780_8171 != 0x0780_8171 || extended.edx & 0x2010_0800 != 0x2010_0800 {
        return Err(Error(
            "host lacks Runtime's baseline x87/SSE2/long-mode/NX/SYSCALL profile".into(),
        ));
    }
    let mut fp = X86_64FpState::default();
    // SAFETY: aligned initialized 512-byte local; FXSAVE changes no host state.
    unsafe {
        core::arch::asm!("fxsave64 [{}]", in(reg) fp.0.as_mut_ptr(), options(nostack, preserves_flags))
    };
    let mask = u32::from_le_bytes(fp.0[28..32].try_into().unwrap());
    if mask & X86_64FpState::MXCSR_MASK != X86_64FpState::MXCSR_MASK {
        return Err(Error(
            "host MXCSR mask lacks the Runtime SSE2/DAZ profile".into(),
        ));
    }
    features::profile()?;
    Ok(())
}
pub(super) fn cpuid(
    leaf: u32,
    subleaf: u32,
    whp: [u32; 4],
    processor: u32,
    count: u32,
) -> Result<[u32; 4]> {
    let profile = features::profile()?;
    let mut r = core::arch::x86_64::__cpuid_count(leaf, subleaf);
    match leaf {
        0 => r.eax = 0x16,
        1 => {
            r.ecx &= whp[2] & profile.basic;
            r.edx &= whp[3] & 0x0780_8171;
            r.ebx = (count.min(255) << 16) | (8 << 8) | ((processor & 255) << 24);
            if count > 1 {
                r.edx |= 1 << 28;
            } // multiple logical CPUs per package
        }
        4 => {
            if core::arch::x86_64::__cpuid(0).eax < 4 || subleaf >= 32 {
                return Ok([0; 4]);
            }
            if r.eax & 31 == 0 {
                return Ok([0; 4]);
            }
            // Guest cores have private L1/L2 and share one last-level cache.
            // Counts follow Runtime slots, never the physical host's APIC gaps.
            let shared = if (r.eax >> 5) & 7 >= 3 { count } else { 1 };
            r.eax = (r.eax & 0x3fff) | ((shared - 1).min(4095) << 14) | ((count - 1).min(63) << 26);
            r.edx &= 7;
        }
        7 if subleaf == 0 => {
            return Ok([
                u32::from(profile.structured1 != 0),
                r.ebx & whp[1] & profile.structured,
                0,
                0,
            ])
        }
        7 if subleaf == 1 => return Ok([r.eax & whp[0] & profile.structured1, 0, 0, 0]),
        0x0d if profile.avx => {
            return Ok(match subleaf {
                0 => [7, 832, 832, 0],
                2 => [256, 576, 0, 0],
                _ => [0; 4],
            })
        }
        0x0b => {
            return Ok(match subleaf {
                0 => [0, 1, 0x100, processor],
                1 => [
                    u32::BITS - (count - 1).leading_zeros(),
                    count,
                    0x201,
                    processor,
                ],
                _ => [0, 0, subleaf, processor],
            })
        }
        0x16 if core::arch::x86_64::__cpuid(0).eax >= 0x16 => {
            // Hardware base/max/bus MHz are identification data, not a claim
            // about the guest's instantaneous turbo rate or instruction speed.
            r.eax &= 0xffff;
            r.ebx &= 0xffff;
            r.ecx &= 0xffff;
            r.edx = 0;
        }
        0x8000_0000 => r.eax = 0x8000_0004,
        0x8000_0001 => {
            r.eax = 0;
            r.ebx = 0;
            r.ecx &= whp[2] & profile.extended;
            r.edx &= whp[3] & (0x2010_0800 | profile.rdtscp);
        }
        0x8000_0002..=0x8000_0004 => {}
        _ => return Ok([0; 4]),
    }
    Ok([r.eax, r.ebx, r.ecx, r.edx])
}

fn segment(selector: u16, base: u64, attributes: u16, limit: u32) -> WHV_REGISTER_VALUE {
    WHV_REGISTER_VALUE {
        Segment: WHV_X64_SEGMENT_REGISTER {
            Base: base,
            Limit: limit,
            Selector: selector,
            Anonymous: WHV_X64_SEGMENT_REGISTER_0 {
                Attributes: attributes,
            },
        },
    }
}
pub(super) fn install_descriptors(ram: &Ram) {
    let tss = monitor::VIRTUAL_BASE + 0x6000;
    let descriptor = 103 | ((tss & 0x00ff_ffff) << 16) | (0x8b << 40) | ((tss >> 24 & 0xff) << 56);
    for (i, value) in [
        0,
        0x00af_9b00_0000_ffff,
        0x00cf_9300_0000_ffff,
        0,
        0,
        0x00cf_f300_0000_ffff,
        0x00af_fb00_0000_ffff,
        descriptor,
        tss >> 32,
        0xf300_0000_0000, // DPL3 data descriptor; limit is the Runtime slot ID.
    ]
    .into_iter()
    .enumerate()
    {
        ram.put(0x5000 + i * 8, &value.to_le_bytes());
    }
    ram.put(0x6004, &monitor::STACK_TOP.to_le_bytes());
    ram.put(0x6024, &monitor::IST_TOP.to_le_bytes());
    ram.put(0x6066, &104u16.to_le_bytes());
    for vector in 0..256 {
        let target = monitor::VIRTUAL_BASE
            + if vector < 32 {
                0x500 + vector as u64 * 16
            } else {
                monitor::INTERNAL_OFFSET
            };
        let mut gate = [0; 16];
        gate[..2].copy_from_slice(&(target as u16).to_le_bytes());
        gate[2..4].copy_from_slice(&8u16.to_le_bytes());
        gate[4] = u8::from(matches!(vector, 2 | 8 | 18));
        gate[5] = if matches!(vector, 3 | 4) { 0xee } else { 0x8e };
        gate[6..8].copy_from_slice(&((target >> 16) as u16).to_le_bytes());
        gate[8..12].copy_from_slice(&((target >> 32) as u32).to_le_bytes());
        ram.put(0x7000 + vector * 16, &gate);
    }
}
fn vector_bytes(value: WHV_REGISTER_VALUE, output: &mut [u8]) {
    // SAFETY: WHvGetVirtualProcessorRegisters filled this 128-bit register.
    for (word, bytes) in unsafe { value.Reg128.Dword }
        .into_iter()
        .zip(output.as_chunks_mut::<4>().0.iter_mut())
    {
        bytes.copy_from_slice(&word.to_le_bytes());
    }
}
fn fp_names() -> [WHV_REGISTER_NAME; 26] {
    std::array::from_fn(|i| match i {
        0..16 => WHvX64RegisterXmm0 + i as i32,
        16..24 => WHvX64RegisterFpMmx0 + (i - 16) as i32,
        24 => WHvX64RegisterFpControlStatus,
        _ => WHvX64RegisterXmmControlStatus,
    })
}

impl Machine {
    pub(super) fn configure(&mut self) -> Result<()> {
        let names = [
            WHvX64RegisterCs,
            WHvX64RegisterSs,
            WHvX64RegisterDs,
            WHvX64RegisterEs,
            WHvX64RegisterTr,
            WHvX64RegisterLdtr,
            WHvX64RegisterGdtr,
            WHvX64RegisterIdtr,
            WHvX64RegisterCr0,
            WHvX64RegisterCr3,
            WHvX64RegisterCr4,
            WHvX64RegisterEfer,
            WHvX64RegisterStar,
            WHvX64RegisterLstar,
            WHvX64RegisterSfmask,
            WHvX64RegisterRip,
            WHvX64RegisterRsp,
            WHvX64RegisterRflags,
            WHvX64RegisterDr6,
            WHvX64RegisterDr7,
        ];
        let values = [
            segment(8, 0, 0xa09b, u32::MAX),
            segment(16, 0, 0xc093, u32::MAX),
            segment(16, 0, 0xc093, u32::MAX),
            segment(16, 0, 0xc093, u32::MAX),
            segment(0x38, monitor::VIRTUAL_BASE + 0x6000, 0x008b, 103),
            segment(0, 0, 0, 0),
            WHV_REGISTER_VALUE {
                Table: WHV_X64_TABLE_REGISTER {
                    Base: monitor::VIRTUAL_BASE + 0x5000,
                    Limit: 79,
                    ..Default::default()
                },
            },
            WHV_REGISTER_VALUE {
                Table: WHV_X64_TABLE_REGISTER {
                    Base: monitor::VIRTUAL_BASE + 0x7000,
                    Limit: 4095,
                    ..Default::default()
                },
            },
            WHV_REGISTER_VALUE { Reg64: 0x8001_0033 },
            WHV_REGISTER_VALUE {
                Reg64: self.tables.root_address(),
            },
            WHV_REGISTER_VALUE {
                Reg64: 0x620
                    | if features::profile()?.avx { 1 << 18 } else { 0 }
                    | if features::profile()?.structured & 1 != 0 {
                        1 << 16
                    } else {
                        0
                    },
            },
            WHV_REGISTER_VALUE { Reg64: 0xd01 },
            WHV_REGISTER_VALUE {
                Reg64: (0x23 << 48) | (8 << 32),
            },
            WHV_REGISTER_VALUE {
                Reg64: monitor::VIRTUAL_BASE + monitor::SYSCALL_OFFSET,
            },
            WHV_REGISTER_VALUE { Reg64: 0x40700 },
            WHV_REGISTER_VALUE { Reg64: RESUME },
            WHV_REGISTER_VALUE {
                Reg64: monitor::STACK_TOP,
            },
            WHV_REGISTER_VALUE { Reg64: 2 },
            WHV_REGISTER_VALUE { Reg64: 0xffff_0ff0 },
            WHV_REGISTER_VALUE { Reg64: 0x400 },
        ];
        self.set(&names, &values)?;
        if features::profile()?.avx {
            self.set64(WHvX64RegisterXCr0, 7)?;
            self.xsave = Some(std::cell::RefCell::new(super::xsave::Buffer::new(
                &self.partition,
                self.cpu.id,
            )?));
        }
        let control = monitor::CONTEXT_ENABLED
            | if self.xsave.is_some() {
                monitor::CONTEXT_XSAVE
            } else {
                0
            }
            | if features::profile()?.structured & 1 != 0 {
                monitor::CONTEXT_FSGSBASE
            } else {
                0
            };
        self.context_word(monitor::CONTEXT_CONTROL_OFFSET, control);
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn set_processor(&self, processor: u32) -> Result<()> {
        self.set_topology(processor, 1)
    }
    pub(super) fn set_topology(&self, processor: u32, count: u32) -> Result<()> {
        self.mutable_checkpoint()?;
        assert!(processor < 4096 && (1..=4096).contains(&count));
        if self.processor.get() != Some((processor, count)) {
            self.cpu.ram.put(
                0x5048,
                &(0xf300_0000_0000u64 | u64::from(processor)).to_le_bytes(),
            );
            if features::profile()?.rdtscp != 0 {
                self.set64(WHvX64RegisterTscAux, processor.into())?;
            }
            self.processor.set(Some((processor, count)));
        }
        Ok(())
    }
    pub fn restore_user(&mut self, state: &X86_64UserState) -> Result<()> {
        let _measurement = super::profile::enter("restore");
        self.mutable_checkpoint()?;
        if !checkpoint::restorable(state) {
            return Err(Error(
                "user context is outside Runtime's LP64 profile".into(),
            ));
        }
        self.settled()?;
        let mut fp = state.fp.clone();
        fp.sanitize();
        let avx = if self.xsave.is_some() {
            Some(state.avx.clone().unwrap_or_default())
        } else {
            if state.avx.is_some() {
                return Err(Error("AVX state requires the enabled XSAVE profile".into()));
            }
            None
        };
        let fs_key = (state.fs_selector, state.fs_base);
        let gs_key = (state.gs_selector, state.gs_base);
        let mut names = Vec::with_capacity(8);
        let mut values = Vec::with_capacity(8);
        // Retain unacknowledged restore commands if a cancellation stopped in
        // the monitor. Each bit is cleared only after its architectural write.
        let mut control = self
            .cpu
            .ram
            .word(MAILBOX + monitor::CONTEXT_CONTROL_OFFSET as usize);
        {
            let loaded = self.loaded_context.borrow();
            if loaded
                .as_ref()
                .is_none_or(|old| old.fp != fp || old.avx != avx)
            {
                self.put_context_fp(&fp, avx.as_ref());
                control |= monitor::CONTEXT_RESTORE_FP;
            }
            if loaded
                .as_ref()
                .is_none_or(|old| old.fs != fs_key || old.gs != gs_key)
            {
                self.context_word(monitor::FS_BASE_OFFSET, state.fs_base);
                self.context_word(monitor::GS_BASE_OFFSET, state.gs_base);
                control |= monitor::CONTEXT_RESTORE_TLS;
            }
            // Selector changes are cold; the normal zero-selector TLS base
            // update is entirely performed by the monitor.
            for (name, key, old, offset) in [
                (
                    WHvX64RegisterFs,
                    fs_key,
                    loaded.as_ref().map(|old| old.fs.0),
                    monitor::FS_SELECTOR_OFFSET,
                ),
                (
                    WHvX64RegisterGs,
                    gs_key,
                    loaded.as_ref().map(|old| old.gs.0),
                    monitor::GS_SELECTOR_OFFSET,
                ),
            ] {
                if old != Some(key.0) {
                    names.push(name);
                    values.push(segment(key.0, key.1, 0xc0f3, u32::MAX));
                }
                self.context_word(offset, key.0.into());
            }
            if loaded
                .as_ref()
                .is_none_or(|old| old.cr2 != state.fault_address)
            {
                names.push(WHvX64RegisterCr2);
                values.push(WHV_REGISTER_VALUE {
                    Reg64: state.fault_address,
                });
            }
        }
        self.context_word(monitor::CONTEXT_CONTROL_OFFSET, control);
        self.put_user_mailbox(state);
        if !self.kernel_ready.get() {
            names.extend([
                WHvX64RegisterCs,
                WHvX64RegisterSs,
                WHvX64RegisterRsp,
                WHvX64RegisterRflags,
            ]);
            values.extend([
                segment(8, 0, 0xa09b, u32::MAX),
                segment(16, 0, 0xc093, u32::MAX),
                WHV_REGISTER_VALUE {
                    Reg64: monitor::STACK_TOP,
                },
                WHV_REGISTER_VALUE { Reg64: 2 },
            ]);
        }
        names.push(WHvX64RegisterRip);
        values.push(WHV_REGISTER_VALUE { Reg64: RESUME });
        self.set(&names, &values)?;
        self.context_word(monitor::CONTEXT_SAVED_OFFSET, 1);
        self.loaded_context.replace(Some(LoadedContext {
            fp,
            avx,
            fs: fs_key,
            gs: gs_key,
            cr2: state.fault_address,
        }));
        self.kernel_ready.set(true);
        self.pending_io = None;
        self.mailbox_exception = false;
        Ok(())
    }

    fn put_user_mailbox(&self, state: &X86_64UserState) {
        // SAFETY: repr(C) register struct is 18 initialized u64s, no padding.
        let bytes = unsafe {
            std::slice::from_raw_parts((&raw const state.regs).cast(), size_of::<X86_64Registers>())
        };
        self.cpu.ram.put(MAILBOX, bytes);
        for (at, value) in [
            (0x90, state.cs as u64),
            (0x98, state.ss as u64),
            (0xa0, state.error_code),
            (0xa8, state.regs.rip),
            (0xb0, state.fault_address),
            (0xb8, state.trap),
            (0xc8, state.orig_rax),
        ] {
            self.cpu.ram.put(MAILBOX + at, &value.to_le_bytes());
        }
    }
    fn context_word(&self, offset: u64, value: u64) {
        self.cpu
            .ram
            .put(MAILBOX + offset as usize, &value.to_le_bytes());
    }
    fn put_context_fp(&self, fp: &X86_64FpState, avx: Option<&X86_64AvxState>) {
        if let Some(avx) = avx {
            self.cpu
                .ram
                .put(MAILBOX + monitor::XSAVE_OFFSET as usize, &avx.to_xsave(fp));
        } else {
            self.cpu
                .ram
                .put(MAILBOX + monitor::XSAVE_OFFSET as usize, &fp.0);
        }
    }
    fn checkpoint_mailbox(&self) -> Result<X86_64UserState> {
        let _measurement = super::profile::enter("checkpoint_mailbox");
        self.settled()?;
        let mut state = X86_64UserState::default();
        // SAFETY: initialized repr(C) GPR bank; no borrowed guest RAM.
        let output = unsafe {
            std::slice::from_raw_parts_mut(
                (&raw mut state.regs).cast(),
                size_of::<X86_64Registers>(),
            )
        };
        self.cpu.ram.copy(MAILBOX, output);
        if self.xsave.is_some() {
            let mut bytes = [0; X86_64AvxState::XSAVE_SIZE];
            self.cpu
                .ram
                .copy(MAILBOX + monitor::XSAVE_OFFSET as usize, &mut bytes);
            let (fp, avx) = X86_64AvxState::from_xsave(&bytes, 7)
                .ok_or_else(|| Error("invalid monitor XSAVE components".into()))?;
            state.fp = fp;
            state.avx = Some(avx);
        } else {
            self.cpu
                .ram
                .copy(MAILBOX + monitor::XSAVE_OFFSET as usize, &mut state.fp.0);
            state.fp.sanitize();
        }
        state.fs_base = self
            .cpu
            .ram
            .word(MAILBOX + monitor::FS_BASE_OFFSET as usize);
        state.gs_base = self
            .cpu
            .ram
            .word(MAILBOX + monitor::GS_BASE_OFFSET as usize);
        state.fs_selector =
            self.cpu
                .ram
                .word(MAILBOX + monitor::FS_SELECTOR_OFFSET as usize) as u16;
        state.gs_selector =
            self.cpu
                .ram
                .word(MAILBOX + monitor::GS_SELECTOR_OFFSET as usize) as u16;
        state.cs = 0x33;
        state.ss = 0x2b;
        state.orig_rax = self.cpu.ram.word(MAILBOX + 0xc8);
        if self.mailbox_exception {
            state.trap = self.cpu.ram.word(MAILBOX + 0xb8);
            state.error_code = self.cpu.ram.word(MAILBOX + 0xa0);
        }
        state.fault_address = self.cpu.ram.word(MAILBOX + 0xb0);
        self.remember_context(&state);
        Ok(state)
    }
    fn remember_context(&self, state: &X86_64UserState) {
        self.loaded_context.replace(Some(LoadedContext {
            fp: state.fp.clone(),
            avx: state.avx.clone(),
            fs: (state.fs_selector, state.fs_base),
            gs: (state.gs_selector, state.gs_base),
            cr2: state.fault_address,
        }));
    }

    pub(super) fn settled(&self) -> Result<()> {
        // A complete snapshot already validated this stopped processor. No
        // guest/hardware event can appear until run(), and event-register sets
        // explicitly withdraw this proof. Cancellation alone injects no event.
        if !self.settled_event_proof.get() {
            Self::require_settled(self.events()?)?;
            self.settled_event_proof.set(true);
            self.closed_event_sources.set(true);
        }
        Ok(())
    }
    fn require_settled(events: Events) -> Result<()> {
        if events.pending || events.unsupported {
            return Err(Error(
                "pending/unsupported hardware event prevents a complete user checkpoint".into(),
            ));
        }
        Ok(())
    }
    pub fn checkpoint_user(&self) -> Result<X86_64UserState> {
        self.checkpoint_at(false)
    }
    pub(super) fn checkpoint_at(&self, live_user: bool) -> Result<X86_64UserState> {
        let _measurement = super::profile::enter("checkpoint");
        if self.stop != Stop::Mailbox {
            return Err(Error(
                "checkpoint requires accepted syscall/exception OUT".into(),
            ));
        }
        if !live_user
            && self
                .cpu
                .ram
                .word(MAILBOX + monitor::CONTEXT_SAVED_OFFSET as usize)
                == 1
        {
            return self.checkpoint_mailbox();
        }
        // A stopped-vCPU snapshot proves pending-event safety and captures
        // TLS/fault state. XSAVE profiles read their complete FP category while
        // this same vCPU remains stopped. Ordinary OUT checkpoints use mailbox
        // GPRs; a live CPL3 interruption includes its 18 GPRs in this same get.
        let mut names = Vec::with_capacity(50);
        let fp_registers = if self.xsave.is_some() { 0 } else { 26 };
        if fp_registers != 0 {
            names.extend(fp_names());
        }
        names.extend([
            WHvX64RegisterFs,
            WHvX64RegisterGs,
            WHvX64RegisterCr2,
            WHvRegisterPendingInterruption,
            WHvRegisterPendingEvent,
            WHvRegisterInterruptState,
        ]);
        if live_user {
            names.extend([
                WHvX64RegisterRax,
                WHvX64RegisterRbx,
                WHvX64RegisterRcx,
                WHvX64RegisterRdx,
                WHvX64RegisterRsi,
                WHvX64RegisterRdi,
                WHvX64RegisterRbp,
                WHvX64RegisterRsp,
                WHvX64RegisterR8,
                WHvX64RegisterR9,
                WHvX64RegisterR10,
                WHvX64RegisterR11,
                WHvX64RegisterR12,
                WHvX64RegisterR13,
                WHvX64RegisterR14,
                WHvX64RegisterR15,
                WHvX64RegisterRip,
                WHvX64RegisterRflags,
            ]);
        }
        let values = self.get(&names)?;
        Self::require_settled(Self::events_from_values(
            &values[fp_registers + 3..fp_registers + 6],
        ))?;
        self.settled_event_proof.set(true);
        self.closed_event_sources.set(true);
        let mut state = X86_64UserState::default();
        // SAFETY: exclusive local plain-u64 output, no reference into guest RAM.
        let output = unsafe {
            std::slice::from_raw_parts_mut(
                (&raw mut state.regs).cast(),
                size_of::<X86_64Registers>(),
            )
        };
        self.cpu.ram.copy(MAILBOX, output);
        if let Some(buffer) = &self.xsave {
            let (fp, avx) = buffer.borrow_mut().capture(&self.partition, self.cpu.id)?;
            state.fp = fp;
            state.avx = Some(avx);
        } else {
            for i in 0..16 {
                vector_bytes(values[i], &mut state.fp.0[160 + i * 16..176 + i * 16]);
            }
            for i in 0..8 {
                vector_bytes(values[16 + i], &mut state.fp.0[32 + i * 16..48 + i * 16]);
            }
            vector_bytes(values[24], &mut state.fp.0[..16]);
            vector_bytes(values[25], &mut state.fp.0[16..32]);
            state.fp.sanitize();
        }
        // SAFETY: the SDK segment registers follow the optional legacy FP bank.
        let (fs, gs) = unsafe {
            (
                values[fp_registers].Segment,
                values[fp_registers + 1].Segment,
            )
        };
        state.fs_base = fs.Base;
        state.gs_base = gs.Base;
        state.fs_selector = fs.Selector;
        state.gs_selector = gs.Selector;
        let exception = self.mailbox_exception;
        state.cs = if exception {
            self.cpu.ram.word(MAILBOX + 0x90) as u16
        } else {
            0x33
        };
        state.ss = if exception {
            self.cpu.ram.word(MAILBOX + 0x98) as u16
        } else {
            0x2b
        };
        state.orig_rax = self.cpu.ram.word(MAILBOX + 0xc8);
        state.trap = if exception {
            self.cpu.ram.word(MAILBOX + 0xb8)
        } else {
            0
        };
        state.error_code = if exception {
            self.cpu.ram.word(MAILBOX + 0xa0)
        } else {
            0
        };
        state.fault_address = unsafe { values[fp_registers + 2].Reg64 };
        if live_user {
            let words: [u64; 18] =
                std::array::from_fn(|i| unsafe { values[fp_registers + 6 + i].Reg64 });
            // repr(C), exactly the original eighteen mailbox-order u64 fields.
            state.regs = unsafe { std::mem::transmute::<[u64; 18], X86_64Registers>(words) };
            state.orig_rax = u64::MAX;
        }
        // A cold capture may observe live state while the mailbox is stale
        // (CPL3 interruption or a shadow #PF). The next restore publishes it.
        self.loaded_context.borrow_mut().take();
        Ok(state)
    }
}
