// SPDX-License-Identifier: GPL-3.0-or-later
//! Original Runtime memory admission/publication, with a worker-local amd64 CPU.
use super::deadline::{Deadline, Interrupt, Timer};
use super::writes::Writes;
use super::{AddressSpace as Root, Event, Machine, Partition as Vm};
use crate::{Error, Result};
const PAGE: usize = 4096;
const RANGE: u64 = trames_memory::HARDWARE_MAPPING_CHUNK_SIZE;
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use trames_engine::{CpuFault, SliceOutcome};
use trames_execution::{GuestAbi, X86_64Abi, X86_64Exception, X86_64UserState};
use trames_kernel::signal::x86_64::{classify_exception, Exception};
use trames_memory::{
    parallel::View, Access, CpuMemory, HardwarePageInfo, HardwareRange, HardwareStorage,
    HardwareWait, HardwareWriteFrame, MemoryError,
};
use trames_x86_64::checkpoint::{self, Location};
type Fault = CpuFault<X86_64Abi>;
type Outcome = SliceOutcome<X86_64Abi>;
struct NativeRange {
    owner: Weak<dyn HardwareRange>,
    version: Option<u64>,
    // Sparse leaves may fill retired holes without owning the other 2 MiB
    // bindings. Never withdraw those sparse leaves when retiring this range.
    mapped: [u64; 8],
}
impl NativeRange {
    fn pages(&self) -> usize {
        self.mapped
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum()
    }
    fn contains(&self, address: u64) -> bool {
        let slot = (address & (RANGE - 1)) as usize / PAGE;
        self.mapped[slot / 64] & (1 << (slot % 64)) != 0
    }
    fn withdraw(&mut self, machine: &mut Machine, base: u64, start: u64, end: u64) -> Result<()> {
        let start = start.max(base);
        let end = end.min(base + RANGE);
        if start >= end {
            return Ok(());
        }
        let mut slot = ((start - base) / PAGE as u64) as usize;
        let until = (end - base).div_ceil(PAGE as u64) as usize;
        while slot < until {
            if self.mapped[slot / 64] & (1 << (slot % 64)) == 0 {
                slot += 1;
                continue;
            }
            let first = slot;
            while slot < until && self.mapped[slot / 64] & (1 << (slot % 64)) != 0 {
                slot += 1;
            }
            machine.map_range(
                base + (first * PAGE) as u64,
                None,
                ((slot - first) * PAGE) as u64,
            )?;
            for removed in first..slot {
                self.mapped[removed / 64] &= !(1 << (removed % 64));
            }
        }
        Ok(())
    }
}
struct CachedChunk {
    pages: usize,
    version: Option<u64>,
}
struct Page {
    owner: Weak<dyn HardwareStorage>,
    info: HardwarePageInfo,
}
// Match the existing ARM worker cache bounds; these retain weak RAM references.
const CACHED_SPACES: usize = 32;
const CACHED_PAGES: usize = 131072;
struct AddressSpace {
    root: Root,
    pages: BTreeMap<u64, Page>,
    chunks: BTreeMap<u64, CachedChunk>,
    ranges: BTreeMap<u64, NativeRange>,
    writes: Writes,
    version: Option<(u64, u64)>,
    publication: Option<trames_memory::HardwarePublication>,
    used: u64,
}
/// Only metadata for this task's explicit worker lease; no guest-memory pin.
struct DeferredContext {
    fp: trames_execution::X86_64FpState,
    avx: Option<trames_execution::X86_64AvxState>,
    fs: (u16, u64),
    gs: (u16, u64),
    cr2: u64,
}
impl DeferredContext {
    fn new(state: &X86_64UserState) -> Self {
        Self {
            fp: state.fp.clone(),
            avx: state.avx.clone(),
            fs: (state.fs_selector, state.fs_base),
            gs: (state.gs_selector, state.gs_base),
            cr2: state.fault_address,
        }
    }
    fn modified(&self, state: &X86_64UserState) -> bool {
        self.fp != state.fp
            || self.avx != state.avx
            || self.fs != (state.fs_selector, state.fs_base)
            || self.gs != (state.gs_selector, state.gs_base)
            || self.cr2 != state.fault_address
    }
    fn observe(self, state: &mut X86_64UserState, observed: X86_64UserState) {
        // Preserve explicit host edits; fill only the unchanged deferred fields.
        // Integer syscall results/PC and logical fault metadata belong to Runtime.
        if state.fp == self.fp {
            state.fp = observed.fp;
        }
        if state.avx == self.avx {
            state.avx = observed.avx;
        }
        if (state.fs_selector, state.fs_base) == self.fs {
            state.fs_selector = observed.fs_selector;
            state.fs_base = observed.fs_base;
        }
        if (state.gs_selector, state.gs_base) == self.gs {
            state.gs_selector = observed.gs_selector;
            state.gs_base = observed.gs_base;
        }
    }
}
pub(crate) struct Executor {
    machine: Machine,
    identity: u64,
    deferred: Option<DeferredContext>,
    vm: Arc<Vm>,
    timer: Timer,
    interrupt: Arc<Interrupt>,
    assignment: bool,
    budget: Option<(Instant, Deadline)>,
    deadline: Option<Instant>,
    pages: BTreeMap<u64, Page>,
    chunks: BTreeMap<u64, CachedChunk>,
    ranges: BTreeMap<u64, NativeRange>,
    writes: Writes,
    memory_id: u64,
    spaces: BTreeMap<u64, AddressSpace>,
    clock: u64,
    #[cfg(test)]
    shadow_faults: usize,
    #[cfg(test)]
    write_frame_queries: usize,
    #[cfg(test)]
    mapping_inspections: usize,
    version: Option<(u64, u64)>,
    publication: Option<trames_memory::HardwarePublication>,
    wait: Option<Arc<HardwareWait>>,
    // Worker-local metadata only; capacity survives joined admissions.
    selected_scratch: Vec<u64>,
    chunks_scratch: Vec<u64>,
    refresh_scratch: Vec<u64>,
}
impl Executor {
    pub fn set_processor(&self, processor: u32, count: u32) -> Result<()> {
        self.machine.set_topology(processor, count)
    }

    pub fn new() -> Result<Self> {
        // Allocation identity, once per worker engine. No per-entry atomics or
        // task-address ownership guesses; a deferred task cannot change engines.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let identity = NEXT
            .try_update(
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
                |next| next.checked_add(1),
            )
            .expect("WHPX engine identity exhausted");
        let machine = Machine::new()?;
        let vm = machine.partition.clone();
        let timer = Timer::new(machine.cancellation())?;
        let interrupt = Interrupt::new(machine.cancellation());
        Ok(Self {
            machine,
            identity,
            deferred: None,
            vm,
            timer,
            interrupt,
            assignment: false,
            budget: None,
            deadline: None,
            pages: BTreeMap::new(),
            chunks: BTreeMap::new(),
            ranges: BTreeMap::new(),
            writes: Writes::default(),
            memory_id: 0,
            spaces: BTreeMap::new(),
            clock: 0,
            #[cfg(test)]
            shadow_faults: 0,
            #[cfg(test)]
            write_frame_queries: 0,
            #[cfg(test)]
            mapping_inspections: 0,
            version: None,
            publication: None,
            wait: None,
            selected_scratch: Vec::new(),
            chunks_scratch: Vec::new(),
            refresh_scratch: Vec::new(),
        })
    }
    pub fn begin_assignment(&mut self) -> Result<()> {
        if self.assignment || self.deferred.is_some() {
            return Err(Error("nested amd64 worker assignment".into()));
        }
        self.assignment = true;
        Ok(())
    }
    pub(super) fn deferred_identity(&self) -> Option<u64> {
        self.deferred.as_ref().map(|_| self.identity)
    }
    pub(super) fn require_deferred_owner(&self, identity: Option<u64>) -> Result<()> {
        if identity != self.deferred_identity() {
            return Err(Error(
                "deferred CPU state belongs to a different task/worker".into(),
            ));
        }
        Ok(())
    }
    pub(super) fn materialize(&mut self, state: &mut X86_64UserState) -> Result<()> {
        if let Some(baseline) = self.deferred.take() {
            let _measurement = super::profile::enter("materialize");
            match self.machine.capture(Location::Restoring) {
                Ok(observed) => baseline.observe(state, observed),
                Err(error) => {
                    self.deferred = Some(baseline);
                    return Err(error);
                }
            }
        }
        Ok(())
    }
    fn capture_complete(&mut self, location: Location) -> Result<X86_64UserState> {
        let _measurement = super::profile::enter("full_handoff");
        let state = self.machine.capture(location)?;
        self.deferred = None;
        Ok(state)
    }
    pub fn finish_assignment(&mut self) {
        drop(self.budget.take());
        self.assignment = false;
        self.deadline = None;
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
        self.pages
            .values()
            .chain(self.spaces.values().flat_map(|space| space.pages.values()))
            .filter(|p| p.owner.strong_count() != 0)
            .count()
            * PAGE
            + self
                .ranges
                .values()
                .chain(self.spaces.values().flat_map(|space| space.ranges.values()))
                .filter(|range| range.owner.strong_count() != 0)
                .map(|range| range.pages() * PAGE)
                .sum::<usize>()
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
    fn synchronize(&mut self, memory: &View) -> std::result::Result<(), Fault> {
        let _measurement = super::profile::enter("synchronize");
        let id = memory.instruction_identity().0;
        let version = memory.hardware_view_version();
        if self.memory_id == id
            && self.version == Some(version)
            && self
                .publication
                .as_ref()
                .is_some_and(|token| memory.hardware_publication_matches(token))
            && (self.ranges.is_empty() || memory.hardware_ranges_enabled())
        {
            let _measurement = super::profile::enter("sync_noop");
            return Ok(());
        }
        if self.memory_id != id {
            let _measurement = super::profile::enter("switch");
            if self.memory_id != 0 {
                let next = match self.spaces.remove(&id) {
                    Some(space) => space,
                    None => AddressSpace {
                        root: self.machine.new_address_space().map_err(Self::host)?,
                        pages: BTreeMap::new(),
                        chunks: BTreeMap::new(),
                        ranges: BTreeMap::new(),
                        writes: Writes::default(),
                        version: None,
                        publication: None,
                        used: 0,
                    },
                };
                let root = self
                    .machine
                    .switch_address_space(next.root)
                    .map_err(Self::host)?;
                self.clock = self.clock.wrapping_add(1);
                let old = AddressSpace {
                    root,
                    pages: std::mem::replace(&mut self.pages, next.pages),
                    chunks: std::mem::replace(&mut self.chunks, next.chunks),
                    ranges: std::mem::replace(&mut self.ranges, next.ranges),
                    writes: std::mem::replace(&mut self.writes, next.writes),
                    version: std::mem::replace(&mut self.version, next.version),
                    publication: std::mem::replace(&mut self.publication, next.publication),
                    used: self.clock,
                };
                self.spaces.insert(self.memory_id, old);
            }
            self.memory_id = id;
            // Reconcile the original mapping journal below before reentry.
            // Unchanged cached roots keep their canonical bindings and version.
            while self.spaces.len() + 1 > CACHED_SPACES
                || self.pages.len()
                    + self.ranges.len() * (RANGE as usize / PAGE)
                    + self
                        .spaces
                        .values()
                        .map(|space| {
                            space.pages.len() + space.ranges.len() * (RANGE as usize / PAGE)
                        })
                        .sum::<usize>()
                    > CACHED_PAGES
            {
                let Some((&oldest, _)) = self.spaces.iter().min_by_key(|(_, space)| space.used)
                else {
                    break;
                };
                let _measurement = super::profile::enter("evict");
                let old = self.spaces.remove(&oldest).unwrap();
                self.machine.retire_address_space(old.root);
            }
        }
        // Exact Runtime intervals preserve unrelated bulk bindings. COW,
        // expired journals and disabled native accounting retain the complete
        // fallback; only this range's remaining bits may be withdrawn.
        if self.version.map(|v| v.0) != Some(version.0) || !memory.hardware_ranges_enabled() {
            let _measurement = super::profile::enter("sync_range_retire");
            for (&base, range) in &mut self.ranges {
                let current = memory.hardware_mapping_chunk_version(base);
                let live = range.owner.upgrade().is_some_and(|owner| owner.is_live());
                if memory.hardware_ranges_enabled() && live && range.version == current {
                    continue;
                }
                let changes = (memory.hardware_ranges_enabled() && live)
                    .then(|| {
                        self.version
                            .and_then(|v| memory.hardware_mapping_ranges(v.0))
                    })
                    .flatten();
                let mut precise = false;
                if let Some(changes) = changes {
                    for changed in changes {
                        if changed.start < base + RANGE && changed.end > base {
                            range
                                .withdraw(&mut self.machine, base, changed.start, changed.end)
                                .map_err(Self::host)?;
                            precise = true;
                        }
                    }
                }
                if !precise {
                    range
                        .withdraw(&mut self.machine, base, base, base + RANGE)
                        .map_err(Self::host)?;
                }
                range.version = current;
            }
            self.ranges.retain(|_, range| range.pages() != 0);
        }
        let publication_changed = self
            .publication
            .as_ref()
            .is_none_or(|token| !memory.hardware_publication_matches(token));
        let mut refresh_writes = std::mem::take(&mut self.refresh_scratch);
        refresh_writes.clear();
        if publication_changed {
            // Joined publication changes only need the retained provider/code
            // memberships. Ordinary canonical RAM has one VM-private dirty bit.
            refresh_writes.extend(self.writes.bindings.keys().copied());
        }
        if self.version.map(|v| v.0) != Some(version.0) {
            let _measurement = super::profile::enter("sync_page_scan");
            let mut addresses = std::mem::take(&mut self.selected_scratch);
            let mut chunks = std::mem::take(&mut self.chunks_scratch);
            addresses.clear();
            chunks.clear();
            if let Some(ranges) = self
                .version
                .and_then(|v| memory.hardware_mapping_ranges(v.0))
            {
                for range in ranges {
                    addresses.extend(self.pages.range(range.start..range.end).map(|(&va, _)| va));
                    let first = range.start / RANGE;
                    let last = (range.end - 1) / RANGE;
                    chunks.extend(self.chunks.range(first..=last).map(|(&key, _)| key));
                }
            } else {
                chunks.extend(self.chunks.iter().filter_map(|(&key, chunk)| {
                    (chunk.version != memory.hardware_mapping_chunk_version(key * RANGE))
                        .then_some(key)
                }));
                for &key in &chunks {
                    let base = key * RANGE;
                    addresses.extend(self.pages.range(base..base + RANGE).map(|(&va, _)| va));
                }
            }
            addresses.sort_unstable();
            addresses.dedup();
            chunks.sort_unstable();
            chunks.dedup();
            for &va in &addresses {
                #[cfg(test)]
                {
                    self.mapping_inspections += 1;
                }
                let page = &self.pages[&va];
                if let Some((owner, info)) = page
                    .owner
                    .upgrade()
                    .filter(|owner| owner.is_live())
                    .zip(memory.hardware_page_info(va).ok())
                {
                    if info == page.info {
                        if info.writable {
                            refresh_writes.push(va);
                        }
                        continue;
                    }
                    // Mapping-only changes can keep the original canonical
                    // physical page. Reuse requires Memory's exact nonzero
                    // storage identity and backing version, not just a VMA or
                    // GPA. This never faults in/charges an unaccessed page.
                    if info.storage_id != 0
                        && info.storage_id == page.info.storage_id
                        && info.backing_version == page.info.backing_version
                        && info.permissions.read
                    {
                        if info.permissions.execute {
                            self.vm
                                .publish_code(owner.physical_address(), owner.pointer())
                                .map_err(Self::host)?;
                        }
                        if (info.writable, info.permissions.execute)
                            != (page.info.writable, page.info.permissions.execute)
                        {
                            self.machine
                                .map(
                                    va,
                                    Some((
                                        owner.physical_address(),
                                        info.writable,
                                        info.permissions.execute,
                                    )),
                                )
                                .map_err(Self::host)?;
                        }
                        if info.writable {
                            refresh_writes.push(va);
                        } else {
                            self.writes.replace(va, None);
                        }
                        self.pages.get_mut(&va).unwrap().info = info;
                        continue;
                    }
                }
                self.machine.map(va, None).map_err(Self::host)?;
                self.remove_page(va);
            }
            for &key in &chunks {
                if let Some(chunk) = self.chunks.get_mut(&key) {
                    chunk.version = memory.hardware_mapping_chunk_version(key * RANGE);
                }
            }
            addresses.clear();
            chunks.clear();
            self.selected_scratch = addresses;
            self.chunks_scratch = chunks;
        }
        {
            let _measurement = super::profile::enter("sync_write_refresh");
            refresh_writes.sort_unstable();
            refresh_writes.dedup();
            for &va in &refresh_writes {
                let write = if self.pages.get(&va).is_some_and(|page| page.info.writable) {
                    #[cfg(test)]
                    {
                        self.write_frame_queries += 1;
                    }
                    Some(memory.hardware_write_frame(va).map_err(Self::host)?)
                } else {
                    None
                };
                self.writes.replace(va, write);
            }
        }
        refresh_writes.clear();
        self.refresh_scratch = refresh_writes;
        if self.version != Some(version) {
            self.writes.publish(memory).map_err(Self::host)?;
        }
        self.version = Some(version);
        if publication_changed {
            self.publication = Some(memory.hardware_publication());
        }
        Ok(())
    }
    fn map_page(
        &mut self,
        memory: &View,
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
        let _kind = super::profile::enter(if let Some(page) = self.pages.get(&va) {
            if matches!(access, Access::Write) && !page.info.writable {
                "pf_upgrade"
            } else {
                "pf_cached"
            }
        } else {
            "pf_absent"
        });
        let mut path = super::profile::enter("pf_slow");
        let vm = &self.vm;
        if memory.hardware_ranges_enabled() && !matches!(access, Access::Execute) {
            // Admit the untouched extent before a page check materializes its
            // sparse first page. Runtime refuses nonuniform/bounded/COW cases.
            // Keep 4KiB PTEs and exact page byte gates after native GPA admission.
            unsafe { memory.export_hardware_range(va, || vm.range()) }
                .map_err(|error| Self::memory(pc, error))?;
            // export_range may return an older extent after a fork. The
            // separate Runtime proof also checks COW and uniform private RW.
            if let Some(range) = memory.hardware_block_range(va) {
                if let Some(path) = &mut path {
                    path.classify("pf_range_2m");
                }
                let base = va & !(RANGE - 1);
                self.machine
                    .map_range(base, Some(range.physical_address()), RANGE)
                    .map_err(Self::host)?;
                let sparse: Vec<_> = self
                    .pages
                    .range(base..base + RANGE)
                    .map(|(&address, _)| address)
                    .collect();
                for address in sparse {
                    self.remove_page(address);
                }
                self.ranges.insert(
                    base,
                    NativeRange {
                        mapped: [u64::MAX; 8],
                        owner: Arc::downgrade(&range),
                        version: memory.hardware_mapping_chunk_version(base),
                    },
                );
                memory.mark_hardware_private_writes();
                return Ok(());
            }
        }
        memory
            .check(address, 1, access)
            .map_err(|error| Self::memory(pc, error))?;
        // SAFETY: caller owns the original hardware View. Canonical backing,
        // COW, providers and all host leases remain Runtime/storage-owned.
        let created = std::cell::Cell::new(false);
        let (owner, info) = unsafe {
            memory.export_hardware_page_with_mapping(
                va,
                access,
                |bytes| {
                    created.set(true);
                    if memory.hardware_ranges_enabled() {
                        vm.dense_page(bytes)
                    } else {
                        vm.page(bytes)
                    }
                },
                |mapping| {
                    created.set(true);
                    vm.import(mapping)
                },
            )
        }
        .map_err(|error| Self::memory(pc, error))?;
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
        let permitted = match access {
            Access::Read => true,
            Access::Write => info.writable,
            Access::Execute => info.permissions.execute,
        };
        if permitted
            && self.pages.get(&va).is_some_and(|page| {
                page.info == info
                    && page.owner.upgrade().is_some_and(|previous| {
                        previous.physical_address() == owner.physical_address()
                    })
            })
        {
            return Err(Self::host(
                "amd64 fault on an already current hardware mapping",
            ));
        }
        self.install_page(memory, va, &owner, info, pc)?;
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
            self.prefill(
                memory,
                info,
                (va + PAGE as u64..start + window).step_by(PAGE),
            )?;
            let before = ((va - start) / PAGE as u64) as usize;
            self.prefill(
                memory,
                info,
                (0..before).map(|index| va - (index as u64 + 1) * PAGE as u64),
            )?;
        }
        Ok(())
    }
    fn prefill(
        &mut self,
        memory: &View,
        info: HardwarePageInfo,
        addresses: impl Iterator<Item = u64>,
    ) -> std::result::Result<(), Fault> {
        let readonly = !info.permissions.write;
        for address in addresses {
            if self
                .ranges
                .get(&(address & !(RANGE - 1)))
                .is_some_and(|range| range.contains(address))
            {
                if readonly {
                    break;
                }
                continue;
            }
            if let Some(page) = self.pages.get(&address) {
                if page.info.permissions != info.permissions {
                    break;
                }
                continue;
            }
            // No IO, byte borrow, resident charge or speculative COW.
            let Some((owner, neighbor)) = memory.retained_hardware_page(address) else {
                break;
            };
            if !neighbor.permissions.read
                || neighbor.permissions != info.permissions
                || !owner.is_live()
            {
                break;
            }
            let write = if readonly {
                None
            } else {
                if !neighbor.writable || neighbor.permissions.execute {
                    break;
                }
                #[cfg(test)]
                {
                    self.write_frame_queries += 1;
                }
                let Ok(token) = memory.hardware_write_frame(address) else {
                    break;
                };
                if token.needs_publication() {
                    break;
                }
                Some(token)
            };
            self.bind_page(memory, address, &owner, neighbor, write)?;
            let _measurement = super::profile::enter("neighbor");
        }
        Ok(())
    }
    fn remove_page(&mut self, va: u64) {
        if self.pages.remove(&va).is_some() {
            let key = va / RANGE;
            let chunk = self.chunks.get_mut(&key).expect("cached page chunk");
            chunk.pages -= 1;
            if chunk.pages == 0 {
                self.chunks.remove(&key);
            }
            self.writes.replace(va, None);
        }
    }
    fn install_page(
        &mut self,
        memory: &View,
        va: u64,
        owner: &Arc<dyn HardwareStorage>,
        info: HardwarePageInfo,
        pc: u64,
    ) -> std::result::Result<(), Fault> {
        #[cfg(test)]
        if info.writable {
            self.write_frame_queries += 1;
        }
        let write = info
            .writable
            .then(|| memory.hardware_write_frame(va))
            .transpose()
            .map_err(|error| Self::memory(pc, error))?;
        self.bind_page(memory, va, owner, info, write)
    }
    fn bind_page(
        &mut self,
        memory: &View,
        va: u64,
        owner: &Arc<dyn HardwareStorage>,
        info: HardwarePageInfo,
        write: Option<HardwareWriteFrame>,
    ) -> std::result::Result<(), Fault> {
        if info.permissions.execute {
            self.vm
                .publish_code(owner.physical_address(), owner.pointer())
                .map_err(Self::host)?;
        }
        self.machine
            .map(
                va,
                Some((
                    owner.physical_address(),
                    info.writable,
                    info.permissions.execute,
                )),
            )
            .map_err(Self::host)?;
        self.writes.replace(va, write);
        let old = self.pages.insert(
            va,
            Page {
                owner: Arc::downgrade(owner),
                info,
            },
        );
        if old.is_none() {
            self.chunks
                .entry(va / RANGE)
                .or_insert_with(|| CachedChunk {
                    pages: 0,
                    version: memory.hardware_mapping_chunk_version(va),
                })
                .pages += 1;
        }
        // One leaf installation cannot acknowledge changes to other leaves.
        Ok(())
    }
    fn finish_save(&mut self) -> Result<u8> {
        // A visible pending hard exception enters the monitor before resuming
        // the current user instruction. A partial save is trusted straight-line
        // code. Retain the original View/bindings until this boundary completes.
        let begin = Instant::now();
        let _guard = self.timer.arm(Duration::from_millis(50))?;
        for _ in 0..64 {
            match self.machine.event()? {
                Event::Doorbell(value) => return Ok(value),
                Event::Exception { .. } => return Ok(2),
                Event::Interrupted if begin.elapsed() < Duration::from_millis(50) => {}
                _ => break,
            }
        }
        Err(Error(
            "amd64 event/save did not reach its bounded user checkpoint".into(),
        ))
    }
    fn checkpoint(&mut self, state: &mut X86_64UserState) -> Result<Option<u8>> {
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
            location = if event == 1 {
                Location::Restoring
            } else {
                Location::Exception
            };
            Some(event)
        } else if location == Location::Exception {
            Some(2)
        } else {
            None
        };
        *state = self.capture_complete(location)?;
        Ok(event)
    }
    #[cfg(test)]
    fn run(
        &mut self,
        state: &mut X86_64UserState,
        memory: &mut View,
        quantum: Duration,
    ) -> Outcome {
        self.run_with_media(state, memory, quantum, Default::default())
    }
    pub fn run_with_media(
        &mut self,
        state: &mut X86_64UserState,
        memory: &mut View,
        quantum: Duration,
        media: trames_x86_64::native::MediaCalls,
    ) -> Outcome {
        self.run_with_media_mode(state, memory, quantum, media, false)
    }
    pub(super) fn run_deferred(
        &mut self,
        state: &mut X86_64UserState,
        memory: &mut View,
        quantum: Duration,
        media: trames_x86_64::native::MediaCalls,
    ) -> Outcome {
        self.run_with_media_mode(state, memory, quantum, media, true)
    }
    fn run_with_media_mode(
        &mut self,
        state: &mut X86_64UserState,
        memory: &mut View,
        quantum: Duration,
        media: trames_x86_64::native::MediaCalls,
        allow_deferred: bool,
    ) -> Outcome {
        if self
            .deferred
            .as_ref()
            .is_some_and(|old| !allow_deferred || old.modified(state))
        {
            if let Err(error) = self.materialize(state) {
                return Outcome::Fault(Self::host(error));
            }
        }
        self.wait = None;
        let logical_fault = (
            state.trap,
            state.error_code,
            state.fault_address,
            state.orig_rax,
        );
        let mut unpublished = false;
        let result = (|| -> std::result::Result<Outcome, Fault> {
            let retained = self.budget.take();
            let now = Instant::now();
            if quantum.is_zero()
                || retained.as_ref().is_some_and(|(end, _)| now >= *end)
                || self.deadline.is_some_and(|end| now >= end)
                || self.interrupt.take_request()
            {
                return Ok(Outcome::Yield { instructions: 0 });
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
            if self.deferred.is_some() {
                self.machine.restore_live(state).map_err(Self::host)?;
            } else {
                self.machine.restore(state).map_err(Self::host)?;
            }
            self.synchronize(memory)?;
            // Match ARM: fresh user time starts after cold transport setup.
            // A retained short-syscall budget still includes all host work;
            // explicit wall deadlines can never be renewed by preparation.
            let begin = Instant::now();
            let requested_end = self
                .deadline
                .map_or(begin + quantum, |end| end.min(begin + quantum));
            let (end, mut guard) = match retained {
                Some((end, guard)) if end <= requested_end => (end, Some(guard)),
                Some((_, guard)) => {
                    drop(guard);
                    (requested_end, None)
                }
                None => (requested_end, None),
            };
            if begin >= end {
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
                let requested_on_entry = self.interrupt.take_request();
                if requested_on_entry {
                    self.machine.cancellation().cancel().map_err(Self::host)?;
                }
                let event = self.machine.event();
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
                            if self.version != Some(memory.hardware_view_version()) {
                                self.synchronize(memory)?;
                            }
                            if Instant::now() >= end {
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
                self.writes.publish(memory).map_err(Self::host)?;
                unpublished = false;
                let event = event.map_err(Self::host)?;
                let mailbox_event = match event {
                    Event::Exception { .. } => Event::Doorbell(2),
                    other => other,
                };
                let mailbox = match mailbox_event {
                    Event::Doorbell(value) => {
                        if value == 1
                            && allow_deferred
                            && self.assignment
                            && deferred_syscall(self.machine.cpu.ram.word(super::MAILBOX + 0xc8))
                        {
                            self.machine
                                .capture_syscall_gpr(state)
                                .map_err(Self::host)?;
                            if self.deferred.is_none() {
                                self.deferred = Some(DeferredContext::new(state));
                            }
                        } else {
                            *state = self
                                .capture_complete(if value == 1 {
                                    Location::Restoring
                                } else {
                                    Location::Exception
                                })
                                .map_err(Self::host)?;
                        }
                        Some(value)
                    }
                    Event::Exception { .. } => unreachable!("normalized exception"),
                    Event::Interrupted | Event::Lease(_) => {
                        drop(guard.take());
                        let deadline_expired = self.timer.expired();
                        let mailbox = self.checkpoint(state).map_err(Self::host)?;
                        if mailbox.is_none() {
                            // The stopped entry fulfilled kicks received through
                            // checkpointing; coalesce their signal and flag.
                            let requested = requested_on_entry || self.interrupt.take_request();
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
                // Only an enabled media selector and the exact UD2/TR slot
                // become a native call. Resource/stub authorization is still
                // owned by Runtime before effects; ordinary UD2 remains #UD.
                if state.trap == 6
                    && media.accepts(&state.regs)
                    && trames_x86_64::native::matches_bytes(
                        state.regs.rip,
                        &trames_x86_64::native::INSTRUCTION.to_le_bytes(),
                        |at| memory.fetch_u32(at),
                    )
                {
                    (
                        state.trap,
                        state.error_code,
                        state.fault_address,
                        state.orig_rax,
                    ) = logical_fault;
                    if self.assignment {
                        self.budget = guard.take().map(|guard| (end, guard));
                    }
                    return Ok(Outcome::NativeCall {
                        instructions: 0,
                        pc: state.regs.rip,
                        module: state.regs.r10,
                        function: state.regs.r11,
                    });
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
            self.writes.publish(memory).map_err(Self::host).and(result)
        } else {
            result
        };
        // Every public handoff is complete except the explicitly permitted
        // ordinary syscall in this same bounded assignment. Errors/deadlines/
        // pre-entry cancellation also materialize the previous live bank.
        if self.deferred.is_some()
            && (!matches!(&result, Ok(Outcome::Syscall { .. })) || self.wait.is_some())
        {
            if let Err(error) = self.materialize(state) {
                return Outcome::Fault(Self::host(error));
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

/// Explicit raw amd64 GPR-only entries. Context, clone/exec, signal return,
/// ptrace and unknown calls take the complete path before Runtime dispatch.
fn deferred_syscall(number: u64) -> bool {
    matches!(number, 0..=3 | 5..=14 | 16..=28 | 32..=35 | 39..=55
        | 61..=99 | 102..=122 | 186 | 187 | 202..=204 | 217 | 218
        | 221 | 228 | 229 | 233 | 254 | 270 | 271 | 280 | 281 | 285
        | 288 | 290..=294 | 302 | 318 | 332 | 439)
}
