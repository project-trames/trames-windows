// SPDX-License-Identifier: GPL-3.0-or-later
//! Calibrate the partition TSC domain through one cold, public RDTSC exit.
//! No intercept, sampler, or extra vCPU remains in ordinary guest execution.
use super::*;

pub(super) struct Domain {
    tsc: u64,
    reference: u64,
    frequency: u64,
    power: &'static super::power::Power,
}
impl Domain {
    pub fn calibrate(partition: &Arc<Partition>) -> Result<Self> {
        let frequency = Self::property(partition, WHvPartitionPropertyCodeProcessorClockFrequency)?;
        if frequency == 0 || frequency > u64::MAX / 1_000_000_000 {
            return Err(Error("invalid WHPX TSC frequency".into()));
        }
        let cpu = Processor::new(partition)?;
        // The partition has not been published; this sole bootstrap owns slot 0.
        assert_eq!(cpu.id, 0);
        cpu.ram.put(0x1000, &[0x0f, 0x31]); // RDTSC, intercepted only during setup
        let names = [
            WHvX64RegisterCs,
            WHvX64RegisterCr0,
            WHvX64RegisterRip,
            WHvX64RegisterRflags,
        ];
        let values = [
            WHV_REGISTER_VALUE {
                Segment: WHV_X64_SEGMENT_REGISTER {
                    Base: 0,
                    Limit: 0xffff,
                    Selector: 0,
                    Anonymous: WHV_X64_SEGMENT_REGISTER_0 { Attributes: 0x9b },
                },
            },
            WHV_REGISTER_VALUE { Reg64: 0x10 },
            WHV_REGISTER_VALUE { Reg64: 0x1000 },
            WHV_REGISTER_VALUE { Reg64: 2 },
        ];
        check(
            unsafe {
                partition.api.set(
                    partition.handle,
                    cpu.id,
                    names.as_ptr(),
                    names.len() as u32,
                    values.as_ptr(),
                )
            },
            "WHvSetVirtualProcessorRegisters(clock bootstrap)",
        )?;
        let mut exit = WHV_RUN_VP_EXIT_CONTEXT::default();
        check(
            unsafe {
                partition.api.run(
                    partition.handle,
                    cpu.id,
                    (&raw mut exit).cast(),
                    size_of::<WHV_RUN_VP_EXIT_CONTEXT>() as u32,
                )
            },
            "WHvRunVirtualProcessor(clock bootstrap)",
        )?;
        if exit.ExitReason != WHvRunVpExitReasonX64Rdtsc {
            return Err(Error(format!(
                "unexpected clock bootstrap exit {:#x}",
                exit.ExitReason
            )));
        }
        let sample = unsafe { exit.Anonymous.ReadTsc };
        if sample.VirtualOffset != 0 {
            return Err(Error("nonzero initial WHPX TSC virtual offset".into()));
        }
        // These values share one native exit timestamp. A separate before/after
        // reference query cannot establish this epoch, especially on first run.
        Ok(Self {
            power: super::power::Power::shared()?,
            tsc: sample.Tsc,
            reference: sample.ReferenceTime,
            frequency,
        })
    }
    fn property(partition: &Partition, code: WHV_PARTITION_PROPERTY_CODE) -> Result<u64> {
        let mut value = 0u64;
        let mut written = 0;
        check(
            unsafe {
                partition.api.get_property(
                    partition.handle,
                    code,
                    (&raw mut value).cast(),
                    8,
                    &mut written,
                )
            },
            "WHvGetPartitionProperty(clock)",
        )?;
        if written != 8 {
            return Err(Error("invalid WHPX clock property size".into()));
        }
        Ok(value)
    }
    pub fn sample(&self, partition: &Partition) -> Option<trames_engine::ClockSample> {
        if self.power.suspended() {
            return None;
        }
        let reference = Self::property(partition, WHvPartitionPropertyCodeReferenceTime).ok()?;
        let delta = i128::from(reference) - i128::from(self.reference);
        let ticks = i128::from(self.tsc) + delta * i128::from(self.frequency) / 10_000_000;
        Some(trames_engine::ClockSample {
            ticks: ticks.try_into().ok()?,
            frequency: self.frequency,
            // This counter alone cannot age a snapshot across host suspend.
            // Native power notifications invalidate/rebase the shared clock;
            // wall time still comes from Runtime's original host sample.
            includes_suspend: false,
        })
    }
}
