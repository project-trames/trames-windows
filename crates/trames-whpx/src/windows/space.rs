// SPDX-License-Identifier: GPL-3.0-or-later
//! One hardware owner and architectural TLB acknowledgement domain per mm.
use super::{deadline::Interrupt, writes::Writes, Page, Partition};
use crate::{Error, Result};
use parking_lot::{Condvar, Mutex, RwLock};
use std::sync::{
    atomic::{
        AtomicBool, AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
    },
    Arc, Weak,
};
use trames_execution::GuestAbi;
use trames_memory::{
    parallel::{Registry, View},
    HardwareWriteFrame, Memory, MemoryError,
};
use trames_x86_64::shared_paging::SharedTables;

pub(super) struct SharedSpace {
    pub tables: SharedTables<Page>,
    partition: Arc<Partition>,
    #[cfg(test)]
    pub inspections: [std::sync::atomic::AtomicUsize; 2],
    prepared: Mutex<()>,
    version: AtomicU64,
    publication: [AtomicU64; 2],
    pub(super) writes: RwLock<Writes>,
    has_writes: AtomicBool,
    ranges_enabled: AtomicBool,
    poisoned: AtomicBool,
    // Leases are registered on mm switches only, not per fault or instruction.
    // Existing Requests' single-byte RUNNING/TLB handshake orders cancellation
    // against native entry; stopped leases keep their pending TLB bit latched.
    cpus: RwLock<[Weak<Interrupt>; 64]>,
    acknowledgements: [AtomicU64; 64],
    wait: Mutex<()>,
    changed: Condvar,
}
impl trames_memory::ExecutionState for SharedSpace {
    fn invalidate_instructions(&self) { /* amd64 coherent instruction fetch */
    }
    fn concurrent_mappings(&self) -> bool {
        true
    }
    fn invalidate_mappings(
        &self,
        range: std::ops::Range<u64>,
    ) -> std::result::Result<u64, MemoryError> {
        let _measurement = super::profile::enter("mapping_withdraw");
        let removed = self
            .tables
            .invalidate_range(range.clone(), || self.partition.control_page());
        match removed {
            Ok(0) => {
                super::profile::count("mapping_no_present", 1);
                Ok(0)
            }
            Ok(count) => {
                super::profile::count("mapping_present_removed", count);
                if self.has_writes.load(Relaxed) {
                    let mut writes = self.writes.write();
                    let addresses: Vec<_> = writes
                        .bindings
                        .keys()
                        .copied()
                        .filter(|address| range.contains(address))
                        .collect();
                    for address in addresses {
                        writes.replace(address, None);
                    }
                    self.has_writes.store(!writes.bindings.is_empty(), Relaxed);
                }
                Ok(self.tables.tlb_generation())
            }
            Err(_) => {
                self.poison();
                Err(MemoryError::BackingIo(5))
            }
        }
    }
    fn complete_mapping_edit(&self, generation: u64) -> std::result::Result<(), MemoryError> {
        if generation == 0 {
            return Ok(());
        }
        let _measurement = super::profile::enter("tlb_shootdown");
        let result = (|| -> Result<()> {
            let peers = self.request_peers(usize::MAX, generation)?;
            self.wait_peers(&peers, generation, || Ok(()))?;
            // Every possible native reader has flushed or is stopped behind a
            // latched mandatory flush. Software Frame owners retire separately.
            unsafe {
                self.tables.reclaim_up_to(generation);
            }
            Ok(())
        })();
        if result.is_err() {
            self.poison();
        }
        result.map_err(|_| MemoryError::BackingIo(5))
    }
}
impl SharedSpace {
    fn poison(&self) {
        self.poisoned.store(true, Release);
        // Latch reentry barriers even if a host cancellation failed. Existing
        // timers still stop admitted runs; no quarantined table owner is freed.
        let _ = self.request_peers(usize::MAX, u64::MAX);
    }
    pub fn check(&self) -> Result<()> {
        if self.poisoned.load(Acquire) {
            Err(Error("failed concurrent WHPX mapping edit".into()))
        } else {
            Ok(())
        }
    }
    pub fn prepare(
        memory: &mut Memory,
        registry: &mut Registry,
    ) -> std::result::Result<(), MemoryError> {
        registry.use_hardware();
        memory.prepare_hardware()?;
        let space = memory.get_or_init_execution_state(|| {
            let partition = Partition::shared().map_err(|_| MemoryError::BackingIo(5))?;
            let tables = SharedTables::new(36).map_err(|_| MemoryError::InvalidRange)?;
            Ok::<_, MemoryError>(Arc::new(Self {
                tables,
                partition,
                #[cfg(test)]
                inspections: Default::default(),
                prepared: Mutex::new(()),
                version: AtomicU64::new(u64::MAX),
                publication: std::array::from_fn(|_| AtomicU64::new(u64::MAX)),
                writes: RwLock::new(Writes::default()),
                has_writes: AtomicBool::new(false),
                ranges_enabled: AtomicBool::new(false),
                poisoned: AtomicBool::new(false),
                cpus: RwLock::new(std::array::from_fn(|_| Weak::new())),
                acknowledgements: std::array::from_fn(|_| AtomicU64::new(0)),
                wait: Mutex::new(()),
                changed: Condvar::new(),
            }))
        })?;
        // Freeze/reconcile once under the original joined Memory custody. A
        // backing wait can decline the view; preserve its normal dispatch retry
        // behavior. Executor also checks the published token before native entry.
        if let Some(mut view) = memory.parallel_view(registry) {
            view.enable_hardware();
            space
                .ensure_prepared(&view)
                .map_err(|_| MemoryError::BackingIo(5))?;
        }
        Ok(())
    }
    fn current(&self, memory: &View) -> bool {
        let version = memory.hardware_view_version().0;
        let publication = memory.hardware_publication().identity();
        self.ranges_enabled.load(Relaxed) == memory.hardware_ranges_enabled()
            && self.version.load(Acquire) == version
            && self.publication[0].load(Relaxed) == publication.0
            && self.publication[1].load(Relaxed) == publication.1
    }
    pub fn ensure_prepared(&self, memory: &View) -> Result<()> {
        self.check()?;
        if self.current(memory) {
            return Ok(());
        }
        let _prepare = self.prepared.lock();
        if self.current(memory) {
            return Ok(());
        }
        let _measurement = super::profile::enter("shared_prepare");
        let since = self.version.load(Relaxed);
        let mut changes = (since != u64::MAX)
            .then(|| {
                memory
                    .hardware_mapping_ranges(since)
                    .map(|ranges| ranges.collect::<Vec<_>>())
            })
            .flatten();
        if self.ranges_enabled.load(Relaxed) != memory.hardware_ranges_enabled() {
            changes =
                Some(std::iter::once(0..trames_execution::X86_64Abi::ADDRESS_LIMIT).collect());
        }
        let stats = self
            .tables
            .sync_changes(memory, changes.as_deref(), || self.partition.control_page())
            .map_err(|e| Error(e.to_string()))?;
        #[cfg(test)]
        {
            self.inspections[0].fetch_add(stats.examined, Relaxed);
            self.inspections[1].fetch_add(stats.chunks, Relaxed);
        }
        super::profile::count("shared_pages_examined", stats.examined);
        super::profile::count("shared_pages_changed", stats.changed);
        super::profile::count("sync_chunks_retired", stats.retired);
        let addresses: Vec<_> = self.writes.read().bindings.keys().copied().collect();
        for address in addresses {
            let token = if self
                .tables
                .lock(address)
                .satisfies(address, trames_memory::Access::Write)
            {
                Some(
                    memory
                        .hardware_write_frame(address)
                        .map_err(|e| Error(e.to_string()))?,
                )
            } else {
                None
            };
            self.record_write(address, token);
        }
        // Mapping/cow/schema edits are still behind Runtime's original joined
        // boundary. No old execution View can run. Every CPU compares the new
        // table generation and flushes before reentry, including inactive roots.
        unsafe {
            self.tables.reclaim_up_to(self.tables.tlb_generation());
        }
        let publication = memory.hardware_publication().identity();
        self.publication[0].store(publication.0, Relaxed);
        self.publication[1].store(publication.1, Relaxed);
        self.ranges_enabled
            .store(memory.hardware_ranges_enabled(), Relaxed);
        self.version
            .store(memory.hardware_view_version().0, Release);
        Ok(())
    }
    pub fn record_write(&self, address: u64, token: Option<HardwareWriteFrame>) {
        if !self.has_writes.load(Relaxed) && token.as_ref().is_none_or(|t| !t.needs_publication()) {
            return;
        }
        let mut writes = self.writes.write();
        writes.replace(address, token);
        self.has_writes.store(!writes.bindings.is_empty(), Relaxed);
    }
    pub fn publish(&self, memory: &View) -> Result<()> {
        if !self.has_writes.load(Relaxed) {
            memory.mark_hardware_private_writes();
            return Ok(());
        }
        self.writes
            .read()
            .publish(memory)
            .map_err(|e| Error(e.to_string()))
    }
    pub fn register(&self, slot: usize, interrupt: &Arc<Interrupt>) {
        self.cpus.write()[slot] = Arc::downgrade(interrupt);
    }
    pub fn unregister(&self, slot: usize) {
        self.cpus.write()[slot] = Weak::new();
        self.notify();
    }
    pub fn acknowledge(&self, slot: usize, generation: u64) {
        self.acknowledgements[slot].store(generation, Release);
        self.notify();
    }
    pub fn notify(&self) {
        let _wait = self.wait.lock();
        self.changed.notify_all();
    }
    pub fn request_peers(
        &self,
        slot: usize,
        generation: u64,
    ) -> Result<Vec<(usize, Arc<Interrupt>)>> {
        let peers: Vec<_> = self
            .cpus
            .read()
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != slot)
            .filter_map(|(i, weak)| weak.upgrade().map(|cpu| (i, cpu)))
            .collect();
        let mut running = Vec::new();
        for (i, cpu) in peers {
            if self.acknowledgements[i].load(Acquire) < generation && cpu.request_tlb()? {
                running.push((i, cpu));
            }
        }
        Ok(running)
    }
    pub fn wait_peers(
        &self,
        peers: &[(usize, Arc<Interrupt>)],
        generation: u64,
        mut service: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let mut wait = self.wait.lock();
        loop {
            drop(wait);
            service()?;
            wait = self.wait.lock();
            // A stopped peer's pending TLB bit prevents native reentry until it
            // flushes. Thus mutually faulting writers cannot deadlock here.
            let registered = self.cpus.read();
            let complete = peers.iter().all(|(i, cpu)| {
                self.acknowledgements[*i].load(Acquire) >= generation
                    || !cpu.running()
                    || registered[*i].upgrade().is_none_or(|current| !Arc::ptr_eq(&current, cpu))
            });
            drop(registered);
            // A CPU may already be running a different mm by the time its old
            // writer wakes. Leaving this registry also proves root detachment;
            // waiting on that CPU's unrelated RUNNING state could never finish.
            if complete {
                return Ok(());
            }
            self.changed.wait(&mut wait);
        }
    }
}
