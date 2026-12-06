// SPDX-License-Identifier: GPL-3.0-or-later
mod api;
mod context;
use self::api::{check, Api};
use crate::{Error, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::{size_of, ManuallyDrop},
    ptr::NonNull,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
};
use trames_execution::{X86_64Registers, X86_64UserState};
use trames_x86_64::{
    monitor,
    paging::{TablePage, Tables},
};
use windows_sys::Win32::System::{Hypervisor::*, Memory::*};

const PROCESSORS: u32 = 64;
const RAM_BYTES: usize = 16 * 1024 * 1024;
const MAILBOX: usize = 0x8000;
const CONTROL_END: usize = 0x20000;
pub(super) const RESUME: u64 = monitor::VIRTUAL_BASE + monitor::RESUME_OFFSET;

pub fn probe() -> Result<String> {
    let api = Api::load()?;
    api.require_hypervisor()?;
    context::require_profile()?;
    Ok("Windows x86_64; WHPX available; Runtime LP64 x87/SSE2 profile".into())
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
        check(unsafe { (api.create)(&mut handle) }, "WHvCreatePartition")?;
        let partition = Arc::new(Partition {
            api,
            handle,
            free: Mutex::new((0..PROCESSORS).collect()),
        });
        let set_property = |code, data: *const std::ffi::c_void, bytes| {
            // SAFETY: live partition before setup, exact property buffer.
            check(
                unsafe { (partition.api.property)(handle, code, data, bytes) },
                "WHvSetPartitionProperty",
            )
        };
        set_property(
            WHvPartitionPropertyCodeProcessorCount,
            (&PROCESSORS as *const u32).cast(),
            4,
        )?;
        // CPUID exits are handled with Runtime's existing conservative profile.
        set_property(
            WHvPartitionPropertyCodeExtendedVmExits,
            (&1u64 as *const u64).cast(), // WHV_EXTENDED_VM_EXITS.X64CpuidExit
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
        check(
            unsafe { (partition.api.setup)(handle) },
            "WHvSetupPartition",
        )?;
        let _ = SHARED.set(partition.clone());
        Ok(partition)
    }
}
impl Drop for Partition {
    fn drop(&mut self) {
        // Only cold construction failures drop this process-owned partition.
        unsafe { (self.api.delete)(self.handle) };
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
                (partition.api.map)(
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
            unsafe { (partition.api.create_cpu)(partition.handle, id, 0) },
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
            && unsafe { (self.partition.api.delete_cpu)(self.partition.handle, self.id) } < 0
        {
            return;
        }
        if self.mapped
            && unsafe {
                (self.partition.api.unmap)(self.partition.handle, self.gpa, RAM_BYTES as u64)
            } < 0
        {
            return;
        }
        unsafe { ManuallyDrop::drop(&mut self.ram) };
        self.partition.free.lock().unwrap().insert(self.id);
    }
}
#[derive(Clone)]
pub struct Cancellation(Arc<Processor>);
impl Cancellation {
    pub fn cancel(&self) -> Result<()> {
        // The retained original CPU ID cannot be recycled while this lives.
        check(
            unsafe { (self.0.partition.api.cancel)(self.0.partition.handle, self.0.id, 0) },
            "WHvCancelRunVirtualProcessor",
        )
    }
}
struct Page {
    cpu: Arc<Processor>,
    at: usize,
}
// SAFETY: distinct bump-allocated pages in the original CPU's retained RAM.
unsafe impl TablePage for Page {
    fn physical_address(&self) -> u64 {
        self.cpu.gpa + self.at as u64
    }
    fn pointer(&self) -> NonNull<u64> {
        unsafe { NonNull::new_unchecked(self.cpu.ram.0.as_ptr().add(self.at).cast()) }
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
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Initial,
    Mailbox,
    Interrupted,
    Failed,
}

/// Bounded bring-up machine, not a replacement Memory implementation. The
/// full session backend will bind canonical Runtime HardwareStorage pages.
pub struct Machine {
    partition: Arc<Partition>,
    cpu: Arc<Processor>,
    tables: Tables<Page>,
    next: usize,
    users: BTreeMap<u64, (usize, Permissions)>,
    stop: Stop,
    _owner: std::marker::PhantomData<Rc<()>>,
}
fn page(cpu: &Arc<Processor>, next: &mut usize) -> Result<Page> {
    if *next > RAM_BYTES - 4096 {
        return Err(Error("bounded WHPX RAM exhausted".into()));
    }
    let at = *next;
    *next += 4096;
    Ok(Page {
        cpu: cpu.clone(),
        at,
    })
}
impl Machine {
    pub fn new() -> Result<Self> {
        let partition = Partition::shared()?;
        let cpu = Processor::new(&partition)?;
        let mut next = CONTROL_END;
        // SAFETY: fresh private root; no CPU exists yet.
        let mut tables =
            unsafe { Tables::new(page(&cpu, &mut next)?, 36) }.map_err(|e| Error(e.to_string()))?;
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
                    || page(&cpu, &mut next),
                )
            }
            .map_err(|e| Error(e.to_string()))?;
        }
        cpu.ram.put(0x10000, monitor::image());
        context::install_descriptors(&cpu.ram);
        let mut machine = Self {
            partition,
            cpu,
            tables,
            next,
            users: BTreeMap::new(),
            stop: Stop::Initial,
            _owner: std::marker::PhantomData,
        };
        machine.configure()?;
        Ok(machine)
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
    pub fn map_page(&mut self, address: u64, bytes: &[u8], permissions: Permissions) -> Result<()> {
        self.mutable_checkpoint()?;
        if address & 4095 != 0
            || address >= 1 << 47
            || bytes.len() > 4096
            || self.users.contains_key(&address)
        {
            return Err(Error("invalid, overlapping or oversized user page".into()));
        }
        let storage = page(&self.cpu, &mut self.next)?;
        let at = storage.at;
        self.cpu.ram.put(at, bytes);
        // SAFETY: all hardware users stopped at accepted checkpoint. Pages
        // remain in this partition's monotonic arena until partition deletion.
        // The shared monitor reloads CR3 before every subsequent user entry.
        unsafe {
            self.tables.map_user(
                address,
                self.cpu.gpa + at as u64,
                permissions.write,
                permissions.execute,
                || page(&self.cpu, &mut self.next),
            )
        }
        .map_err(|e| Error(e.to_string()))?;
        self.users.insert(address, (at, permissions));
        Ok(())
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
                let (at, _) = self
                    .users
                    .get(&base)
                    .ok_or_else(|| Error(format!("unmapped guest address {address:#x}")))?;
                self.cpu
                    .ram
                    .copy(at + offset, &mut chunk[done..done + count]);
                address += count as u64;
                done += count;
            }
        }
        Ok(())
    }
    #[allow(non_upper_case_globals)] // Windows SDK constants.
    pub fn run(&mut self) -> Result<Exit> {
        if self.stop == Stop::Failed {
            return Err(Error("cannot resume failed WHPX machine".into()));
        }
        self.stop = Stop::Failed;
        loop {
            let mut exit = WHV_RUN_VP_EXIT_CONTEXT::default();
            // SAFETY: same owner thread, sole vCPU run, no live RAM borrows.
            check(
                unsafe {
                    (self.partition.api.run)(
                        self.partition.handle,
                        self.cpu.id,
                        (&raw mut exit).cast(),
                        size_of::<WHV_RUN_VP_EXIT_CONTEXT>() as u32,
                    )
                },
                "WHvRunVirtualProcessor",
            )?;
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
                            )))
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
                        return Err(Error(format!("unaccepted WHPX OUT: rip={:#x} cs={:#x} port={:#x} access={info:#x} length={length} byte_count={} bytes={:02x?}", exit.VpContext.Rip, exit.VpContext.Cs.Selector, io.PortNumber, io.InstructionByteCount, io.InstructionBytes)));
                    }
                    // WHP may omit InstructionBytes for this scalar OUT. The
                    // accepted CPL0 RIP names our immutable RX monitor image.
                    // WHP exits before the instruction. Unlike KVM, advancing
                    // RIP explicitly completes this accepted scalar OUT.
                    self.set64(WHvX64RegisterRip, expected + 2)?;
                    self.stop = Stop::Mailbox;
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
                WHvRunVpExitReasonX64Cpuid => self.cpuid(&exit)?,
                WHvRunVpExitReasonCanceled => {
                    self.stop = Stop::Interrupted;
                    return Ok(Exit::Canceled);
                }
                other => {
                    return Err(Error(format!(
                        "unexpected WHPX exit {other:#x} at {:#x} cs={:#x}",
                        exit.VpContext.Rip, exit.VpContext.Cs.Selector
                    )))
                }
            }
        }
    }
    pub fn syscall_return(&mut self, value: u64) -> Result<()> {
        if self.stop != Stop::Mailbox {
            return Err(Error("syscall return requires an accepted mailbox".into()));
        }
        if self.get64(WHvX64RegisterRip)? != RESUME {
            return Err(Error(
                "syscall return requires its accepted continuation".into(),
            ));
        }
        self.cpu.ram.put(MAILBOX, &value.to_le_bytes());
        Ok(())
    }
    fn set(&self, names: &[WHV_REGISTER_NAME], values: &[WHV_REGISTER_VALUE]) -> Result<()> {
        assert_eq!(names.len(), values.len());
        check(
            unsafe {
                (self.partition.api.set)(
                    self.partition.handle,
                    self.cpu.id,
                    names.as_ptr(),
                    names.len() as u32,
                    values.as_ptr(),
                )
            },
            "WHvSetVirtualProcessorRegisters",
        )
    }
    fn get(&self, names: &[WHV_REGISTER_NAME]) -> Result<Vec<WHV_REGISTER_VALUE>> {
        let mut values = vec![WHV_REGISTER_VALUE::default(); names.len()];
        check(
            unsafe {
                (self.partition.api.get)(
                    self.partition.handle,
                    self.cpu.id,
                    names.as_ptr(),
                    names.len() as u32,
                    values.as_mut_ptr(),
                )
            },
            "WHvGetVirtualProcessorRegisters",
        )?;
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
        let output = context::cpuid(input.Rax as u32, input.Rcx as u32)?;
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
