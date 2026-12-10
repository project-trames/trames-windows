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
    HardwareWait, HardwareWriteFrame, MemoryError, Permissions,
};
use trames_x86_64::checkpoint::{self, Location};
type Fault = CpuFault<X86_64Abi>;
type Outcome = SliceOutcome<X86_64Abi>;

enum ExecutionMemory<'a> {
    Borrowed(&'a mut View),
    Parkable(
        &'a mut Option<Box<View>>,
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
    type Target = View;
    fn deref(&self) -> &View {
        match self {
            Self::Borrowed(view) => view,
            Self::Parkable(view, _) => view.as_deref().expect("active execution View"),
        }
    }
}
impl std::ops::DerefMut for ExecutionMemory<'_> {
    fn deref_mut(&mut self) -> &mut View {
        match self {
            Self::Borrowed(view) => view,
            Self::Parkable(view, _) => view.as_deref_mut().expect("active execution View"),
        }
    }
}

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
        let chunk = base & !(RANGE - 1);
        let mut slot = ((start - chunk) / PAGE as u64) as usize;
        let until = (end - chunk).div_ceil(PAGE as u64) as usize;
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
                chunk + (first * PAGE) as u64,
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
pub(crate) struct Executor {
    machine: Machine,
    vm: Arc<Vm>,
    timer: Timer,
    interrupt: Arc<Interrupt>,
    assignment: bool,
    budget: Option<(Instant, Deadline)>,
    deadline: Option<Instant>,
    residency_end: Option<Instant>,
    pages: BTreeMap<u64, Page>,
    chunks: BTreeMap<u64, CachedChunk>,
    ranges: BTreeMap<u64, NativeRange>,
    writes: Writes,
    memory_id: u64,
    spaces: BTreeMap<u64, AddressSpace>,
    clock: u64,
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
    #[cfg(test)]
    mapping_inspections: usize,
    #[cfg(test)]
    range_inspections: usize,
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
            pages: BTreeMap::new(),
            chunks: BTreeMap::new(),
            ranges: BTreeMap::new(),
            writes: Writes::default(),
            memory_id: 0,
            spaces: BTreeMap::new(),
            clock: 0,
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
            #[cfg(test)]
            mapping_inspections: 0,
            #[cfg(test)]
            range_inspections: 0,
            version: None,
            publication: None,
            wait: None,
            selected_scratch: Vec::new(),
            chunks_scratch: Vec::new(),
            refresh_scratch: Vec::new(),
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
                    + self.ranges.values().map(NativeRange::pages).sum::<usize>()
                    + self
                        .spaces
                        .values()
                        .map(|space| {
                            space.pages.len()
                                + space.ranges.values().map(NativeRange::pages).sum::<usize>()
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
        let mapping_changed = self.version.map(|v| v.0) != Some(version.0);
        let ranges_enabled = memory.hardware_ranges_enabled();
        // Consume Runtime's interval journal once for both bulk and sparse
        // bindings. Only an expired journal/COW replacement requires examining
        // all cached chunk stamps; ordinary mmap edits visit their intersections.
        let mut fallback = "sync_fallback_new_space";
        let changes = if mapping_changed {
            let _measurement = super::profile::enter("sync_journal");
            match self.version {
                Some(v) => match memory.hardware_mapping_delta(v.0) {
                    Ok(changes) => Some(changes),
                    Err(reason) => {
                        use trames_memory::parallel::HardwareMappingReset;
                        fallback = match reason {
                            HardwareMappingReset::Cow => "sync_fallback_cow",
                            HardwareMappingReset::Snapshot => "sync_fallback_snapshot",
                            HardwareMappingReset::OversizedChange => {
                                "sync_fallback_oversized_change"
                            }
                            HardwareMappingReset::HistoryExpired => "sync_fallback_history_expired",
                        };
                        super::profile::count(
                            match reason {
                                HardwareMappingReset::Cow => "sync_reset_cow",
                                HardwareMappingReset::Snapshot => "sync_reset_snapshot",
                                HardwareMappingReset::OversizedChange => {
                                    "sync_reset_oversized_change"
                                }
                                HardwareMappingReset::HistoryExpired => {
                                    "sync_reset_history_expired"
                                }
                            },
                            1,
                        );
                        None
                    }
                },
                None => {
                    super::profile::count("sync_reset_new_space", 1);
                    None
                }
            }
        } else {
            None
        };
        if mapping_changed && changes.is_none() && self.version.is_some() {
            let _measurement = super::profile::enter("sync_journal_overflow");
        }
        if mapping_changed || !ranges_enabled {
            let _measurement = super::profile::enter("sync_range_retire");
            let mut retired = std::mem::take(&mut self.chunks_scratch);
            retired.clear();
            if let Some(changes) = changes.clone().filter(|_| ranges_enabled) {
                for changed in changes {
                    let first = changed.start & !(RANGE - 1);
                    for (&base, range) in self.ranges.range_mut(first..changed.end) {
                        #[cfg(test)]
                        {
                            self.range_inspections += 1;
                        }
                        range
                            .withdraw(&mut self.machine, base, changed.start, changed.end)
                            .map_err(Self::host)?;
                        range.version = memory.hardware_mapping_chunk_version(base);
                        if range.pages() == 0 {
                            retired.push(base);
                        }
                    }
                }
            } else {
                for (&base, range) in &mut self.ranges {
                    #[cfg(test)]
                    {
                        self.range_inspections += 1;
                    }
                    let current = memory.hardware_mapping_chunk_version(base);
                    let live = range.owner.upgrade().is_some_and(|owner| owner.is_live());
                    if ranges_enabled && live && range.version == current {
                        continue;
                    }
                    // Full fallback still removes only this range's remaining
                    // leaves: sparse pages may already own holes in the chunk.
                    range
                        .withdraw(&mut self.machine, base, base, base + RANGE)
                        .map_err(Self::host)?;
                    retired.push(base);
                }
            }
            for &base in &retired {
                self.ranges.remove(&base);
            }
            retired.clear();
            self.chunks_scratch = retired;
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
        if mapping_changed {
            let _measurement = super::profile::enter("sync_page_scan");
            let mut detail = super::profile::enter(if changes.is_some() {
                "sync_incremental_scan"
            } else {
                "sync_fallback_scan"
            });
            if changes.is_none() {
                if let Some(detail) = &mut detail {
                    detail.also(fallback);
                }
            }
            let pages_before = self.pages.len();
            let selection = super::profile::enter("sync_page_select");
            let mut addresses = std::mem::take(&mut self.selected_scratch);
            let mut chunks = std::mem::take(&mut self.chunks_scratch);
            addresses.clear();
            chunks.clear();
            if let Some(ranges) = changes {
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
                    // The last user chunk ends before the ABI's excluded page.
                    let end = (base + RANGE).min(X86_64Abi::ADDRESS_LIMIT);
                    if memory.hardware_mapping_chunk_version(base).is_none() {
                        // Runtime proves the entire chunk absent. Detach its
                        // stopped PT once; no leaf permission/storage query can
                        // preserve a mapping in this interval.
                        self.machine
                            .map_range(base, None, end - base)
                            .map_err(Self::host)?;
                        for (va, _) in self.pages.extract_if(base..end, |_, _| true) {
                            self.writes.replace(va, None);
                        }
                        self.chunks.remove(&key);
                        super::profile::count("sync_chunks_retired", 1);
                    } else {
                        // Only cached sparse leaves can require withdrawal.
                        // Do not walk canonical pages outside this worker's span.
                        let mut cached = self.pages.range(base..end);
                        let first = *cached.next().expect("cached chunk owns pages").0;
                        let last = cached.next_back().map_or(first, |(&va, _)| va);
                        if first == last {
                            addresses.push(first); // no internal hole to batch
                            continue;
                        }
                        let end = last + PAGE as u64;
                        let mut cursor = first;
                        while cursor < end {
                            let mapped = memory.next_mapped_range(cursor, end);
                            let hole_end = mapped.as_ref().map_or(end, |range| range.start);
                            if cursor < hole_end {
                                self.machine
                                    .map_range(cursor, None, hole_end - cursor)
                                    .map_err(Self::host)?;
                                let before = self.pages.len();
                                for (va, _) in self.pages.extract_if(cursor..hole_end, |_, _| true)
                                {
                                    self.writes.replace(va, None);
                                }
                                let removed = before - self.pages.len();
                                if let Some(chunk) = self.chunks.get_mut(&key) {
                                    chunk.pages -= removed;
                                    if chunk.pages == 0 {
                                        self.chunks.remove(&key);
                                    }
                                }
                            }
                            let Some(mapped) = mapped else {
                                break;
                            };
                            addresses.extend(self.pages.range(mapped.clone()).map(|(&va, _)| va));
                            cursor = mapped.end;
                        }
                    }
                }
            }
            super::profile::count("sync_pages_selected", addresses.len());
            addresses.sort_unstable();
            addresses.dedup();
            chunks.sort_unstable();
            chunks.dedup();
            super::profile::count("sync_pages_examined", addresses.len());
            super::profile::count("sync_chunks_examined", chunks.len());
            drop(selection);
            let _validation = super::profile::enter("sync_page_validate");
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
            super::profile::count("sync_pages_removed", pages_before - self.pages.len());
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
            // The original Runtime proof admits a complete private RW 2 MiB
            // block, including its current COW epoch, without another lookup.
            if let Some(range) = unsafe { memory.export_hardware_range(va, || vm.range()) }
                .map_err(|error| Self::memory(pc, error))?
            {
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
        let zero = std::cell::Cell::new(false);
        let (owner, info) = unsafe {
            memory.export_hardware_page_with_mapping(
                va,
                access,
                |bytes| {
                    created.set(true);
                    zero.set(bytes.is_none());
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
            self.prefill(memory, info, va + PAGE as u64, start + window, false)?;
            self.prefill(memory, info, start, va, true)?;
        }
        Ok(())
    }
    /// Some(true) skips an existing binding; Some(false) ends this direction.
    fn prefilled(&self, address: u64, permissions: Permissions) -> Option<bool> {
        if self
            .ranges
            .range(..=address)
            .next_back()
            .is_some_and(|(&base, range)| address - base < RANGE && range.contains(address))
        {
            return Some(permissions.write);
        }
        self.pages
            .get(&address)
            .map(|page| page.info.permissions == permissions)
    }
    fn prefill(
        &mut self,
        memory: &View,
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
                            if let Err(error) =
                                self.bind_page(memory, address, owner, neighbor, write)
                            {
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
        memory: &mut Option<Box<View>>,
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
            let mut retained = self.budget.take();
            let now = Instant::now();
            if quantum.is_zero()
                || self.deadline.is_some_and(|end| now >= end)
                || self.interrupt.take_requests() != 0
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
                // Requests latched while stopped are handled at that boundary.
                // A racing request is rejected by native run admission or kicks
                // the admitted run; do not issue a second unconditional cancel.
                let event = if requested_on_entry != 0 {
                    Ok(Event::Interrupted)
                } else {
                    self.machine.event_interruptible(&self.interrupt)
                };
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
                self.writes.publish(memory).map_err(Self::host)?;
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
