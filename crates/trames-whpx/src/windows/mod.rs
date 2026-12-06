// SPDX-License-Identifier: GPL-3.0-or-later
mod api;
mod context;
use self::api::{check, Api};
use crate::{Error, Result};
use std::{
    collections::BTreeMap,
    mem::{size_of, ManuallyDrop},
    ptr::NonNull,
    rc::Rc,
    sync::Arc,
};
use trames_execution::{X86_64Registers, X86_64UserState};
use trames_x86_64::{
    monitor,
    paging::{TablePage, Tables},
};
use windows_sys::Win32::System::{Hypervisor::*, Memory::*};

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
    ram: ManuallyDrop<Ram>,
}
// SAFETY: the only cross-thread operation is WHvCancelRunVirtualProcessor,
// explicitly supported by WHP. RAM accesses and all CPU/table operations stay
// on the !Send Machine's owner thread. Last-owner destruction is exclusive.
unsafe impl Send for Partition {}
unsafe impl Sync for Partition {}
impl Drop for Partition {
    fn drop(&mut self) {
        // SAFETY: no live Machine/vCPU/table owner remains. Cancellation retains
        // this exact partition, so numeric/handle reuse cannot retarget it.
        if unsafe { (self.api.delete)(self.handle) } >= 0 {
            unsafe { ManuallyDrop::drop(&mut self.ram) };
        }
        // If Windows rejects destruction, retain its RAM rather than let a
        // surviving mapping access freed host storage. This is a failure leak.
    }
}
#[derive(Clone)]
pub struct Cancellation(Arc<Partition>);
impl Cancellation {
    pub fn cancel(&self) -> Result<()> {
        // SAFETY: retained original partition, supported cross-thread API.
        check(
            unsafe { (self.0.api.cancel)(self.0.handle, 0, 0) },
            "WHvCancelRunVirtualProcessor",
        )
    }
}
struct Page {
    partition: Arc<Partition>,
    at: usize,
}
// SAFETY: distinct bump-allocated 4KiB pages in retained initialized RAM.
// Tables are private to a stopped Machine and are never recycled while live.
unsafe impl TablePage for Page {
    fn physical_address(&self) -> u64 {
        self.at as u64
    }
    fn pointer(&self) -> NonNull<u64> {
        // SAFETY: allocator checked this aligned complete page.
        unsafe { NonNull::new_unchecked(self.partition.ram.0.as_ptr().add(self.at).cast()) }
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
    tables: Tables<Page>,
    next: usize,
    users: BTreeMap<u64, (usize, Permissions)>,
    stop: Stop,
    _owner: std::marker::PhantomData<Rc<()>>,
}
fn page(partition: &Arc<Partition>, next: &mut usize) -> Result<Page> {
    if *next > RAM_BYTES - 4096 {
        return Err(Error("bounded WHPX RAM exhausted".into()));
    }
    let at = *next;
    *next += 4096;
    Ok(Page {
        partition: partition.clone(),
        at,
    })
}
impl Machine {
    pub fn new() -> Result<Self> {
        let api = Api::load()?;
        api.require_hypervisor()?;
        context::require_profile()?;
        let ram = Ram::new()?;
        let mut handle: WHV_PARTITION_HANDLE = 0;
        // SAFETY: initialized handle output; guard owns all subsequent failures.
        check(unsafe { (api.create)(&mut handle) }, "WHvCreatePartition")?;
        let partition = Arc::new(Partition {
            api,
            handle,
            ram: ManuallyDrop::new(ram),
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
            (&1u32 as *const u32).cast(),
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
        check(
            unsafe {
                (partition.api.map)(
                    handle,
                    partition.ram.0.as_ptr().cast(),
                    0,
                    RAM_BYTES as u64,
                    WHvMapGpaRangeFlagRead | WHvMapGpaRangeFlagWrite | WHvMapGpaRangeFlagExecute,
                )
            },
            "WHvMapGpaRange",
        )?;
        let mut next = CONTROL_END;
        // SAFETY: fresh private root; no CPU exists yet.
        let mut tables = unsafe { Tables::new(page(&partition, &mut next)?, 36) }
            .map_err(|e| Error(e.to_string()))?;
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
                    physical,
                    write,
                    execute,
                    || page(&partition, &mut next),
                )
            }
            .map_err(|e| Error(e.to_string()))?;
        }
        partition.ram.put(0x10000, monitor::image());
        context::install_descriptors(&partition.ram);
        check(
            unsafe { (partition.api.create_cpu)(handle, 0, 0) },
            "WHvCreateVirtualProcessor",
        )?;
        let mut machine = Self {
            partition,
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
        Cancellation(self.partition.clone())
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
        let storage = page(&self.partition, &mut self.next)?;
        let at = storage.at;
        self.partition.ram.put(at, bytes);
        // SAFETY: all hardware users stopped at accepted checkpoint. Pages
        // remain in this partition's monotonic arena until partition deletion.
        // The shared monitor reloads CR3 before every subsequent user entry.
        unsafe {
            self.tables.map_user(
                address,
                at as u64,
                permissions.write,
                permissions.execute,
                || page(&self.partition, &mut self.next),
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
                self.partition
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
                        0,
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
                            vector: self.partition.ram.word(MAILBOX + 0xb8),
                            error: self.partition.ram.word(MAILBOX + 0xa0),
                            address: self.partition.ram.word(MAILBOX + 0xb0),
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
        self.partition.ram.put(MAILBOX, &value.to_le_bytes());
        Ok(())
    }
    fn set(&self, names: &[WHV_REGISTER_NAME], values: &[WHV_REGISTER_VALUE]) -> Result<()> {
        assert_eq!(names.len(), values.len());
        check(
            unsafe {
                (self.partition.api.set)(
                    self.partition.handle,
                    0,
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
                    0,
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
impl Drop for Machine {
    fn drop(&mut self) {
        // SAFETY: !Send owning thread, no run in progress. Partition and all
        // mapped storage survive until every table/cancellation owner retires.
        unsafe { (self.partition.api.delete_cpu)(self.partition.handle, 0) };
    }
}
