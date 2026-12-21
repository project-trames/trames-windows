// SPDX-License-Identifier: GPL-3.0-or-later
//! Original Runtime memory admission/publication, with a worker-local amd64 CPU.
use super::deadline::{Deadline, Interrupt, Timer};
use super::space::SharedSpace;
use super::{Event, Machine, Partition as Vm};
use crate::{Error, Result};
const PAGE: usize = 4096;
// Windows allocation granularity. A short uniform run uses ordinary
// 4 KiB leaves so permission changes and holes remain page precise.
const EXTENT: u64 = super::storage::EXTENT as u64;
const RANGE: u64 = trames_memory::HARDWARE_MAPPING_CHUNK_SIZE;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use trames_engine::{CpuFault, SliceOutcome};
use trames_execution::{GuestAbi, X86_64Abi, X86_64Exception, X86_64UserState};
use trames_kernel::signal::x86_64::{classify_exception, Exception};
#[cfg(test)]
use trames_memory::HardwareRange;
use trames_memory::{
    Access, CpuMemory, HardwareAdmission, HardwarePageInfo, HardwareStorage, HardwareWait,
    HardwareWriteFrame, MemoryError, Permissions, TaskMemory,
};
use trames_x86_64::checkpoint::{self, Location};
type Fault = CpuFault<X86_64Abi>;
type Outcome = SliceOutcome<X86_64Abi>;

fn allocate_leaf(
    vm: &Arc<Vm>,
    ranges: bool,
    bytes: Option<&[u8]>,
) -> std::result::Result<Arc<dyn HardwareStorage>, MemoryError> {
    if ranges {
        vm.dense_page(bytes)
    } else {
        vm.page(bytes)
    }
}

enum ExecutionMemory<'a> {
    Borrowed(&'a mut TaskMemory),
    Parkable(
        &'a mut Option<Box<TaskMemory>>,
        &'a mut dyn trames_engine::MemoryPause,
    ),
}
impl ExecutionMemory<'_> {
    fn can_extend_slice(&self) -> bool {
        match self {
            Self::Borrowed(_) => false,
            Self::Parkable(_, pause) => pause.can_extend_slice(),
        }
    }
    fn parkable(&self) -> bool {
        matches!(self, Self::Parkable(..))
    }
    fn pause(&mut self) -> bool {
        match self {
            Self::Borrowed(_) => false,
            Self::Parkable(view, pause) => pause.pause(view),
        }
    }
}
impl std::ops::Deref for ExecutionMemory<'_> {
    type Target = TaskMemory;
    fn deref(&self) -> &TaskMemory {
        match self {
            Self::Borrowed(view) => view,
            Self::Parkable(view, _) => view.as_deref().expect("active execution TaskMemory"),
        }
    }
}
impl std::ops::DerefMut for ExecutionMemory<'_> {
    fn deref_mut(&mut self) -> &mut TaskMemory {
        match self {
            Self::Borrowed(view) => view,
            Self::Parkable(view, _) => view.as_deref_mut().expect("active execution TaskMemory"),
        }
    }
}

pub(crate) struct Executor {
    machine: Machine,
    vm: Arc<Vm>,
    timer: Timer,
    interrupt: Arc<Interrupt>,
    assignment: bool,
    budget: Option<(Instant, Deadline)>,
    deadline: Option<Instant>,
    residency_end: Option<Instant>,
    current_space: Option<Arc<SharedSpace>>,
    synced_pml4_version: u64,
    tlb_lease: Option<trames_memory::TlbLease<Interrupt>>,
    acked_tlb_gen: u64,
    #[cfg(test)]
    memory_interrupt_on_entry: bool,
    #[cfg(test)]
    memory_resume_traffic: Option<(u64, u64)>,
    #[cfg(test)]
    shadow_faults: usize,
    #[cfg(test)]
    repair_delay: Option<Duration>,
    #[cfg(test)]
    write_frame_queries: usize,
    wait: Option<Arc<HardwareWait>>,
}
impl Executor {
    pub fn set_processor(&self, processor: u32, count: u32) -> Result<()> {
        self.machine.set_topology(processor, count)
    }

    pub fn new() -> Result<Self> {
        let machine = Machine::new()?;
        let vm = machine.partition.clone();
        let timer = Timer::new(machine.cancellation())?;
        let interrupt = Interrupt::new(machine.cancellation());
        Ok(Self {
            machine,
            vm,
            timer,
            interrupt,
            assignment: false,
            budget: None,
            deadline: None,
            residency_end: None,
            current_space: None,
            synced_pml4_version: 0,
            tlb_lease: None,
            acked_tlb_gen: 0,
            #[cfg(test)]
            memory_interrupt_on_entry: false,
            #[cfg(test)]
            memory_resume_traffic: None,
            #[cfg(test)]
            shadow_faults: 0,
            #[cfg(test)]
            repair_delay: None,
            #[cfg(test)]
            write_frame_queries: 0,
            wait: None,
        })
    }
    pub fn begin_assignment(&mut self) -> Result<()> {
        if self.assignment {
            return Err(Error("nested amd64 worker assignment".into()));
        }
        self.assignment = true;
        Ok(())
    }
    fn capture_complete(&mut self, location: Location) -> Result<X86_64UserState> {
        let _measurement = super::profile::enter("full_handoff");
        let state = self.machine.capture(location)?;
        Ok(state)
    }
    pub fn finish_assignment(&mut self) {
        drop(self.budget.take());
        self.assignment = false;
        self.deadline = None;
        self.residency_end = None;
    }
    pub fn interrupt(&self) -> Arc<dyn trames_execution::ExecutionInterrupt> {
        self.interrupt.clone()
    }
    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }
    pub fn take_wait(&mut self) -> Option<Arc<HardwareWait>> {
        self.wait.take()
    }
    pub fn mapped_bytes(&self) -> usize {
        self.current_space
            .as_ref()
            .map_or(0, |s| s.tables.mapped_pages() * PAGE)
    }
    pub fn slot_count(&self) -> usize {
        self.vm.slot_count()
    }
    fn host(error: impl std::fmt::Display) -> Fault {
        Fault::Host(error.to_string())
    }
    fn memory(pc: u64, error: MemoryError) -> Fault {
        match error {
            MemoryError::BackingIo(95) | MemoryError::InvalidRange => {
                Self::host(format!("amd64 memory admission: {error}"))
            }
            _ => Fault::Memory { pc, error },
        }
    }
    fn space(&self) -> &Arc<SharedSpace> {
        self.current_space.as_ref().expect("prepared hardware mm")
    }
    fn synchronize(&mut self, memory: &TaskMemory) -> std::result::Result<(), Fault> {
        let _measurement = super::profile::enter("synchronize");
        let space = memory
            .mm()
            .execution_state::<SharedSpace>()
            .ok_or_else(|| Self::host("missing prepared WHPX SharedSpace"))?;
        space.ensure_prepared(memory.mm()).map_err(Self::host)?;
        let slot = self.machine.cpu.id as usize;
        if self
            .current_space
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(old, &space))
        {
            self.machine.detach_shared().map_err(Self::host)?;
            self.tlb_lease.take();
            self.current_space.take();
            self.synced_pml4_version = 0;
            self.tlb_lease = Some(space.register(memory.mm(), slot, &self.interrupt));
            self.current_space = Some(space.clone());
            self.machine
                .sync_shared_root(&space.tables, &mut self.synced_pml4_version)
                .map_err(Self::host)?;
            // A generation published during the barrier needs another flush.
            let generation = space.tables.tlb_generation();
            self.machine.invalidate_shared().map_err(Self::host)?;
            self.acked_tlb_gen = generation;
            self.tlb_lease.as_ref().unwrap().acknowledge(generation);
        } else {
            self.machine
                .sync_shared_root(&space.tables, &mut self.synced_pml4_version)
                .map_err(Self::host)?;
            self.service_shared().map_err(Self::host)?;
        }
        Ok(())
    }
    fn service_shared(&mut self) -> Result<()> {
        let requested = self.interrupt.take_tlb();
        let Some(space) = self.current_space.as_ref() else {
            return Ok(());
        };
        space.check()?;
        let generation = space.tables.tlb_generation();
        if requested || generation != self.acked_tlb_gen {
            self.machine.invalidate_shared()?;
            self.acked_tlb_gen = generation;
            self.tlb_lease.as_ref().unwrap().acknowledge(generation);
        }
        Ok(())
    }
    fn finish_mapping(&mut self, before: u64) -> std::result::Result<(), Fault> {
        let space = self.space().clone();
        self.machine
            .sync_shared_root(&space.tables, &mut self.synced_pml4_version)
            .map_err(Self::host)?;
        let generation = space.tables.tlb_generation();
        if generation != before {
            let peers = space
                .request_peers(Some(self.machine.cpu.id as usize), generation)
                .map_err(Self::host)?;
            space
                .wait_peers(&peers, || self.service_shared())
                .map_err(Self::host)?;
            // All registered peers acknowledged or stopped behind their latched
            // TLB request. Native reentry must flush before using this root.
            unsafe {
                space.tables.reclaim_up_to(generation);
            }
        }
        self.service_shared().map_err(Self::host)
    }
    fn map_page(
        &mut self,
        memory: &mut TaskMemory,
        address: u64,
        access: Access,
        pc: u64,
    ) -> std::result::Result<(), Fault> {
        let space = self.space().clone();
        let task = memory.fault();
        let mut retried = false;
        let before = loop {
            let mut before = 0;
            let result = task.mm().with_hosted_root(|memory| {
                before = space.tables.tlb_generation();
                self.install_page(memory, &task, address, access, pc)
            });
            if let Err(Fault::Memory { error, .. }) = &result {
                if !retried {
                    // SAFETY: this stopped vCPU is registered on this mm.
                    // Every user services the shared TLB before native entry.
                    let retry = unsafe {
                        self.tlb_lease.as_ref().unwrap().retry_private_write(
                            &task,
                            error,
                            |bytes| {
                                allocate_leaf(
                                    &self.vm,
                                    task.mm().hardware_ranges_enabled(),
                                    Some(bytes),
                                )
                            },
                        )
                    }
                    .map_err(|error| Self::memory(pc, error))?;
                    if retry {
                        retried = true;
                        continue;
                    }
                }
            }
            result?;
            break before;
        };
        // Never hold the reader while waiting for another CPU's acknowledgement.
        self.finish_mapping(before)
    }
    fn install_page(
        &mut self,
        memory: &trames_memory::RootRead<'_>,
        task: &trames_memory::HardwareFault<'_>,
        address: u64,
        access: Access,
        pc: u64,
    ) -> std::result::Result<(), Fault> {
        let _measurement = super::profile::enter("admission");
        #[cfg(test)]
        {
            self.shadow_faults += 1;
        }
        let va = address & !4095;
        let space = self.space().clone();
        if self
            .machine
            .sync_shared_root(&space.tables, &mut self.synced_pml4_version)
            .map_err(Self::host)?
        {
            return Ok(());
        }
        let lock_wait = super::profile::enter("pf_table_wait");
        let mut chunk = space.tables.lock(va);
        drop(lock_wait);
        if chunk.satisfies(va, access) {
            chunk.activate_staged(va);
            super::profile::count("pf_race_hit", 1);
            drop(chunk);
            return Ok(());
        }
        let _kind = super::profile::enter(if chunk.satisfies(va, Access::Read) {
            "pf_upgrade"
        } else {
            "pf_absent"
        });
        let mut path = super::profile::enter("pf_slow");
        if path.is_some() {
            space.fault_history.observe(va);
        }
        let vm = &self.vm;
        if memory.mm().hardware_ranges_enabled() && !matches!(access, Access::Execute) {
            if let Some(range) = unsafe { memory.export_hardware_range(va, || vm.range()) }
                .map_err(|error| Self::memory(pc, error))?
            {
                if let Some(path) = &mut path {
                    path.classify("pf_range_2m");
                }
                chunk
                    .map_2m(va & !(RANGE - 1), range, || vm.control_page())
                    .map_err(Self::host)?;
                memory.mm().mark_private_writes();
                drop(chunk);
                return Ok(());
            }
            // Extend an observed sequential run in either direction. A lone
            // fault should not commit 16 pages, and the first ordinary leaf
            // already rules out re-admitting its own extent. Inspect only
            // the current locked chunk. Runtime still validates the full run.
            let base = va & !(EXTENT - 1);
            let end = base + EXTENT;
            let forward = va == base
                && !base.is_multiple_of(RANGE)
                && chunk.satisfies(base - PAGE as u64, Access::Write);
            let backward = va + PAGE as u64 == end
                && !end.is_multiple_of(RANGE)
                && chunk.satisfies(end, Access::Write);
            if forward || backward {
                // SAFETY: same root reader and private demand-zero admission
                // as the full block. On resource pressure retry just the faulting
                // page through the ordinary allocator.
                let extent = unsafe { memory.export_hardware_extent(va, EXTENT, || vm.extent()) };
                match extent {
                    Ok(Some(owner)) => {
                        if chunk
                            .map_4k_extent(base, owner, || vm.control_page())
                            .map_err(Self::host)?
                        {
                            if let Some(path) = &mut path {
                                path.classify("pf_extent_64k");
                            }
                            // A forward stream may consume one more pre-authorized
                            // private extent in this same PT without host exits.
                            // Keep speculative allocation bounded and optional.
                            if forward && !end.is_multiple_of(RANGE) {
                                // SAFETY: identical Runtime RW/NX, quota and
                                // COW admission, under the same mapping guard.
                                if let Ok(Some(grant)) = unsafe {
                                    memory.export_hardware_extent(end, EXTENT, || vm.extent())
                                } {
                                    if let Some(pt) = chunk
                                        .stage_extent(end, grant, || vm.control_page())
                                        .map_err(Self::host)?
                                    {
                                        self.machine.grant_window(end, pt).map_err(Self::host)?;
                                    }
                                }
                            }
                            memory.mm().mark_private_writes();
                            return Ok(());
                        }
                    }
                    Ok(None) | Err(MemoryError::BackingIo(12)) => {}
                    Err(error) => return Err(Self::memory(pc, error)),
                }
            }
        }
        // The root reader still pins the VMA, access rights and
        // backing generation. Runtime serializes physical export on the page,
        // so unrelated leaves need not wait for source I/O or WHP registration.
        drop(chunk);
        let export = super::profile::enter("pf_export");
        // SAFETY: caller holds the mapping loan. Canonical backing,
        // COW, providers and all host leases remain Runtime/storage-owned.
        let created = std::cell::Cell::new(false);
        let zero = std::cell::Cell::new(false);
        let HardwareAdmission { owner, info, write } = unsafe {
            memory.resolve_hosted(
                task,
                address,
                access,
                |bytes| {
                    created.set(true);
                    zero.set(bytes.is_none());
                    allocate_leaf(vm, memory.mm().hardware_ranges_enabled(), bytes)
                },
                |mapping| {
                    created.set(true);
                    vm.import(mapping)
                },
            )
        }
        .map_err(|error| Self::memory(pc, error))?;
        drop(export);
        super::profile::count(
            if !created.get() {
                "pf_retained"
            } else if zero.get() {
                "pf_new_zero"
            } else {
                "pf_new_copy"
            },
            1,
        );
        super::profile::count(
            match access {
                Access::Read => "pf_read",
                Access::Write => "pf_write",
                Access::Execute => "pf_execute",
            },
            1,
        );
        if !created.get() {
            if let Some(path) = &mut path {
                path.classify("pf_fast");
            }
        }
        if !info.permissions.read {
            return Err(Self::host(
                "amd64 cannot map a Runtime page without read permission",
            ));
        }
        if info.permissions.execute {
            vm.publish_code(owner.physical_address(), owner.pointer())
                .map_err(Self::host)?;
        }
        let wait = super::profile::enter("pf_install_wait");
        let mut chunk = space.tables.lock(va);
        drop(wait);
        // Another fault or prefill can have installed a stronger leaf. Keep
        // its publication token, and drop our retained alias outside the lock.
        if chunk.satisfies(va, access) {
            chunk.activate_staged(va);
            drop(chunk);
            super::profile::count("pf_install_race", 1);
            return Ok(());
        }
        if !owner.is_live() {
            return Err(Self::host("retired storage during WHPX leaf admission"));
        }
        chunk
            .map_4k(va, HardwareAdmission { owner, info, write }, || {
                vm.control_page()
            })
            .map_err(Self::host)?;
        drop(chunk);
        if !created.get()
            && (!info.permissions.write || (info.writable && !info.permissions.execute))
        {
            let window = if !info.permissions.write {
                512 * 1024
            } else {
                64 * 1024
            };
            let start = va & !(window - 1);
            // Extend from the fault, stopping at the first missing/changed
            // neighbor in each direction. A wider window must not install
            // scattered distant bindings that will never be used this epoch.
            self.prefill(memory, info, va + PAGE as u64, start + window, false)?;
            self.prefill(memory, info, start, va, true)?;
        }
        Ok(())
    }
    /// Some(true) skips an existing binding; Some(false) ends this direction.
    fn prefilled(&self, address: u64, permissions: Permissions) -> Option<bool> {
        self.space()
            .tables
            .lock(address)
            .permissions_match(address, permissions)
    }
    fn prefill(
        &mut self,
        memory: &trames_memory::RootRead<'_>,
        info: HardwarePageInfo,
        start: u64,
        end: u64,
        back: bool,
    ) -> std::result::Result<(), Fault> {
        let readonly = !info.permissions.write;
        let mut cursor = if back { end } else { start };
        while if back { cursor > start } else { cursor < end } {
            let address = if back { cursor - PAGE as u64 } else { cursor };
            if let Some(keep) = self.prefilled(address, info.permissions) {
                if !keep {
                    break;
                }
                cursor = if back { address } else { address + PAGE as u64 };
                continue;
            }
            let previous = cursor;
            let (lo, hi) = if back { (start, cursor) } else { (cursor, end) };
            let mut stopped = false;
            let mut failure = None;
            memory.retained_hardware_neighbors(
                lo,
                hi,
                back,
                info.permissions,
                |address, owner, neighbor| {
                    let keep = match self.prefilled(address, info.permissions) {
                        Some(keep) => keep,
                        None => {
                            if !owner.is_live() {
                                stopped = true;
                                return false;
                            }
                            let write = if readonly {
                                None
                            } else {
                                if !neighbor.writable || neighbor.permissions.execute {
                                    stopped = true;
                                    return false;
                                }
                                #[cfg(test)]
                                {
                                    self.write_frame_queries += 1;
                                }
                                let Ok(token) = memory.hardware_write_frame(address) else {
                                    stopped = true;
                                    return false;
                                };
                                if token.needs_publication() {
                                    stopped = true;
                                    return false;
                                }
                                Some(token)
                            };
                            if let Err(error) = self.bind_page(address, owner, neighbor, write) {
                                failure = Some(error);
                                return false;
                            }
                            let _measurement = super::profile::enter("neighbor");
                            true
                        }
                    };
                    if !keep {
                        stopped = true;
                        return false;
                    }
                    cursor = if back { address } else { address + PAGE as u64 };
                    true
                },
            );
            if let Some(error) = failure {
                return Err(error);
            }
            if stopped || cursor == previous {
                break;
            }
            // A retained miss can be an already-bound bulk/sparse page. The
            // next outer iteration applies the original cache-skip rule there;
            // a real gap then makes no progress and ends this direction.
        }
        Ok(())
    }
    fn bind_page(
        &mut self,
        va: u64,
        owner: &Arc<dyn HardwareStorage>,
        info: HardwarePageInfo,
        write: Option<HardwareWriteFrame>,
    ) -> std::result::Result<(), Fault> {
        let space = self.space().clone();
        if info.permissions.execute {
            self.vm
                .publish_code(owner.physical_address(), owner.pointer())
                .map_err(Self::host)?;
        }
        let mut chunk = space.tables.lock(va);
        // The neighbor probe runs outside the lock. Do not replace a leaf
        // already installed by a demand fault or a competing prefill.
        if chunk.satisfies(va, Access::Read) {
            return Ok(());
        }
        chunk
            .map_4k(
                va,
                HardwareAdmission {
                    owner: owner.clone(),
                    info,
                    write,
                },
                || self.vm.control_page(),
            )
            .map_err(Self::host)?;
        Ok(())
    }
    fn finish_save(&mut self) -> Result<Option<u8>> {
        // A visible pending hard exception enters the monitor before resuming
        // the current user instruction. A partial save is trusted straight-line
        // code. Retain the original TaskMemory/bindings until this boundary completes.
        let begin = Instant::now();
        for _ in 0..64 {
            // A staged #PF can IRET without an OUT. Bound reentry and
            // capture the live user bank if the handler completed locally.
            let _guard = self.timer.arm(Duration::from_millis(1))?;
            match self.machine.event()? {
                Event::Doorbell(value) => return Ok(Some(value)),
                Event::Exception { .. } => return Ok(Some(2)),
                Event::Interrupted if begin.elapsed() < Duration::from_millis(50) => {
                    let events = self.machine.events()?;
                    if !events.pending
                        && !events.unsupported
                        && self.machine.location()? == Some(Location::User)
                    {
                        return Ok(None);
                    }
                }
                _ => break,
            }
        }
        Err(Error(
            "amd64 event/save did not reach its bounded user checkpoint".into(),
        ))
    }
    fn checkpoint(
        &mut self,
        state: &mut X86_64UserState,
        user_capture: &'static str,
    ) -> Result<Option<u8>> {
        let events = self.machine.events()?;
        if events.unsupported {
            return Err(Error(
                "unsupported pending amd64 IRQ/NMI/SMI or interrupt shadow".into(),
            ));
        }
        let pending = events.pending;
        let mut location = self
            .machine
            .location()?
            .ok_or_else(|| Error("interrupted outside user/monitor profile".into()))?;
        let event = if pending || location == Location::Saving {
            let event = self.finish_save()?;
            location = match event {
                Some(1) => Location::Restoring,
                Some(_) => Location::Exception,
                None => Location::User,
            };
            event
        } else if location == Location::Exception {
            Some(2)
        } else {
            None
        };
        if location == Location::User {
            super::profile::count(user_capture, 1);
        }
        *state = self.capture_complete(location)?;
        Ok(event)
    }
    #[cfg(test)]
    fn run(
        &mut self,
        state: &mut X86_64UserState,
        memory: &mut TaskMemory,
        quantum: Duration,
    ) -> Outcome {
        self.run_with_media(state, memory, quantum, Default::default())
    }
    pub fn run_with_media(
        &mut self,
        state: &mut X86_64UserState,
        memory: &mut TaskMemory,
        quantum: Duration,
        media: trames_x86_64::native::MediaCalls,
    ) -> Outcome {
        self.run_memory(
            state,
            &mut ExecutionMemory::Borrowed(memory),
            quantum,
            media,
        )
    }
    pub fn run_with_memory_pause(
        &mut self,
        state: &mut X86_64UserState,
        memory: &mut Option<Box<TaskMemory>>,
        quantum: Duration,
        media: trames_x86_64::native::MediaCalls,
        pause: &mut dyn trames_engine::MemoryPause,
    ) -> Outcome {
        self.run_memory(
            state,
            &mut ExecutionMemory::Parkable(memory, pause),
            quantum,
            media,
        )
    }
    fn try_renew_slice(
        &self,
        memory: &ExecutionMemory<'_>,
        quantum: Duration,
        residency_end: Instant,
        end: &mut Instant,
        guard: &mut Option<Deadline>,
    ) -> std::result::Result<bool, Fault> {
        if self.interrupt.peek_requests() != 0 || !memory.can_extend_slice() {
            return Ok(false);
        }
        // Rundown the former callback before calculating/rearming the next
        // segment. Host preparation never restarts the assignment's residency.
        drop(guard.take());
        let Some(next) =
            crate::slice::next_deadline(Instant::now(), quantum, residency_end, self.deadline)
        else {
            return Ok(false);
        };
        *end = next;
        *guard = Some(
            self.timer
                .arm(
                    next.saturating_duration_since(Instant::now())
                        .max(Duration::from_nanos(1)),
                )
                .map_err(Self::host)?,
        );
        super::profile::count("slice_renew", 1);
        Ok(true)
    }
    fn run_memory(
        &mut self,
        state: &mut X86_64UserState,
        memory: &mut ExecutionMemory<'_>,
        quantum: Duration,
        media: trames_x86_64::native::MediaCalls,
    ) -> Outcome {
        self.wait = None;
        let logical_fault = (
            state.trap,
            state.error_code,
            state.fault_address,
            state.orig_rax,
        );
        let mut unpublished = false;
        let result = (|| -> std::result::Result<Outcome, Fault> {
            let requested = self.interrupt.take_requests();
            if requested & Interrupt::TLB != 0 {
                self.service_shared().map_err(Self::host)?;
            }
            let mut retained = self.budget.take();
            let now = Instant::now();
            if quantum.is_zero()
                || self.deadline.is_some_and(|end| now >= end)
                || requested & !Interrupt::TLB != 0
            {
                return Ok(Outcome::Yield { instructions: 0 });
            }
            if retained.as_ref().is_some_and(|(end, _)| now >= *end) {
                let Some(residency_end) = self.residency_end.filter(|_| self.assignment) else {
                    return Ok(Outcome::Yield { instructions: 0 });
                };
                let (mut end, guard) = retained.take().unwrap();
                let mut guard = Some(guard);
                if !self.try_renew_slice(memory, quantum, residency_end, &mut end, &mut guard)? {
                    return Ok(Outcome::Yield { instructions: 0 });
                }
                retained = guard.map(|guard| (end, guard));
            }
            // A guest may install a noncanonical RIP/RSP through ptrace or
            // signal delivery. Model the user return exception before entering
            // the trusted monitor; its kernel-mode IRET must never see those
            // values. Other invalid/incomplete transport state remains a host error.
            if state.regs.rip >= trames_execution::X86_64Abi::ADDRESS_LIMIT
                || state.regs.rsp >= trames_execution::X86_64Abi::ADDRESS_LIMIT
            {
                let mut checked = state.clone();
                checked.regs.rip = 0;
                checked.regs.rsp = 0;
                if checkpoint::restorable(&checked) {
                    let bad_ip = state.regs.rip >= trames_execution::X86_64Abi::ADDRESS_LIMIT;
                    state.trap = if bad_ip { 13 } else { 12 };
                    state.error_code = 0;
                    state.fault_address = 0;
                    state.orig_rax = u64::MAX;
                    return Err(Fault::Exception(X86_64Exception {
                        pc: state.regs.rip,
                        vector: state.trap as u32,
                        error_code: 0,
                        address: Some(0),
                        signal: if bad_ip { 11 } else { 7 },
                        code: if bad_ip { 128 } else { 2 },
                    }));
                }
            }
            self.machine.restore(state).map_err(Self::host)?;
            self.synchronize(memory)?;
            // Match ARM: fresh user time starts after cold transport setup.
            // A retained short-syscall budget still includes all host work;
            // explicit wall deadlines can never be renewed by preparation.
            let begin = Instant::now();
            let residency_end = if self.assignment {
                *self
                    .residency_end
                    .get_or_insert(begin + crate::slice::MAX_RESIDENCY)
            } else {
                begin + crate::slice::MAX_RESIDENCY
            };
            let requested_end = self
                .deadline
                .map_or(begin + quantum, |end| end.min(begin + quantum));
            let requested_end = if self.assignment {
                requested_end.min(residency_end)
            } else {
                requested_end
            };
            let (mut end, mut guard) = match retained {
                Some((end, guard)) if end <= requested_end => (end, Some(guard)),
                Some((_, guard)) => {
                    drop(guard);
                    (requested_end, None)
                }
                None => (requested_end, None),
            };
            if begin >= end
                && (!self.assignment
                    || !self.try_renew_slice(
                        memory,
                        quantum,
                        residency_end,
                        &mut end,
                        &mut guard,
                    )?)
            {
                return Ok(Outcome::Yield { instructions: 0 });
            }
            if guard.is_none() {
                guard = Some(
                    self.timer
                        .arm(
                            end.saturating_duration_since(Instant::now())
                                .max(Duration::from_nanos(1)),
                        )
                        .map_err(Self::host)?,
                );
            }
            let mut lease_retry = None;
            loop {
                #[cfg(test)]
                if std::mem::take(&mut self.memory_interrupt_on_entry) {
                    trames_execution::ExecutionInterrupt::request_memory_exit(
                        self.interrupt.as_ref(),
                    );
                }
                let requested_on_entry = self.interrupt.take_requests();
                // A pure TLB kick changes no host borrow scope. Refresh the
                // software cache only at the next host entry or failed PTE
                // export, rather than scanning every peer's cache on this path.
                if requested_on_entry & Interrupt::TLB != 0 {
                    self.service_shared().map_err(Self::host)?;
                }
                let requested_on_entry = requested_on_entry & !Interrupt::TLB;
                // Requests latched while stopped are handled at that boundary.
                // A racing request is rejected by native run admission or kicks
                // the admitted run; do not issue a second unconditional cancel.
                let event = if requested_on_entry != 0 {
                    Ok(Event::Interrupted)
                } else {
                    self.machine.event_interruptible(&self.interrupt)
                };
                if event.is_ok() && self.interrupt.peek_requests() & Interrupt::TLB != 0 {
                    self.service_shared().map_err(Self::host)?;
                }
                unpublished = true;
                if let Ok(Event::Exception {
                    vector: 14,
                    error,
                    address,
                }) = event
                {
                    if error & 4 != 0 && error & !0x17 == 0 {
                        let repaired = (|| -> std::result::Result<bool, Fault> {
                            // A closed-source authenticated OUT needs no get;
                            // explicit event writers/unknown flags retain the
                            // complete three-register safety fallback.
                            self.machine.settled().map_err(Self::host)?;
                            self.map_page(
                                memory,
                                address,
                                access_from_error(error),
                                self.machine.mailbox_pc(),
                            )?;
                            self.synchronize(memory)?;
                            #[cfg(test)]
                            if let Some(delay) = self.repair_delay.take() {
                                std::thread::sleep(delay);
                            }
                            if (self.timer.expired() || Instant::now() >= end)
                                && !self.try_renew_slice(
                                    memory,
                                    quantum,
                                    residency_end,
                                    &mut end,
                                    &mut guard,
                                )?
                            {
                                return Ok(false);
                            }
                            self.machine
                                .resume_from_mailbox(logical_fault)
                                .map_err(Self::host)?;
                            Ok(true)
                        })();
                        if matches!(repaired, Ok(true)) {
                            continue;
                        }
                        // Only an actual handoff/error needs the full user state.
                        *state = self
                            .capture_complete(Location::Exception)
                            .map_err(Self::host)?;
                        repaired?;
                        (
                            state.trap,
                            state.error_code,
                            state.fault_address,
                            state.orig_rax,
                        ) = logical_fault;
                        return Ok(Outcome::Yield { instructions: 0 });
                    }
                }
                // Non-internal exits retain publication before the handoff.
                self.space().publish(memory.mm()).map_err(Self::host)?;
                unpublished = false;
                let event = event.map_err(Self::host)?;
                let mailbox_event = match event {
                    Event::Exception { .. } => Event::Doorbell(2),
                    other => other,
                };
                let mailbox = match mailbox_event {
                    Event::Doorbell(value) => {
                        *state = self
                            .capture_complete(if value == 1 {
                                Location::Restoring
                            } else {
                                Location::Exception
                            })
                            .map_err(Self::host)?;
                        Some(value)
                    }
                    Event::Exception { .. } => unreachable!("normalized exception"),
                    Event::Interrupted | Event::Lease(_) => {
                        let requests = requested_on_entry | self.interrupt.take_requests();
                        if requests & Interrupt::TLB != 0 {
                            self.service_shared().map_err(Self::host)?;
                        }
                        let requests = requests & !Interrupt::TLB;
                        // A former arm may leave a retained native cancel hint.
                        // Consume it in this verified stopped context, before any
                        // full register capture; admission rechecks real requests.
                        if event == Event::Interrupted
                            && requests == 0
                            && !self.timer.expired()
                            && Instant::now() < end
                            && self.machine.clean_mapping_stop()
                        {
                            continue;
                        }
                        if event == Event::Interrupted
                            && requests == 0
                            && self.timer.expired()
                            && self.machine.clean_mapping_stop()
                            && self.try_renew_slice(
                                memory,
                                quantum,
                                residency_end,
                                &mut end,
                                &mut guard,
                            )?
                        {
                            continue;
                        }
                        if event == Event::Interrupted
                            && requests == Interrupt::MEMORY
                            && memory.parkable()
                        {
                            if !self.machine.clean_mapping_stop() {
                                super::profile::count("mm_fallback_context", 1);
                            } else {
                                let mailbox_pause = self.machine.mailbox_stop();
                                let paused = {
                                    let _measurement = super::profile::enter("mm_pause");
                                    memory.pause()
                                };
                                if paused {
                                    let sync = self.synchronize(memory).and_then(|()| {
                                        if !self.machine.mailbox_stop() {
                                            self.machine.flush_user_tables().map_err(Self::host)
                                        } else {
                                            Ok(())
                                        }
                                    });
                                    if let Err(error) = sync {
                                        self.checkpoint(state, "cold_user_memory")
                                            .map_err(Self::host)?;
                                        return Err(error);
                                    }
                                    #[cfg(test)]
                                    {
                                        self.memory_resume_traffic = Some((
                                            super::profile::test_calls("cancel"),
                                            super::profile::test_calls("get_xsave"),
                                        ));
                                    }
                                    super::profile::count("mm_resume", 1);
                                    if mailbox_pause {
                                        super::profile::count("mm_resume_mailbox", 1);
                                    } else if !self.machine.clean_user_stop() {
                                        super::profile::count("mm_resume_monitor", 1);
                                    }
                                    if !self.interrupt.ordinary_requested()
                                        && (self.interrupt.peek_requests() == Interrupt::MEMORY
                                            || !self.timer.expired() && Instant::now() < end
                                            || self.try_renew_slice(
                                                memory,
                                                quantum,
                                                residency_end,
                                                &mut end,
                                                &mut guard,
                                            )?)
                                    {
                                        continue;
                                    }
                                } else {
                                    super::profile::count("mm_abort", 1);
                                }
                            }
                        }
                        drop(guard.take());
                        let deadline_expired = self.timer.expired();
                        // Attribute the already-required cold capture. No extra
                        // register read, timer sample or guest query is added.
                        let cause = if deadline_expired {
                            "cold_user_deadline"
                        } else if requests & 1 != 0 {
                            "cold_user_control"
                        } else if requests & Interrupt::MEMORY != 0 {
                            "cold_user_memory"
                        } else if matches!(event, Event::Lease(_)) {
                            "cold_user_lease"
                        } else {
                            "cold_user_other"
                        };
                        let mailbox = self.checkpoint(state, cause).map_err(Self::host)?;
                        if mailbox.is_none() {
                            // The stopped entry fulfilled kicks received through
                            // checkpointing; coalesce their signal and flag.
                            let requested = requests != 0 || self.interrupt.take_requests() != 0;
                            // WHP retains cancellation even while the CPU is
                            // idle. An expired former arm can therefore stop a
                            // fresh entry. With no current deadline/explicit
                            // request, consume that hint inside this same credit.
                            if event == Event::Interrupted
                                && !requested
                                && !deadline_expired
                                && Instant::now() < end
                            {
                                self.machine.restore(state).map_err(Self::host)?;
                                guard = Some(
                                    self.timer
                                        .arm(
                                            end.saturating_duration_since(Instant::now())
                                                .max(Duration::from_nanos(1)),
                                        )
                                        .map_err(Self::host)?,
                                );
                                continue;
                            }
                            if let (Event::Lease(gpa), false) = (event, requested) {
                                let (wait, generation) =
                                    self.vm.wait_for_lease(gpa).map_err(Self::host)?;
                                let generation = (gpa, generation);
                                if let Some(wait) = wait {
                                    self.wait = Some(wait);
                                } else if lease_retry != Some(generation) && Instant::now() < end {
                                    lease_retry = Some(generation);
                                    self.machine.restore(state).map_err(Self::host)?;
                                    guard = Some(
                                        self.timer
                                            .arm(
                                                end.saturating_duration_since(Instant::now())
                                                    .max(Duration::from_nanos(1)),
                                            )
                                            .map_err(Self::host)?,
                                    );
                                    continue;
                                } else if lease_retry == Some(generation) {
                                    return Err(Self::host(
                                        "amd64 EFAULT without an active byte lease",
                                    ));
                                }
                            }
                            return Ok(Outcome::Yield { instructions: 0 });
                        }
                        mailbox
                    }
                };
                if mailbox == Some(1) {
                    if self.assignment {
                        self.budget = guard.take().map(|guard| (end, guard));
                    }
                    return Ok(Outcome::Syscall { instructions: 0 });
                }
                if let Some(call) =
                    trames_engine::x86_64_media_trap(state, logical_fault, media, |at| {
                        memory.fetch_u32(at)
                    })?
                {
                    if self.assignment {
                        self.budget = guard.take().map(|guard| (end, guard));
                    }
                    return Ok(call);
                }
                match classify_exception(state, self.machine.debug_status()) {
                    Some(Exception::PageFault { address, access }) => {
                        // Only shadow mapping misses are repaired here. Original
                        // Memory admission decides COW/waits and permanent faults.
                        self.map_page(memory, address, access, state.regs.rip)?;
                        // A repaired shadow #PF is internal to entry: retain
                        // the task's accepted syscall and Linux last trap.
                        (
                            state.trap,
                            state.error_code,
                            state.fault_address,
                            state.orig_rax,
                        ) = logical_fault;
                    }
                    Some(Exception::Signal(fault)) => {
                        return Err(Fault::Exception(X86_64Exception {
                            pc: state.regs.rip,
                            vector: state.trap as u32,
                            error_code: state.error_code,
                            address: Some(fault.address),
                            signal: fault.signal,
                            code: fault.code,
                        }));
                    }
                    None => {
                        return Err(Self::host(format!(
                            "unsupported amd64 user exception {} error {:#x}",
                            state.trap, state.error_code
                        )));
                    }
                }
                if Instant::now() >= end {
                    return Ok(Outcome::Yield { instructions: 0 });
                }
                self.machine.restore(state).map_err(Self::host)?;
                self.synchronize(memory)?;
                if guard.is_none() {
                    guard = Some(
                        self.timer
                            .arm(
                                end.saturating_duration_since(Instant::now())
                                    .max(Duration::from_nanos(1)),
                            )
                            .map_err(Self::host)?,
                    );
                }
            }
        })();
        // Internal retries can have executed stores before any error/deadline.
        // Tokens own frozen-view metadata; bulk removal only covers private RW
        // RAM, whose publication is the VM dirty bit. Publish before returning.
        let result = if unpublished {
            self.space()
                .publish(memory.mm())
                .map_err(Self::host)
                .and(result)
        } else {
            result
        };
        if result.is_err() {
            if let Some(space) = &self.current_space {
                space.notify();
            }
        }
        match result {
            Ok(outcome) => outcome,
            Err(error) => {
                drop(self.budget.take());
                Outcome::Fault(error)
            }
        }
    }
}
impl Drop for Executor {
    fn drop(&mut self) {
        super::profile::flush();
        self.finish_assignment();
        self.interrupt.retire();
        if let Some(space) = self.current_space.take() {
            // No native run can outlive this original executor. Clear the low
            // root and flush before releasing its last shared-mm table lease.
            if self.machine.detach_shared().is_err() {
                // A failed native CR3 operation cannot prove retirement. Keep
                // the owner rather than return controls still named by hardware.
                std::mem::forget(space);
                std::mem::forget(self.tlb_lease.take());
            } else {
                self.tlb_lease.take();
            }
        }
    }
}

fn access_from_error(error: u64) -> Access {
    if error & 16 != 0 {
        Access::Execute
    } else if error & 2 != 0 {
        Access::Write
    } else {
        Access::Read
    }
}

#[cfg(test)]
mod tests;
