// SPDX-License-Identifier: GPL-3.0-or-later
//! Movable amd64 task state; all host handles remain on the original worker.
use trames_engine::{CpuFault, DecodeStats, SliceOutcome};
use trames_execution::{
    X86_64Abi, X86_64Features, X86_64RegisterFile, X86_64Registers, X86_64UserState,
};
use trames_memory::{
    parallel::{Registry, View},
    Memory, MemoryError,
};
type Fault = CpuFault<X86_64Abi>;
type Outcome = SliceOutcome<X86_64Abi>;
#[derive(Default)]
pub struct Cpu {
    /// Complete outside the explicit run_scheduled_deferred worker contract.
    /// A worker must materialize before direct access to the FP/TLS fields.
    pub state: X86_64UserState,
    deferred: Option<u64>,
    processor: u32,
    processors: u32,
    #[cfg(all(windows, target_arch = "x86_64"))]
    media_calls: trames_x86_64::native::MediaCalls,
}
impl Clone for Cpu {
    fn clone(&self) -> Self {
        self.require_complete();
        Self {
            state: self.state.clone(),
            deferred: None,
            processor: self.processor,
            processors: self.processors,
            #[cfg(all(windows, target_arch = "x86_64"))]
            media_calls: self.media_calls,
        }
    }
}
impl X86_64RegisterFile for Cpu {
    #[inline(always)]
    fn general_registers(&self) -> &X86_64Registers {
        &self.state.regs
    }
    #[inline(always)]
    fn general_registers_mut(&mut self) -> &mut X86_64Registers {
        &mut self.state.regs
    }
    #[inline(always)]
    fn original_syscall(&self) -> u64 {
        self.state.orig_rax
    }
    #[inline(always)]
    fn set_original_syscall(&mut self, number: u64) {
        self.state.orig_rax = number;
    }
}
#[derive(Default)]
pub struct Engine {
    #[cfg(all(windows, target_arch = "x86_64"))]
    executor: Option<super::engine::Executor>,
    registry: Registry,
}
impl Engine {
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn prepare(&mut self) -> Result<&mut super::engine::Executor, Fault> {
        if self.executor.is_none() {
            self.executor =
                Some(super::engine::Executor::new().map_err(|e| Fault::Host(e.to_string()))?);
        }
        Ok(self.executor.as_mut().unwrap())
    }
    pub fn mapped_bytes(&self) -> usize {
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            self.executor.as_ref().map_or(0, |e| e.mapped_bytes())
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            0
        }
    }
    pub fn ram_slots(&self) -> usize {
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            self.executor.as_ref().map_or(0, |e| e.slot_count())
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            0
        }
    }
}
impl Cpu {
    fn require_complete(&self) {
        assert!(
            self.deferred.is_none(),
            "materialize worker CPU before whole-state access or migration"
        );
    }
    fn parallel(
        &mut self,
        engine: &mut Engine,
        memory: &mut View,
        quantum: std::time::Duration,
    ) -> Outcome {
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            match engine.prepare() {
                Ok(executor) => {
                    if let Err(error) = executor
                        .require_deferred_owner(self.deferred)
                        .and_then(|()| executor.materialize(&mut self.state))
                    {
                        return Outcome::Fault(Fault::Host(error.to_string()));
                    }
                    self.deferred = None;
                    if let Err(error) =
                        executor.set_processor(self.processor, self.processors.max(1))
                    {
                        return Outcome::Fault(Fault::Host(error.to_string()));
                    }
                    executor.run_with_media(&mut self.state, memory, quantum, self.media_calls)
                }
                Err(error) => Outcome::Fault(error),
            }
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            let _ = (engine, memory, quantum);
            Outcome::Fault(Fault::Host("amd64 WHPX requires Windows/amd64".into()))
        }
    }
    fn coordinated(
        &mut self,
        engine: &mut Engine,
        memory: &mut Memory,
        registry: &mut Registry,
        quantum: std::time::Duration,
    ) -> Outcome {
        if let Err(error) =
            <Self as trames_engine::Cpu<X86_64Abi>>::materialize_execution_state(self, engine)
        {
            return Outcome::Fault(error);
        }
        if let Err(error) =
            <Self as trames_engine::Cpu<X86_64Abi>>::prepare_hardware_memory(memory, registry)
        {
            return Outcome::Fault(Fault::Memory {
                pc: self.state.regs.rip,
                error,
            });
        }
        let Some(mut view) = memory.parallel_view(registry) else {
            return Outcome::Fault(Fault::Host("Runtime rejected amd64 hardware memory".into()));
        };
        view.enable_hardware();
        let outcome = self.parallel(engine, &mut view, quantum);
        drop(view);
        if let Err(error) = memory.commit_parallel() {
            return Outcome::Fault(Fault::Memory {
                pc: self.state.regs.rip,
                error,
            });
        }
        outcome
    }
}
impl trames_engine::Cpu<X86_64Abi> for Cpu {
    type Engine = Engine;
    const NATIVE_POINTER_IMPORTS: bool = true;
    const VDSO_GETCPU_LSL: bool = true;
    const CLOCK_SAMPLE_MAX_DURATION: std::time::Duration = std::time::Duration::from_micros(10);
    fn set_processor(&mut self, processor: u32) {
        self.processor = processor;
    }
    fn set_processor_topology(&mut self, processor: u32, count: u32) {
        self.processor = processor;
        self.processors = count;
    }
    fn clock_sample() -> Option<trames_engine::ClockSample> {
        let partition = super::Partition::shared().ok()?;
        partition.clock.get()?.sample(&partition)
    }
    const FEATURES: X86_64Features = X86_64Features;
    const FEATURE_NAMES: &'static str = "fpu tsc msr pae cx8 cmov mmx fxsr sse sse2 syscall nx lm";
    fn feature_names() -> &'static str {
        super::features::profile().map_or(Self::FEATURE_NAMES, |p| p.names.as_str())
    }
    const EXACT_INSTRUCTIONS: bool = false;
    fn new(pc: u64, sp: u64) -> Self {
        Self {
            state: {
                let mut state = X86_64UserState::for_exec(pc, sp);
                if super::features::profile().is_ok_and(|p| p.avx) {
                    state.avx = Some(Default::default());
                }
                state
            },
            deferred: None,
            processor: 0,
            processors: 1,
            #[cfg(all(windows, target_arch = "x86_64"))]
            media_calls: Default::default(),
        }
    }
    fn sp(&self) -> u64 {
        self.state.regs.rsp
    }
    fn set_sp(&mut self, value: u64) {
        self.state.regs.rsp = value;
    }
    fn set_pc(&mut self, value: u64) {
        self.state.regs.rip = value;
    }
    fn set_tls(&mut self, value: u64) {
        self.require_complete();
        self.state.fs_base = value;
        self.state.fs_selector = 0;
    }
    fn architectural_state(&self) -> X86_64UserState {
        self.require_complete();
        self.state.clone()
    }
    fn restore_architectural_state(&mut self, state: &X86_64UserState) {
        self.require_complete();
        self.state.clone_from(state);
    }
    fn set_native_calls(&mut self, enabled: bool) {
        assert!(!enabled, "WHPX executes original amd64 instructions");
    }
    fn set_vulkan_calls(&mut self, enabled: bool) {
        #[cfg(all(windows, target_arch = "x86_64"))]
        self.media_calls.set(trames_x86_64::native::VULKAN, enabled);
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        let _ = enabled;
    }
    fn set_audio_calls(&mut self, enabled: bool) {
        #[cfg(all(windows, target_arch = "x86_64"))]
        self.media_calls.set(trames_x86_64::native::AUDIO, enabled);
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        let _ = enabled;
    }
    fn set_video_calls(&mut self, enabled: bool) {
        #[cfg(all(windows, target_arch = "x86_64"))]
        self.media_calls.set(trames_x86_64::native::VIDEO, enabled);
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        let _ = enabled;
    }
    fn set_single_step(&mut self, enabled: bool) {
        self.state.regs.rflags =
            (self.state.regs.rflags & !0x100) | if enabled { 0x100 } else { 0 };
    }
    fn clear_exclusive(&mut self) {}
    fn fault_retired(&self) -> u64 {
        0
    }
    fn decode_stats(&self) -> DecodeStats {
        DecodeStats::default()
    }
    fn execution_interrupt(
        engine: &mut Engine,
    ) -> Result<Option<std::sync::Arc<dyn trames_engine::ExecutionInterrupt>>, Fault> {
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            Ok(Some(engine.prepare()?.interrupt()))
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            let _ = engine;
            Err(Fault::Host("amd64 WHPX requires Windows/amd64".into()))
        }
    }
    fn begin_execution(
        engine: &mut Engine,
    ) -> Result<Option<std::sync::Arc<dyn trames_engine::ExecutionInterrupt>>, Fault> {
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            let executor = engine.prepare()?;
            executor
                .begin_assignment()
                .map_err(|e| Fault::Host(e.to_string()))?;
            Ok(Some(executor.interrupt()))
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            Self::execution_interrupt(engine)
        }
    }
    fn materialize_execution_state(&mut self, engine: &mut Engine) -> Result<(), Fault> {
        #[cfg(all(windows, target_arch = "x86_64"))]
        if self.deferred.is_some() {
            let executor = engine
                .executor
                .as_mut()
                .ok_or_else(|| Fault::Host("deferred CPU lost its original worker".into()))?;
            executor
                .require_deferred_owner(self.deferred)
                .and_then(|()| executor.materialize(&mut self.state))
                .map_err(|error| Fault::Host(error.to_string()))?;
            self.deferred = None;
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        let _ = engine;
        Ok(())
    }
    fn run_scheduled_deferred(
        &mut self,
        engine: &mut Engine,
        memory: &mut View,
        budget: u64,
        precise: bool,
    ) -> Outcome {
        if precise {
            return <Self as trames_engine::Cpu<X86_64Abi>>::run_parallel(
                self, engine, memory, budget,
            );
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            let executor = match engine.prepare() {
                Ok(e) => e,
                Err(error) => return Outcome::Fault(error),
            };
            if let Err(error) = executor
                .require_deferred_owner(self.deferred)
                .and_then(|()| executor.set_processor(self.processor, self.processors.max(1)))
            {
                return Outcome::Fault(Fault::Host(error.to_string()));
            }
            let outcome = executor.run_deferred(
                &mut self.state,
                memory,
                std::time::Duration::from_millis(2),
                self.media_calls,
            );
            self.deferred = executor.deferred_identity();
            outcome
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            self.parallel(engine, memory, std::time::Duration::from_millis(2))
        }
    }
    fn finish_execution(engine: &mut Engine) {
        #[cfg(all(windows, target_arch = "x86_64"))]
        if let Some(executor) = &mut engine.executor {
            executor.finish_assignment();
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        let _ = engine;
    }
    fn set_execution_deadline(engine: &mut Engine, deadline: Option<std::time::Instant>) {
        #[cfg(all(windows, target_arch = "x86_64"))]
        if let Ok(executor) = engine.prepare() {
            executor.set_deadline(deadline);
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        let _ = (engine, deadline);
    }
    fn prepare_hardware_memory(
        memory: &mut Memory,
        registry: &mut Registry,
    ) -> Result<(), MemoryError> {
        registry.use_hardware();
        memory.prepare_hardware()
    }
    fn prepare_hardware_view(view: &mut View) {
        view.enable_hardware();
    }
    fn take_hardware_wait(
        engine: &mut Engine,
    ) -> Option<std::sync::Arc<trames_memory::HardwareWait>> {
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            engine.executor.as_mut().and_then(|e| e.take_wait())
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            let _ = engine;
            None
        }
    }
    fn run(&mut self, engine: &mut Engine, memory: &mut Memory, _: u64) -> Outcome {
        let mut registry = std::mem::take(&mut engine.registry);
        let result = self.coordinated(
            engine,
            memory,
            &mut registry,
            std::time::Duration::from_millis(2),
        );
        engine.registry = registry;
        result
    }
    fn run_quiesced(
        &mut self,
        engine: &mut Engine,
        memory: &mut Memory,
        registry: &mut Registry,
        quantum: std::time::Duration,
    ) -> Option<Outcome> {
        Some(self.coordinated(engine, memory, registry, quantum))
    }
    fn run_parallel(&mut self, engine: &mut Engine, memory: &mut View, _: u64) -> Outcome {
        self.parallel(engine, memory, std::time::Duration::from_millis(2))
    }
}

#[cfg(test)]
mod tests;
