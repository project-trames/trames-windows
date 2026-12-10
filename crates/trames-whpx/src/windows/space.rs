// SPDX-License-Identifier: GPL-3.0-or-later
//! One hardware owner per Runtime mm. Stage 1 keeps joined mapping custody.
use super::{Page, Partition, deadline::Interrupt, writes::Writes};
use crate::{Error, Result};
use parking_lot::{Condvar, Mutex, RwLock};
use std::sync::{
    Arc, Weak,
    atomic::{
        AtomicBool, AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use trames_execution::GuestAbi;
use trames_memory::{
    HardwareWriteFrame, Memory, MemoryError,
    parallel::{Registry, View},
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
}
impl SharedSpace {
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
            changes = Some(std::iter::once(0..trames_execution::X86_64Abi::ADDRESS_LIMIT).collect());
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
            if peers.iter().all(|(i, cpu)| {
                self.acknowledgements[*i].load(Acquire) >= generation || !cpu.running()
            }) {
                return Ok(());
            }
            self.changed.wait(&mut wait);
        }
    }
}
