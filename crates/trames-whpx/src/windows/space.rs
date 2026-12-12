// SPDX-License-Identifier: GPL-3.0-or-later
//! One hardware owner and architectural TLB acknowledgement domain per mm.
use super::{Page, Partition, deadline::Interrupt, writes::Writes};
use crate::{Error, Result};
use parking_lot::{Mutex, RwLock};
use std::sync::{
    Arc,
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
    pub(super) fault_history: super::profile::FaultHistory,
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
    tlb: trames_memory::TlbDomain<Interrupt>,
}
impl trames_memory::ExecutionState for SharedSpace {
    fn invalidate_instructions(&self) { /* amd64 coherent instruction fetch */
    }
    fn harvest_hardware_writes(&self, mark: &mut dyn FnMut(u64)) {
        if self.has_writes.load(Relaxed) {
            // Only joined file mappings can own a writer token. Concurrent
            // anonymous edits cannot cover them. No CPU can install leaves
            // while the original mm is committing.
            self.tables
                .harvest_dirty(self.writes.read().tracked_chunks(), mark);
        }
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
                    writes.remove_range(range);
                    self.has_writes.store(!writes.is_empty(), Relaxed);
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
                fault_history: Default::default(),
                partition,
                #[cfg(test)]
                inspections: Default::default(),
                prepared: Mutex::new(()),
                version: AtomicU64::new(u64::MAX),
                publication: std::array::from_fn(|_| AtomicU64::new(u64::MAX)),
                writes: RwLock::new(Writes::with_dirty_tracking()),
                has_writes: AtomicBool::new(false),
                ranges_enabled: AtomicBool::new(false),
                poisoned: AtomicBool::new(false),
                tlb: Default::default(),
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
        let mut changes = memory.hardware_sync_ranges(since, self.publication[0].load(Relaxed));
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
        let refresh = super::profile::enter("sync_write_time");
        let addresses = {
            let writes = self.writes.read();
            super::profile::count("sync_write_candidates", writes.addresses().len());
            writes.refresh_addresses(changes.as_deref())
        };
        super::profile::count("sync_write_refresh", addresses.len());
        super::profile::count("sync_write_full", usize::from(changes.is_none()));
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
        drop(refresh);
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
        self.has_writes.store(!writes.is_empty(), Relaxed);
    }
    pub fn publish(&self, memory: &View) -> Result<()> {
        if !self.has_writes.load(Relaxed) {
            memory.mark_hardware_private_writes();
            return Ok(());
        }
        let _measurement = super::profile::enter("publish");
        self.writes
            .read()
            .publish(memory)
            .map_err(|e| Error(e.to_string()))
    }
    pub fn register(&self, slot: usize, interrupt: &Arc<Interrupt>) {
        self.tlb.register(slot, interrupt);
    }
    pub fn unregister(&self, slot: usize) {
        self.tlb.unregister(slot);
    }
    pub fn acknowledge(&self, slot: usize, generation: u64) {
        self.tlb.acknowledge(slot, generation);
    }
    pub fn notify(&self) {
        self.tlb.notify();
    }
    pub fn request_peers(
        &self,
        slot: usize,
        generation: u64,
    ) -> Result<Vec<(usize, Arc<Interrupt>)>> {
        let peers = self.tlb.request_peers(slot, generation)?;
        super::profile::count("tlb_peer_requests", peers.len());
        Ok(peers)
    }
    pub fn wait_peers(
        &self,
        peers: &[(usize, Arc<Interrupt>)],
        generation: u64,
        service: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        self.tlb.wait_peers(peers, generation, service)
    }
}
