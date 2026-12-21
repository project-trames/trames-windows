// SPDX-License-Identifier: GPL-3.0-or-later
mod api;
mod clock;
mod context;
mod cpu;
mod engine;
mod features;
mod xsave;
pub use cpu::{Cpu, Engine};
mod deadline;
#[cfg(test)]
mod mm_probe;
mod power;
mod profile;
#[cfg(test)]
mod session;
mod space;
mod storage;
use self::api::{Api, RegisterValue as WHV_REGISTER_VALUE, check};
use crate::{Error, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::{ManuallyDrop, size_of},
    ptr::NonNull,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
};
use trames_execution::{X86_64Registers, X86_64UserState};
use trames_x86_64::{
    checkpoint, monitor,
    paging::{TablePage, Tables},
};
use windows_sys::Win32::System::{Hypervisor::*, Memory::*};

const PROCESSORS: u32 = 64;
const RAM_BYTES: usize = 0x20000;
const MAILBOX: usize = 0x8000;
pub(super) const RESUME: u64 = monitor::VIRTUAL_BASE + monitor::RESUME_OFFSET;

pub fn probe() -> Result<String> {
    let api = Api::load()?;
    api.require_hypervisor()?;
    context::require_profile()?;
    Ok("Windows x86_64; WHPX available; Runtime LP64 native instruction profile".into())
}

struct Ram(NonNull<u8>);
impl Ram {
    fn new() -> Result<Self> {
        // SAFETY: OS initializes the entire committed, page-aligned mapping.
        let pointer = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                RAM_BYTES,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        };
        NonNull::new(pointer.cast())
            .map(Self)
            .ok_or_else(|| Error(format!("VirtualAlloc: {}", std::io::Error::last_os_error())))
    }
    fn put(&self, at: usize, bytes: &[u8]) {
        assert!(at <= RAM_BYTES && bytes.len() <= RAM_BYTES - at);
        // SAFETY: owner thread only, stopped CPU, checked retained mapping.
        // No reference into this allocation is created or crosses guest entry.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.0.as_ptr().add(at), bytes.len())
        };
    }
    fn copy(&self, at: usize, output: &mut [u8]) {
        assert!(at <= RAM_BYTES && output.len() <= RAM_BYTES - at);
        // SAFETY: same stopped ownership and bounds as put.
        unsafe {
            std::ptr::copy_nonoverlapping(
                self.0.as_ptr().add(at),
                output.as_mut_ptr(),
                output.len(),
            )
        };
    }
    fn word(&self, at: usize) -> u64 {
        let mut value = [0; 8];
        self.copy(at, &mut value);
        u64::from_le_bytes(value)
    }
}
impl Drop for Ram {
    fn drop(&mut self) {
        // SAFETY: partition destruction precedes freeing any backing storage.
        unsafe { VirtualFree(self.0.as_ptr().cast(), 0, MEM_RELEASE) };
    }
}
struct Partition {
    api: Api,
    handle: WHV_PARTITION_HANDLE,
    free: Mutex<BTreeSet<u32>>,
    storage: storage::Pool,
    clock: OnceLock<clock::Domain>,
    control_free: parking_lot::Mutex<Vec<Arc<dyn trames_memory::HardwareStorage>>>,
}
// SAFETY: the native API supports independent vCPUs and cross-thread cancel.
// Mutable user/control bytes stay with each !Send Machine's original thread.
unsafe impl Send for Partition {}
unsafe impl Sync for Partition {}
impl Partition {
    fn shared() -> Result<Arc<Self>> {
        // WHP on this host permits one live partition per process. Keep that
        // partition for process lifetime; individual CPUs/RAM retire normally.
        static SHARED: OnceLock<Arc<Partition>> = OnceLock::new();
        static INITIALIZING: Mutex<()> = Mutex::new(());
        if let Some(partition) = SHARED.get() {
            return Ok(partition.clone());
        }
        let _initializing = INITIALIZING.lock().unwrap();
        if let Some(partition) = SHARED.get() {
            return Ok(partition.clone());
        }
        let api = Api::load()?;
        api.require_hypervisor()?;
        context::require_profile()?;
        let mut handle: WHV_PARTITION_HANDLE = 0;
        // SAFETY: initialized handle output; guard owns all subsequent failures.
        check(unsafe { api.create(&mut handle) }, "WHvCreatePartition")?;
        let partition = Arc::new(Partition {
            api,
            handle,
            free: Mutex::new((0..PROCESSORS).collect()),
            storage: storage::Pool::default(),
            clock: OnceLock::new(),
            control_free: Default::default(),
        });
        let set_property = |code, data: *const std::ffi::c_void, bytes| {
            // SAFETY: live partition before setup, exact property buffer.
            check(
                unsafe { partition.api.property(handle, code, data, bytes) },
                "WHvSetPartitionProperty",
            )
        };
        set_property(
            WHvPartitionPropertyCodeProcessorCount,
            (&PROCESSORS as *const u32).cast(),
            4,
        )?;
        let mut available = 0u64;
        let mut written = 0;
        let can_calibrate = unsafe {
            partition.api.capability(
                WHvCapabilityCodeExtendedVmExits,
                (&raw mut available).cast(),
                8,
                &mut written,
            )
        } >= 0
            && written == 8
            && available & 8 != 0;
        let exits = if can_calibrate { 9u64 } else { 1u64 };
        // RDTSC exits are enabled only for the unpublished bootstrap.
        // CPUID exits retain Runtime's explicit state-compatible feature profile.
        set_property(
            WHvPartitionPropertyCodeExtendedVmExits,
            (&exits as *const u64).cast(),
            8,
        )?;
        let cpuid: Vec<u32> = (0..=0x20)
            .chain(0x8000_0000..=0x8000_0020)
            .chain(0x4000_0000..=0x4000_0010)
            .collect();
        set_property(
            WHvPartitionPropertyCodeCpuidExitList,
            cpuid.as_ptr().cast(),
            (cpuid.len() * 4) as u32,
        )?;
        // SAFETY: configured cold partition, stable initialized RAM.
        check(unsafe { partition.api.setup(handle) }, "WHvSetupPartition")?;
        if can_calibrate {
            let domain = clock::Domain::calibrate(&partition);
            set_property(
                WHvPartitionPropertyCodeExtendedVmExits,
                (&1u64 as *const u64).cast(),
                8,
            )?;
            if let Ok(domain) = domain {
                let _ = partition.clock.set(domain);
            }
        }
        let _ = SHARED.set(partition.clone());
        Ok(partition)
    }
}
impl Drop for Partition {
    fn drop(&mut self) {
        // Only cold construction failures drop this process-owned partition.
        unsafe { self.api.delete(self.handle) };
    }
}
struct Processor {
    partition: Arc<Partition>,
    id: u32,
    gpa: u64,
    ram: ManuallyDrop<Ram>,
    mapped: bool,
    created: bool,
}
// SAFETY: only cancellation crosses threads. The complete processor lease,
// including its original control RAM and ID, survives every cancellation clone.
unsafe impl Send for Processor {}
unsafe impl Sync for Processor {}
impl Processor {
    fn new(partition: &Arc<Partition>) -> Result<Arc<Self>> {
        let ram = Ram::new()?;
        let id = partition
            .free
            .lock()
            .unwrap()
            .pop_first()
            .ok_or_else(|| Error("WHPX processor capacity exhausted".into()))?;
        let mut processor = Self {
            partition: partition.clone(),
            id,
            gpa: u64::from(id) * RAM_BYTES as u64,
            ram: ManuallyDrop::new(ram),
            mapped: false,
            created: false,
        };
        check(
            unsafe {
                partition.api.map(
                    partition.handle,
                    processor.ram.0.as_ptr().cast(),
                    processor.gpa,
                    RAM_BYTES as u64,
                    WHvMapGpaRangeFlagRead | WHvMapGpaRangeFlagWrite | WHvMapGpaRangeFlagExecute,
                )
            },
            "WHvMapGpaRange(control)",
        )?;
        processor.mapped = true;
        check(
            unsafe { partition.api.create_cpu(partition.handle, id, 0) },
            "WHvCreateVirtualProcessor",
        )?;
        processor.created = true;
        Ok(Arc::new(processor))
    }
}
impl Drop for Processor {
    fn drop(&mut self) {
        // Last lease excludes every run/cancel. On a native teardown failure,
        // retain both this RAM and the ID rather than permit dangling aliases.
        if self.created
            && unsafe {
                self.partition
                    .api
                    .delete_cpu(self.partition.handle, self.id)
            } < 0
        {
            return;
        }
        if self.mapped
            && unsafe {
                self.partition
                    .api
                    .unmap(self.partition.handle, self.gpa, RAM_BYTES as u64)
            } < 0
        {
            return;
        }
        unsafe {
            ManuallyDrop::drop(&mut self.ram);
        }
        self.partition.free.lock().unwrap().insert(self.id);
    }
}
#[derive(Clone)]
pub struct Cancellation(Arc<Processor>);
impl Cancellation {
    pub fn cancel(&self) -> Result<()> {
        // The retained original CPU ID cannot be recycled while this lives.
        check(
            unsafe {
                self.0
                    .partition
                    .api
                    .cancel(self.0.partition.handle, self.0.id, 0)
            },
            "WHvCancelRunVirtualProcessor",
        )
    }
}
struct Page {
    partition: Arc<Partition>,
    storage: Arc<dyn trames_memory::HardwareStorage>,
}
impl Drop for Page {
    fn drop(&mut self) {
        // Shared page-table retirement proves all walkers/TLBs stopped or
        // invalidated before returning control pages to this partition pool.
        self.partition
            .control_free
            .lock()
            .push(self.storage.clone());
    }
}
// SAFETY: retained initialized control storage, independent of a Processor.
// SharedTables uses aligned atomic descriptors; private Tables are stopped.
unsafe impl TablePage for Page {
    fn physical_address(&self) -> u64 {
        self.storage.physical_address()
    }
    fn pointer(&self) -> NonNull<u64> {
        NonNull::new(self.storage.pointer().cast()).unwrap()
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Permissions {
    pub write: bool,
    pub execute: bool,
}
impl Permissions {
    pub const RX: Self = Self {
        write: false,
        execute: true,
    };
    pub const RW: Self = Self {
        write: true,
        execute: false,
    };
    pub const READ: Self = Self {
        write: false,
        execute: false,
    };
}
#[derive(Debug)]
pub enum Exit {
    Syscall,
    Exception {
        vector: u64,
        error: u64,
        address: u64,
    },
    Canceled,
    Lease(u64),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Initial,
    Mailbox,
    User,
    // Trusted restore code uses private control RAM and has a full mailbox.
    // Mapping edits are legal; a partial live bank is not a task checkpoint.
    Monitor,
    Interrupted,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TlbFlush {
    None,
    Single(u64),
    Full,
}
impl TlbFlush {
    fn merge(self, next: Self) -> Self {
        match (self, next) {
            (Self::Full, _) | (_, Self::Full) => Self::Full,
            (Self::None, other) | (other, Self::None) => other,
            (Self::Single(a), Self::Single(b)) if a == b => Self::Single(a),
            _ => Self::Full,
        }
    }
}

/// Thread-affine native CPU and private monitor roots. Linux user bytes are
/// admitted and owned by Runtime HardwareStorage; fixture mappings stay private.
#[cfg(test)]
pub(super) struct AddressSpace(Tables<Page>);
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Event {
    Doorbell(u8),
    Exception {
        vector: u64,
        error: u64,
        address: u64,
    },
    Interrupted,
    Lease(u64),
}
pub(super) struct Events {
    pending: bool,
    unsupported: bool,
}
#[cfg(test)]
#[derive(Default)]
struct RegisterTraffic {
    gets: std::cell::Cell<u64>,
    sets: std::cell::Cell<u64>,
    get_registers: std::cell::Cell<u64>,
    set_registers: std::cell::Cell<u64>,
    get_ns: std::cell::Cell<u64>,
    set_ns: std::cell::Cell<u64>,
}
#[cfg(test)]
impl RegisterTraffic {
    fn clear(&self) {
        for cell in [
            &self.gets,
            &self.sets,
            &self.get_registers,
            &self.set_registers,
            &self.get_ns,
            &self.set_ns,
        ] {
            cell.set(0);
        }
    }
}
pub struct Machine {
    partition: Arc<Partition>,
    cpu: Arc<Processor>,
    tables: Tables<Page>,
    // Supervisor-only alias. Keep the PT itself alive independently of
    // retired user mappings until the stopped CPU invalidates the alias.
    fault_window: Option<Arc<Page>>,
    users: BTreeMap<u64, (Page, Permissions)>,
    stop: Stop,
    pending_io: Option<u64>,
    mailbox_exception: bool,
    loaded_context: std::cell::RefCell<Option<context::LoadedContext>>,
    xsave: Option<std::cell::RefCell<xsave::Buffer>>,
    processor: std::cell::Cell<Option<(u32, u32)>>,
    kernel_ready: std::cell::Cell<bool>,
    settled_event_proof: std::cell::Cell<bool>,
    // Last complete event snapshot was empty, and no host event writer has
    // intervened. Partition has no LAPIC/SynIC/device/NMI injector; Api exposes
    // no RequestInterrupt. Any future injection path must withdraw this fact.
    closed_event_sources: std::cell::Cell<bool>,
    #[cfg(test)]
    retired_spaces: Vec<AddressSpace>,
    tlb_pending: TlbFlush,
    tlb_inflight: TlbFlush,
    _owner: std::marker::PhantomData<Rc<()>>,
    #[cfg(test)]
    register_traffic: RegisterTraffic,
    #[cfg(test)]
    vnni_default: std::cell::Cell<Option<[u32; 4]>>,
    #[cfg(test)]
    memory_interrupt_after_native_return: bool,
}
impl Partition {
    fn control_page(self: &Arc<Self>) -> Result<Page> {
        let reused = self.control_free.lock().pop();
        let storage = match reused {
            Some(storage) => storage,
            None => self.page(None).map_err(|error| Error(error.to_string()))?,
        };
        // Unpublished or fully retired control page, with no hardware user.
        unsafe {
            std::ptr::write_bytes(storage.pointer(), 0, 4096);
        }
        Ok(Page {
            partition: self.clone(),
            storage,
        })
    }
}
fn page(cpu: &Arc<Processor>) -> Result<Page> {
    cpu.partition.control_page()
}
impl Machine {
    pub fn new() -> Result<Self> {
        let partition = Partition::shared()?;
        let cpu = Processor::new(&partition)?;
        let tables = Self::new_tables(&cpu)?;
        cpu.ram.put(0x10000, monitor::image());
        context::install_descriptors(&cpu.ram);
        let mut machine = Self {
            partition,
            cpu,
            tables,
            fault_window: None,
            users: BTreeMap::new(),
            stop: Stop::Initial,
            pending_io: None,
            mailbox_exception: false,
            loaded_context: std::cell::RefCell::new(None),
            xsave: None,
            processor: std::cell::Cell::new(None),
            kernel_ready: std::cell::Cell::new(false),
            settled_event_proof: std::cell::Cell::new(false),
            closed_event_sources: std::cell::Cell::new(false),
            #[cfg(test)]
            retired_spaces: Vec::new(),
            tlb_pending: TlbFlush::Full,
            tlb_inflight: TlbFlush::None,
            _owner: std::marker::PhantomData,
            #[cfg(test)]
            register_traffic: RegisterTraffic::default(),
            #[cfg(test)]
            vnni_default: std::cell::Cell::new(None),
            #[cfg(test)]
            memory_interrupt_after_native_return: false,
        };
        machine.configure()?;
        machine.cpu.ram.put(
            MAILBOX + monitor::TLB_PROTOCOL_OFFSET as usize,
            &monitor::TLB_PROTOCOL_VERSION.to_le_bytes(),
        );
        Ok(machine)
    }
    fn new_tables(cpu: &Arc<Processor>) -> Result<Tables<Page>> {
        // SAFETY: fresh private root; no CPU exists yet.
        let mut tables =
            unsafe { Tables::new(page(cpu)?, 36) }.map_err(|e| Error(e.to_string()))?;
        for (offset, physical, write, execute) in [
            (0, 0x10000, false, true),
            (0x5000, 0x5000, false, false),
            (0x6000, 0x6000, false, false),
            (0x7000, 0x7000, false, false),
            (0x8000, 0x8000, true, false),
            (0x9000, 0x9000, true, false),
            (0xb000, 0xb000, true, false),
        ] {
            // SAFETY: stopped unique root, no hardware walkers exist.
            unsafe {
                tables.map_supervisor(
                    monitor::VIRTUAL_BASE + offset,
                    cpu.gpa + physical,
                    write,
                    execute,
                    || page(cpu),
                )
            }
            .map_err(|e| Error(e.to_string()))?;
        }
        Ok(tables)
    }
    fn sync_shared_root(
        &mut self,
        tables: &trames_x86_64::shared_paging::SharedTables<Page>,
        version: &mut u64,
    ) -> Result<bool> {
        self.mapping_checkpoint()?;
        // This original CPU is stopped. Shared user descendants are retained
        // by Executor.current_space; high-half monitor entries never change.
        let changed = unsafe { tables.sync_root(self.tables.root_page(), version) };
        Ok(changed)
    }
    fn invalidate_shared(&mut self) -> Result<()> {
        // WHvRun has returned to this original owner. A same-value CR3 flush
        // is safe even inside a partially saved monitor; it alters no GPR/FP
        // state and the private supervisor mappings remain present.
        let _measurement = profile::enter("shared_tlb_flush");
        self.set64(WHvX64RegisterCr3, self.tables.root_address())?;
        self.tlb_pending = TlbFlush::None;
        self.tlb_inflight = TlbFlush::Full;
        self.cpu.ram.put(
            MAILBOX + monitor::TLB_MODE_OFFSET as usize,
            &0u64.to_le_bytes(),
        );
        self.after_flush();
        Ok(())
    }
    fn grant_window(&mut self, va: u64, pt: Arc<Page>) -> Result<()> {
        self.mapping_checkpoint()?;
        if !self
            .fault_window
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, &pt))
        {
            // SAFETY: stopped original CPU, fixed supervisor RW/NX leaf in
            // the monitor subtree. Revoke the previous translation before
            // releasing its lease. The monitor only changes marked PTEs.
            unsafe {
                self.tables.map_supervisor(
                    monitor::VIRTUAL_BASE + monitor::WINDOW_PT,
                    pt.physical_address(),
                    true,
                    false,
                    || page(&self.cpu),
                )
            }
            .map_err(|e| Error(e.to_string()))?;
            self.invalidate_shared()?;
            self.fault_window = Some(pt);
        }
        self.cpu.ram.put(
            MAILBOX + monitor::WINDOW_SLOT as usize,
            &((va >> 21) + 1).to_le_bytes(),
        );
        Ok(())
    }
    fn detach_shared(&mut self) -> Result<()> {
        self.cpu
            .ram
            .put(MAILBOX + monitor::WINDOW_SLOT as usize, &0u64.to_le_bytes());
        self.mapping_checkpoint()?;
        let root = self.tables.root_page().pointer();
        // SAFETY: stopped private root; clear only the shared user half. Flush
        // the original CPU before its final shared-mm lease can be dropped.
        for i in 0..256 {
            unsafe {
                (&*root.as_ptr().add(i).cast::<std::sync::atomic::AtomicU64>())
                    .store(0, std::sync::atomic::Ordering::Release);
            }
        }
        self.invalidate_shared()
    }
    #[cfg(test)]
    pub(super) fn new_address_space(&self) -> Result<AddressSpace> {
        Self::new_tables(&self.cpu).map(AddressSpace)
    }
    #[cfg(test)]
    pub(super) fn switch_address_space(&mut self, space: AddressSpace) -> Result<AddressSpace> {
        self.mutable_checkpoint()?;
        self.after_flush();
        self.set64(WHvX64RegisterCr3, space.0.root_address())?;
        self.tlb_pending = TlbFlush::Full;
        Ok(AddressSpace(std::mem::replace(&mut self.tables, space.0)))
    }
    #[cfg(test)]
    pub(super) fn retire_address_space(&mut self, space: AddressSpace) {
        self.after_flush();
        self.retired_spaces.push(space);
        self.tlb_pending = TlbFlush::Full;
    }
    fn retired_spaces_pending(&self) -> bool {
        #[cfg(test)]
        {
            !self.retired_spaces.is_empty()
        }
        #[cfg(not(test))]
        {
            false
        }
    }
    fn after_flush(&mut self) {
        // Only the trusted monitor clears this word, after executing the flush.
        // Reconcile BEFORE any table/root mutation, so an older acknowledgement
        // cannot free tables detached by a newer, still-unflushed edit.
        if self.tlb_inflight != TlbFlush::None
            && self
                .cpu
                .ram
                .word(MAILBOX + monitor::TLB_MODE_OFFSET as usize)
                == 0
        {
            let completed = std::mem::replace(&mut self.tlb_inflight, TlbFlush::None);
            if completed == TlbFlush::Full {
                let _measurement = profile::enter("tlb_ack_full");
                unsafe {
                    self.tables.after_flush();
                }
                #[cfg(test)]
                self.retired_spaces.clear();
            }
        }
    }
    fn prepare_tlb_entry(&mut self) {
        self.after_flush();
        let mut request = self.tlb_pending.merge(self.tlb_inflight);
        if self.tables.retired_pages() != 0 || self.retired_spaces_pending() {
            request = TlbFlush::Full;
        }
        let (mode, address, category) = match request {
            TlbFlush::None => (0u64, 0u64, "tlb_request_none"),
            TlbFlush::Single(va) => (1, va, "tlb_request_single"),
            TlbFlush::Full => (2, 0, "tlb_request_full"),
        };
        let _measurement = profile::enter(category);
        self.cpu.ram.put(
            MAILBOX + monitor::TLB_ADDRESS_OFFSET as usize,
            &address.to_le_bytes(),
        );
        self.cpu.ram.put(
            MAILBOX + monitor::TLB_MODE_OFFSET as usize,
            &mode.to_le_bytes(),
        );
        self.tlb_inflight = request;
        self.tlb_pending = TlbFlush::None;
    }
    fn edit_mapping(&mut self, address: u64, physical: Option<(u64, bool, bool)>) -> Result<()> {
        // The enclosing stopped owner has already reconciled old acknowledgments.
        // Non-present admissions need no flush, provided every preceding removal
        // remains in pending/inflight until invalidated (Intel SDM 5.10.4.3).
        let present = self.tables.contains_user(address);
        let large = self.tables.is_user_2m(address);
        let result = if let Some((gpa, write, execute)) = physical {
            unsafe {
                self.tables
                    .map_user(address, gpa, write, execute, || page(&self.cpu))
            }
            .map_err(|error| Error(error.to_string()))
        } else {
            unsafe {
                self.tables
                    .unmap_user_range(address, 4096, || page(&self.cpu))
            }
            .map(|_| ())
            .map_err(|error| Error(error.to_string()))
        };
        if present {
            self.tlb_pending = self.tlb_pending.merge(TlbFlush::Single(address));
        }
        // Includes table allocation rollback: detached parents stay retained.
        if large || self.tables.retired_pages() != 0 {
            self.tlb_pending = TlbFlush::Full;
        }
        result
    }
    pub fn cancellation(&self) -> Cancellation {
        Cancellation(self.cpu.clone())
    }
    fn mutable_checkpoint(&self) -> Result<()> {
        if matches!(self.stop, Stop::Initial | Stop::Mailbox) {
            Ok(())
        } else {
            Err(Error("operation needs a complete stopped mailbox; resume an interrupted monitor before switching state".into()))
        }
    }
    fn mapping_checkpoint(&self) -> Result<()> {
        if self.stop == Stop::User || self.stop == Stop::Monitor && self.closed_event_sources.get()
        {
            Ok(())
        } else {
            self.mutable_checkpoint()
        }
    }
    pub(super) fn clean_mapping_stop(&self) -> bool {
        self.closed_event_sources.get()
            && matches!(self.stop, Stop::Mailbox | Stop::User | Stop::Monitor)
    }
    pub(super) fn clean_user_stop(&self) -> bool {
        self.stop == Stop::User
    }
    pub(super) fn mailbox_stop(&self) -> bool {
        self.stop == Stop::Mailbox
    }
    pub(super) fn flush_user_tables(&mut self) -> Result<()> {
        self.mapping_checkpoint()?;
        self.after_flush();
        if self.tlb_pending != TlbFlush::None
            || self.tlb_inflight != TlbFlush::None
            || self.tables.retired_pages() != 0
            || self.retired_spaces_pending()
        {
            // Native probe proves same-value CR3 writes invalidate hot removed
            // and downgraded PTEs. This also covers a monitor interrupted after
            // its own flush point. No GPR/FP/TLS state is transported here.
            let _measurement = profile::enter("mm_tlb_flush");
            self.set64(WHvX64RegisterCr3, self.tables.root_address())?;
            self.tlb_pending = TlbFlush::None;
            self.tlb_inflight = TlbFlush::Full;
            self.cpu.ram.put(
                MAILBOX + monitor::TLB_MODE_OFFSET as usize,
                &0u64.to_le_bytes(),
            );
            self.after_flush();
        }
        Ok(())
    }
    pub fn map_page(&mut self, address: u64, bytes: &[u8], permissions: Permissions) -> Result<()> {
        self.mutable_checkpoint()?;
        self.after_flush();
        if address & 4095 != 0
            || address >= 1 << 47
            || bytes.len() > 4096
            || self.users.contains_key(&address)
        {
            return Err(Error("invalid, overlapping or oversized user page".into()));
        }
        let storage = page(&self.cpu)?;
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), storage.storage.pointer(), bytes.len());
        }
        self.edit_mapping(
            address,
            Some((
                storage.physical_address(),
                permissions.write,
                permissions.execute,
            )),
        )?;
        self.users.insert(address, (storage, permissions));
        Ok(())
    }
    /// Bind an admitted canonical Runtime page. The caller retains its storage
    /// while any execution can use this stopped root, matching TablePage's lease.
    #[cfg(test)]
    pub(super) fn map(&mut self, address: u64, physical: Option<(u64, bool, bool)>) -> Result<()> {
        self.mapping_checkpoint()?;
        self.after_flush();
        self.edit_mapping(address, physical)
    }
    /// Batch independent leaves under Runtime's uniform private RW proof.
    #[cfg(test)]
    pub(super) fn map_range(
        &mut self,
        address: u64,
        physical: Option<u64>,
        length: u64,
    ) -> Result<()> {
        self.mapping_checkpoint()?;
        self.after_flush();
        assert!(address.is_multiple_of(4096) && length.is_multiple_of(4096));
        let block = trames_x86_64::paging::BLOCK_SIZE;
        let present = self.tables.contains_user_range(address, length);
        let end = address
            .checked_add(length)
            .filter(|&end| end <= 1 << 47)
            .ok_or_else(|| Error("invalid user mapping range".into()))?;
        let large = (address & !(block - 1)..end)
            .step_by(block as usize)
            .any(|base| self.tables.is_user_2m(base));
        let result = if let Some(gpa) = physical {
            if address.is_multiple_of(block) && gpa.is_multiple_of(block) && length == block {
                unsafe {
                    self.tables
                        .map_user_2m(address, gpa, true, false, || page(&self.cpu))
                }
                .map_err(|error| Error(error.to_string()))
            } else {
                for offset in (0..length).step_by(4096) {
                    self.edit_mapping(address + offset, Some((gpa + offset, true, false)))?;
                }
                Ok(())
            }
        } else {
            unsafe {
                self.tables
                    .unmap_user_range(address, length, || page(&self.cpu))
            }
            .map(|_| ())
            .map_err(|error| Error(error.to_string()))
        };
        if present {
            self.tlb_pending = self.tlb_pending.merge(if length == 4096 {
                TlbFlush::Single(address)
            } else {
                TlbFlush::Full
            });
        }
        if large || self.tables.retired_pages() != 0 {
            self.tlb_pending = TlbFlush::Full;
        }
        result
    }
    pub fn read_user(&self, mut address: u64, output: &mut [u8]) -> Result<()> {
        self.mutable_checkpoint()?;
        if address
            .checked_add(output.len() as u64)
            .is_none_or(|end| end > 1 << 47)
        {
            return Err(Error("guest copy range overflow".into()));
        }
        for chunk in output.chunks_mut(4096) {
            // Split again when the initial address is unaligned.
            let mut done = 0;
            while done < chunk.len() {
                let base = address & !4095;
                let offset = (address & 4095) as usize;
                let count = (4096 - offset).min(chunk.len() - done);
                let (storage, _) = self
                    .users
                    .get(&base)
                    .ok_or_else(|| Error(format!("unmapped guest address {address:#x}")))?;
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        storage.storage.pointer().add(offset),
                        chunk[done..done + count].as_mut_ptr(),
                        count,
                    );
                }
                address += count as u64;
                done += count;
            }
        }
        Ok(())
    }
    pub fn run(&mut self) -> Result<Exit> {
        self.run_interruptible(None)
    }
    #[allow(non_upper_case_globals)] // Windows SDK constants.
    fn run_interruptible(&mut self, interrupt: Option<&deadline::Interrupt>) -> Result<Exit> {
        if self.stop == Stop::Failed {
            return Err(Error("cannot resume failed WHPX machine".into()));
        }
        // Direct users may run again without restore_user. Complete only that
        // accepted OUT here; normal executor restores replace RIP in one batch.
        // Guest execution can change every FP/TLS field; only a later complete
        // snapshot can repopulate this stopped-vCPU writeback cache.
        self.loaded_context.borrow_mut().take();
        self.kernel_ready.set(false);
        // A partial monitor interruption continues its existing command. A
        // complete/restarted mailbox merges any unacknowledged invalidation.
        self.after_flush();
        if matches!(self.stop, Stop::Initial | Stop::Mailbox) {
            self.prepare_tlb_entry();
        }
        let pending_io = self.pending_io.take();
        self.settled_event_proof.set(false);
        if let Some(next) = pending_io {
            if let Err(error) = self.set64(WHvX64RegisterRip, next) {
                self.stop = Stop::Failed;
                return Err(error);
            }
        }
        loop {
            let mut exit = WHV_RUN_VP_EXIT_CONTEXT::default();
            let status = if let Some(interrupt) = interrupt {
                let Some(running) = interrupt.enter_run() else {
                    // Preparation executed no guest instruction. Preserve this
                    // mailbox/user boundary when a stopped request won entry.
                    return Ok(Exit::Canceled);
                };
                let _measurement = profile::enter("run");
                self.stop = Stop::Failed;
                // SAFETY: same owner thread, sole admitted vCPU run, no RAM
                // borrows. Close admission before profiling/exit processing:
                // both happen while WHP has already stopped the processor.
                let status = unsafe {
                    (self.partition.api.run)(
                        self.partition.handle,
                        self.cpu.id,
                        (&raw mut exit).cast(),
                        size_of::<WHV_RUN_VP_EXIT_CONTEXT>() as u32,
                    )
                };
                drop(running);
                #[cfg(test)]
                if std::mem::take(&mut self.memory_interrupt_after_native_return) {
                    trames_execution::ExecutionInterrupt::request_memory_exit(interrupt);
                }
                status
            } else {
                self.stop = Stop::Failed;
                // SAFETY: same stopped owner contract; direct probe callers
                // have no scheduler admission token.
                unsafe {
                    self.partition.api.run(
                        self.partition.handle,
                        self.cpu.id,
                        (&raw mut exit).cast(),
                        size_of::<WHV_RUN_VP_EXIT_CONTEXT>() as u32,
                    )
                }
            };
            check(status, "WHvRunVirtualProcessor")?;
            match exit.ExitReason {
                WHvRunVpExitReasonX64IoPortAccess => {
                    // SAFETY: discriminant proves this union alternative.
                    let io = unsafe { exit.Anonymous.IoPortAccess };
                    let info = unsafe { io.AccessInfo.AsUINT32 };
                    let marker = io.Rax as u8;
                    let expected = match marker {
                        1 => monitor::VIRTUAL_BASE + 0x200,
                        2 => monitor::VIRTUAL_BASE + 0xa00,
                        _ => {
                            return Err(Error(format!(
                                "trusted monitor fault/unknown doorbell {marker:#x} at {:#x}",
                                exit.VpContext.Rip
                            )));
                        }
                    };
                    let length = exit.VpContext._bitfield & 15;
                    if exit.VpContext.Cs.Selector != 8
                        || exit.VpContext.Rip != expected
                        || io.PortNumber != 0xf4
                        || info != 3
                        || length != 2
                        || (io.InstructionByteCount != 0
                            && (io.InstructionByteCount < 2
                                || io.InstructionBytes[..2] != [0xe6, 0xf4]))
                    {
                        return Err(Error(format!(
                            "unaccepted WHPX OUT: rip={:#x} cs={:#x} port={:#x} access={info:#x} length={length} byte_count={} bytes={:02x?}",
                            exit.VpContext.Rip,
                            exit.VpContext.Cs.Selector,
                            io.PortNumber,
                            io.InstructionByteCount,
                            io.InstructionBytes
                        )));
                    }
                    // WHP may omit InstructionBytes for this scalar OUT. The
                    // accepted CPL0 RIP names our immutable RX monitor image.
                    // Retain its accepted continuation. A normal restore or
                    // internal fault resume replaces RIP, avoiding a second set.
                    self.pending_io = Some(expected + 2);
                    self.mailbox_exception = marker == 2;
                    self.stop = Stop::Mailbox;
                    // The immutable entry has reset RSP and cleared DF. SS may
                    // be a valid long-mode null kernel selector after a fault;
                    // RESUME needs a valid kernel stack, not canonical FLAGS=2.
                    self.kernel_ready.set(true);
                    // Exit flags alone omit PendingEvent/NmiMasked. Combine
                    // them with the closed host-event-source invariant: no NMI
                    // can mask delivery, no queued host event can appear, and
                    // the immutable monitor consumed synchronous exceptions
                    // before this OUT. Cancel injects no architectural event.
                    if self.closed_event_sources.get()
                        && closed_out_event_state(
                            unsafe { exit.VpContext.ExecutionState.AsUINT16 },
                            exit.VpContext.Rflags,
                        )
                    {
                        self.settled_event_proof.set(true);
                    }
                    self.after_flush();
                    if marker == 1 {
                        profile::syscall(self.cpu.ram.word(MAILBOX + 0xc8));
                    }
                    return Ok(if marker == 1 {
                        Exit::Syscall
                    } else {
                        Exit::Exception {
                            vector: self.cpu.ram.word(MAILBOX + 0xb8),
                            error: self.cpu.ram.word(MAILBOX + 0xa0),
                            address: self.cpu.ram.word(MAILBOX + 0xb0),
                        }
                    });
                }
                WHvRunVpExitReasonX64Cpuid => {
                    self.cpuid(&exit)?;
                    self.stop = self.stopped_location(&exit);
                }
                WHvRunVpExitReasonMemoryAccess => {
                    let memory = unsafe { exit.Anonymous.MemoryAccess };
                    if !self.partition.known_page(memory.Gpa) {
                        return Err(Error(format!(
                            "WHPX access to unowned GPA {:#x}",
                            memory.Gpa
                        )));
                    }
                    self.stop = Stop::Interrupted;
                    return Ok(Exit::Lease(memory.Gpa));
                }
                WHvRunVpExitReasonCanceled => {
                    self.stop = self.stopped_location(&exit);
                    return Ok(Exit::Canceled);
                }
                other => {
                    return Err(Error(format!(
                        "unexpected WHPX exit {other:#x} at {:#x} cs={:#x}",
                        exit.VpContext.Rip, exit.VpContext.Cs.Selector
                    )));
                }
            }
        }
    }
    fn stopped_location(&self, exit: &WHV_RUN_VP_EXIT_CONTEXT) -> Stop {
        let state = unsafe { exit.VpContext.ExecutionState.AsUINT16 };
        if self.closed_event_sources.get()
            && exit.VpContext.Cs.Selector == 0x33
            && state & 3 == 3
            && state & ((1 << 6) | (1 << 12)) == 0
        {
            Stop::User
        } else if self.closed_event_sources.get()
            && exit.VpContext.Cs.Selector == checkpoint::KERNEL_CS
            && state & 3 == 0
            && state & ((1 << 6) | (1 << 12)) == 0
            && checkpoint::location(exit.VpContext.Rip, checkpoint::KERNEL_CS)
                == Some(checkpoint::Location::Restoring)
        {
            // Continue this exact restore command without editing its live bank.
            // Saving/exception stops need normal event handling: pause may
            // relinquish TaskMemory custody, so it cannot finish then repair a fault
            // or dispatch a syscall with the old TaskMemory already gone.
            Stop::Monitor
        } else {
            Stop::Interrupted
        }
    }
    pub(super) fn event(&mut self) -> Result<Event> {
        self.event_with_interrupt(None)
    }
    fn event_interruptible(&mut self, interrupt: &deadline::Interrupt) -> Result<Event> {
        self.event_with_interrupt(Some(interrupt))
    }
    fn event_with_interrupt(&mut self, interrupt: Option<&deadline::Interrupt>) -> Result<Event> {
        Ok(match self.run_interruptible(interrupt)? {
            Exit::Syscall => Event::Doorbell(1),
            Exit::Exception {
                vector,
                error,
                address,
            } => Event::Exception {
                vector,
                error,
                address,
            },
            Exit::Canceled => Event::Interrupted,
            Exit::Lease(gpa) => Event::Lease(gpa),
        })
    }
    pub(super) fn restore(&mut self, state: &X86_64UserState) -> Result<()> {
        self.restore_user(state)
    }
    /// The authenticated exception shim has reset RSP and cleared DF; it has
    /// not touched FP/TLS. RESUME restores every user GPR/flag from the mailbox.
    pub(super) fn resume_from_mailbox(
        &mut self,
        logical_fault: (u64, u64, u64, u64),
    ) -> Result<()> {
        self.mutable_checkpoint()?;
        self.settled()?;
        // Keep internal shadow faults out of the original Linux last-trap/CR2
        // state. The next SYSCALL overwrites GPRs/orig_rax, not these fields.
        for (offset, value) in [
            (0xb8, logical_fault.0),
            (0xa0, logical_fault.1),
            (0xb0, logical_fault.2),
            (0xc8, logical_fault.3),
        ] {
            self.cpu.ram.put(MAILBOX + offset, &value.to_le_bytes());
        }
        self.set(
            &[WHvX64RegisterRip, WHvX64RegisterCr2],
            &[
                WHV_REGISTER_VALUE { Reg64: RESUME },
                WHV_REGISTER_VALUE {
                    Reg64: logical_fault.2,
                },
            ],
        )?;
        self.pending_io = None;
        Ok(())
    }
    pub(super) fn mailbox_pc(&self) -> u64 {
        self.cpu.ram.word(MAILBOX + 0x80)
    }
    pub(super) fn location(&self) -> Result<Option<trames_x86_64::checkpoint::Location>> {
        if self.stop == Stop::Mailbox && self.pending_io.is_some() {
            return Ok(Some(if self.mailbox_exception {
                trames_x86_64::checkpoint::Location::Exception
            } else {
                trames_x86_64::checkpoint::Location::Restoring
            }));
        }
        let values = self.get(&[WHvX64RegisterRip, WHvX64RegisterCs])?;
        Ok(trames_x86_64::checkpoint::location(
            unsafe { values[0].Reg64 },
            unsafe { values[1].Segment.Selector },
        ))
    }
    pub(super) fn events(&self) -> Result<Events> {
        let values = self.get(&[
            WHvRegisterPendingInterruption,
            WHvRegisterPendingEvent,
            WHvRegisterInterruptState,
        ])?;
        Ok(Self::events_from_values(&values))
    }
    fn events_from_values(values: &[WHV_REGISTER_VALUE]) -> Events {
        assert_eq!(values.len(), 3);
        let interruption = unsafe { values[0].Reg64 };
        let event = unsafe { values[1].Reg128.Dword[0] };
        let state = unsafe { values[2].Reg64 };
        let pending_interrupt = interruption & 1 != 0;
        let pending_event = event & 1 != 0;
        Events {
            pending: pending_interrupt || pending_event,
            unsupported: state != 0
                || pending_interrupt && (interruption >> 1) & 7 != 3
                || pending_event && (event >> 1) & 7 != 0,
        }
    }
    #[cfg(test)]
    fn root_address(&self) -> u64 {
        self.tables.root_address()
    }
    pub(super) fn debug_status(&self) -> u64 {
        self.cpu.ram.word(MAILBOX + 0xc0)
    }
    pub(super) fn capture(
        &mut self,
        location: trames_x86_64::checkpoint::Location,
    ) -> Result<X86_64UserState> {
        use trames_x86_64::checkpoint::Location;
        if location == Location::Saving {
            return Err(Error("incomplete native user save".into()));
        }
        // Each accepted location proves either a complete mailbox or live CPL3
        // registers. No table/memory assignment is permitted before this proof.
        self.stop = Stop::Mailbox;
        self.mailbox_exception = location == Location::Exception;
        let result = (|| {
            let mut state = self.checkpoint_at(location == Location::User)?;
            self.after_flush();
            state.trap = self.cpu.ram.word(MAILBOX + 0xb8);
            state.error_code = self.cpu.ram.word(MAILBOX + 0xa0);
            Ok(state)
        })();
        if result.is_err() {
            self.stop = Stop::Failed;
        }
        result
    }
    pub fn syscall_return(&mut self, value: u64) -> Result<()> {
        if self.stop != Stop::Mailbox {
            return Err(Error("syscall return requires an accepted mailbox".into()));
        }
        let continuation = match self.pending_io {
            Some(next) => next == RESUME,
            None => self.get64(WHvX64RegisterRip)? == RESUME,
        };
        if self.mailbox_exception || !continuation {
            return Err(Error(
                "syscall return requires its accepted continuation".into(),
            ));
        }
        self.cpu.ram.put(MAILBOX, &value.to_le_bytes());
        Ok(())
    }
    fn set(&self, names: &[WHV_REGISTER_NAME], values: &[WHV_REGISTER_VALUE]) -> Result<()> {
        assert_eq!(names.len(), values.len());
        self.loaded_context.borrow_mut().take();
        // Only writes to the captured bank invalidate its mailbox. CR3/RIP,
        // topology and event writes must preserve a pending monitor restore:
        // a cancellation can checkpoint it before FP/TLS reach hardware.
        if names.iter().any(|name| {
            [WHvX64RegisterFs, WHvX64RegisterGs, WHvX64RegisterCr2].contains(name)
                || (WHvX64RegisterXmm0..=WHvX64RegisterXmmControlStatus).contains(name)
        }) {
            self.cpu.ram.put(
                MAILBOX + monitor::CONTEXT_SAVED_OFFSET as usize,
                &0u64.to_le_bytes(),
            );
        }
        if names.iter().any(|name| {
            [
                WHvX64RegisterCs,
                WHvX64RegisterSs,
                WHvX64RegisterRsp,
                WHvX64RegisterRflags,
            ]
            .contains(name)
        }) {
            self.kernel_ready.set(false);
        }
        if names.iter().any(|name| {
            [
                WHvRegisterPendingInterruption,
                WHvRegisterPendingEvent,
                WHvRegisterInterruptState,
            ]
            .contains(name)
        }) {
            self.settled_event_proof.set(false);
            self.closed_event_sources.set(false);
        }
        #[cfg(test)]
        let measured = std::time::Instant::now();
        let result = unsafe {
            self.partition.api.set(
                self.partition.handle,
                self.cpu.id,
                names.as_ptr(),
                names.len() as u32,
                values.as_ptr(),
            )
        };
        #[cfg(test)]
        {
            let t = &self.register_traffic;
            t.sets.set(t.sets.get() + 1);
            t.set_registers
                .set(t.set_registers.get() + names.len() as u64);
            t.set_ns
                .set(t.set_ns.get() + measured.elapsed().as_nanos() as u64);
        }
        check(result, "WHvSetVirtualProcessorRegisters")
    }
    fn get(&self, names: &[WHV_REGISTER_NAME]) -> Result<Vec<WHV_REGISTER_VALUE>> {
        let mut values = vec![WHV_REGISTER_VALUE::default(); names.len()];
        #[cfg(test)]
        let measured = std::time::Instant::now();
        let result = unsafe {
            self.partition.api.get(
                self.partition.handle,
                self.cpu.id,
                names.as_ptr(),
                names.len() as u32,
                values.as_mut_ptr(),
            )
        };
        #[cfg(test)]
        {
            let t = &self.register_traffic;
            t.gets.set(t.gets.get() + 1);
            t.get_registers
                .set(t.get_registers.get() + names.len() as u64);
            t.get_ns
                .set(t.get_ns.get() + measured.elapsed().as_nanos() as u64);
        }
        check(result, "WHvGetVirtualProcessorRegisters")?;
        Ok(values)
    }
    fn set64(&self, name: WHV_REGISTER_NAME, value: u64) -> Result<()> {
        self.set(&[name], &[WHV_REGISTER_VALUE { Reg64: value }])
    }
    fn get64(&self, name: WHV_REGISTER_NAME) -> Result<u64> {
        Ok(unsafe { self.get(&[name])?[0].Reg64 })
    }
    fn cpuid(&self, exit: &WHV_RUN_VP_EXIT_CONTEXT) -> Result<()> {
        let input = unsafe { exit.Anonymous.CpuidAccess };
        #[cfg(test)]
        if input.Rax as u32 == 7 && input.Rcx as u32 == 1 {
            self.vnni_default.set(Some([
                input.DefaultResultRax as u32,
                input.DefaultResultRbx as u32,
                input.DefaultResultRcx as u32,
                input.DefaultResultRdx as u32,
            ]));
        }
        let (processor, count) = self.processor.get().unwrap_or((0, 1));
        let output = context::cpuid(
            input.Rax as u32,
            input.Rcx as u32,
            [
                input.DefaultResultRax as u32,
                input.DefaultResultRbx as u32,
                input.DefaultResultRcx as u32,
                input.DefaultResultRdx as u32,
            ],
            processor,
            count,
        )?;
        let length = exit.VpContext._bitfield & 15;
        if length != 2 {
            return Err(Error("invalid WHPX CPUID instruction length".into()));
        }
        self.set(
            &[
                WHvX64RegisterRax,
                WHvX64RegisterRbx,
                WHvX64RegisterRcx,
                WHvX64RegisterRdx,
                WHvX64RegisterRip,
            ],
            &[
                WHV_REGISTER_VALUE {
                    Reg64: output[0].into(),
                },
                WHV_REGISTER_VALUE {
                    Reg64: output[1].into(),
                },
                WHV_REGISTER_VALUE {
                    Reg64: output[2].into(),
                },
                WHV_REGISTER_VALUE {
                    Reg64: output[3].into(),
                },
                WHV_REGISTER_VALUE {
                    Reg64: exit.VpContext.Rip + 2,
                },
            ],
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_cancel_before_run_is_retained_until_the_next_entry() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let mut machine = Machine::new().unwrap();
        machine
            .map_page(0x400000, &[0xeb, 0xfe], Permissions::RX)
            .unwrap();
        machine
            .restore_user(&X86_64UserState::for_exec(0x400000, 0x701000))
            .unwrap();
        machine.cancellation().cancel().unwrap();
        let cancellation = machine.cancellation();
        let watchdog_fired = Arc::new(AtomicBool::new(false));
        let fired = watchdog_fired.clone();
        let watchdog = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            fired.store(true, Relaxed);
            cancellation.cancel().unwrap();
        });
        let exit = machine.run().unwrap();
        let needed_watchdog = watchdog_fired.load(Relaxed);
        watchdog.join().unwrap();
        assert!(matches!(exit, Exit::Canceled));
        assert!(!needed_watchdog, "cancel before native entry was lost");
    }

    #[test]
    fn native_stores_update_the_original_runtime_page_and_its_retained_pin() {
        use trames_memory::{Access, CpuMemory, Memory, Permissions as GuestPermissions};
        let mut machine = Machine::new().unwrap();
        let mut memory = Memory::default();
        memory.map(0x400000, 4096, GuestPermissions::RW).unwrap();
        memory.map(0x600000, 4096, GuestPermissions::RW).unwrap();
        let tag = 0x71ab_2345_6789_cdefu64;
        let mut code = vec![0x49, 0xbc];
        code.extend_from_slice(&tag.to_le_bytes());
        code.extend_from_slice(&[0x48, 0xbb]);
        code.extend_from_slice(&0x600000u64.to_le_bytes());
        code.extend_from_slice(&[0x4c, 0x89, 0x23, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
        memory.write(0x400000, &code).unwrap();
        memory
            .protect(0x400000, 4096, GuestPermissions::RX)
            .unwrap();
        let pin = memory.pin_rw(0x600000, 8).unwrap();
        pin.write(0, b"original").unwrap();
        memory.prepare_hardware().unwrap();

        let view = memory.task_memory().unwrap();

        let mut owners = Vec::new();
        let mut data_write = None;
        for (address, access) in [(0x400000, Access::Execute), (0x600000, Access::Write)] {
            // SAFETY: the partition retains every admitted owner until teardown.
            let admission = unsafe {
                view.mm().hosted_root().resolve_hosted(
                    &view.fault(),
                    address,
                    access,
                    |bytes| machine.partition.page(bytes),
                    |mapping| machine.partition.import(mapping),
                )
            }
            .unwrap();
            if address == 0x600000 {
                data_write = admission.write;
            }
            let storage = admission.owner;
            let info = admission.info;
            machine
                .map(
                    address,
                    Some((
                        storage.physical_address(),
                        info.writable,
                        info.permissions.execute,
                    )),
                )
                .unwrap();
            owners.push(storage);
        }
        machine
            .restore_user(&X86_64UserState::for_exec(0x400000, 0x701000))
            .unwrap();
        assert!(matches!(machine.run().unwrap(), Exit::Syscall));
        view.mm()
            .hosted_root()
            .publish_dirty(&data_write.unwrap())
            .unwrap();
        assert_eq!(pin.read(0, 8).unwrap(), tag.to_le_bytes());
        let mut bytes = [0; 8];
        view.read(0x600000, &mut bytes).unwrap();
        assert_eq!(bytes, tag.to_le_bytes());
        drop(view);
        memory.publish_joined().unwrap();
        memory.read(0x600000, &mut bytes).unwrap();
        assert_eq!(bytes, tag.to_le_bytes());
        drop(machine);
        drop(owners);
    }

    #[test]
    fn independent_native_workers_share_one_partition_without_sharing_user_ram() {
        let start = Arc::new(std::sync::Barrier::new(4));
        let workers: Vec<_> = (0..4u64)
            .map(|worker| {
                let start = start.clone();
                std::thread::spawn(move || -> Result<()> {
                    let machine = Machine::new();
                    start.wait();
                    let mut machine = machine?;
                    let tag = 0x7123_4567_0000_0000 | worker;
                    let mut code = vec![0x49, 0xbc]; // movabs r12, tag
                    code.extend_from_slice(&tag.to_le_bytes());
                    code.extend_from_slice(&[0x48, 0xbb]); // movabs rbx, 0x600000
                    code.extend_from_slice(&0x600000u64.to_le_bytes());
                    code.extend_from_slice(&[0x4c, 0x89, 0x23, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
                    machine.map_page(0x400000, &code, Permissions::RX)?;
                    machine.map_page(0x600000, &[], Permissions::RW)?;
                    machine.map_page(0x700000, &[], Permissions::RW)?;
                    machine.restore_user(&X86_64UserState::for_exec(0x400000, 0x701000))?;
                    if !matches!(machine.run()?, Exit::Syscall) {
                        return Err(Error("worker missed syscall".into()));
                    }
                    let state = machine.checkpoint_user()?;
                    if state.regs.r12 != tag || state.orig_rax != 39 {
                        return Err(Error("another worker replaced registers".into()));
                    }
                    let mut bytes = [0; 8];
                    machine.read_user(0x600000, &mut bytes)?;
                    if u64::from_le_bytes(bytes) != tag {
                        return Err(Error("another worker replaced native RAM".into()));
                    }
                    Ok(())
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap().unwrap();
        }
    }
}

/// Exact present WHP long-mode CPL0 profile, no debug/interruption/shadow bits.
/// CR0.AM is irrelevant in CPL0. Unknown/reserved execution bits fall back to a
/// complete event-register observation. Intel clears TF on exception entry and
/// SFMASK clears it on SYSCALL; CLD precedes both immutable OUT instructions.
fn closed_out_event_state(execution: u16, rflags: u64) -> bool {
    execution & !0x08 == 0x14 && rflags & 0x500 == 0
}

#[cfg(test)]
mod mailbox_probe;

#[cfg(test)]
mod doorbell_probe;
