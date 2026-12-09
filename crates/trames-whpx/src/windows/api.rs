// SPDX-License-Identifier: GPL-3.0-or-later
//! Resolve WHP only when a backend is requested. Help/version remain usable
//! when the Windows Hypervisor Platform optional component is absent.
use crate::{Error, Result};
use std::{ffi::c_void, mem::size_of};
use windows_sys::{
    core::HRESULT,
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::{
            Hypervisor::*,
            LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
        },
    },
};

// WinHvPlatformDefs.h declares WHV_UINT128 with DECLSPEC_ALIGN(16), which
// propagates to WHV_REGISTER_VALUE. windows-sys 0.61.2 loses that alignment
// (win32metadata#2278). Passing its 8-aligned stack arrays can fault inside
// WHvSetVirtualProcessorRegisters in optimized builds. Keep the exact 16-byte
// union representation and SDK member types, without copying register batches.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
#[allow(non_snake_case)]
pub(super) union RegisterValue {
    pub Reg128: WHV_UINT128,
    pub Reg64: u64,
    pub Segment: WHV_X64_SEGMENT_REGISTER,
    pub Table: WHV_X64_TABLE_REGISTER,
}
impl Default for RegisterValue {
    fn default() -> Self {
        Self {
            Reg128: WHV_UINT128 { Dword: [0; 4] },
        }
    }
}
const _: () = {
    assert!(size_of::<WHV_REGISTER_VALUE>() == 16);
    assert!(size_of::<RegisterValue>() == size_of::<WHV_REGISTER_VALUE>());
    assert!(std::mem::align_of::<RegisterValue>() == 16);
};

pub(super) fn check(status: HRESULT, operation: &str) -> Result<()> {
    if status < 0 {
        Err(Error(format!(
            "{operation}: HRESULT 0x{:08x}",
            status as u32
        )))
    } else {
        Ok(())
    }
}
struct Module(HMODULE);
// SAFETY: module handles and immutable function pointers are process-wide.
unsafe impl Send for Module {}
unsafe impl Sync for Module {}
impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: exactly one successful LoadLibraryExW reference.
        unsafe { FreeLibrary(self.0) };
    }
}

type GetState = unsafe extern "system" fn(
    WHV_PARTITION_HANDLE,
    u32,
    WHV_VIRTUAL_PROCESSOR_STATE_TYPE,
    *mut c_void,
    u32,
    *mut u32,
) -> HRESULT;
type SetState = unsafe extern "system" fn(
    WHV_PARTITION_HANDLE,
    u32,
    WHV_VIRTUAL_PROCESSOR_STATE_TYPE,
    *const c_void,
    u32,
) -> HRESULT;
type GetXsave =
    unsafe extern "system" fn(WHV_PARTITION_HANDLE, u32, *mut c_void, u32, *mut u32) -> HRESULT;
type SetXsave = unsafe extern "system" fn(WHV_PARTITION_HANDLE, u32, *const c_void, u32) -> HRESULT;

/// Both generations are public WHP APIs. Availability never raises the baseline
/// backend's Windows version requirement; absent XSAVE keeps its FXSAVE profile.
pub(super) enum XsaveApi {
    State { read: GetState, write: SetState },
    Legacy { read: GetXsave, write: SetXsave },
}
impl XsaveApi {
    unsafe fn load(module: HMODULE) -> Option<Self> {
        macro_rules! resolve {
            ($name:literal, $ty:ty) => {{
                // SAFETY: exact public SDK prototype; Api owns the DLL lease.
                unsafe { GetProcAddress(module, concat!($name, "\0").as_ptr()) }.map(|p| unsafe {
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(p)
                })
            }};
        }
        if let (Some(read), Some(write)) = (
            resolve!("WHvGetVirtualProcessorState", GetState),
            resolve!("WHvSetVirtualProcessorState", SetState),
        ) {
            return Some(Self::State { read, write });
        }
        match (
            resolve!("WHvGetVirtualProcessorXsaveState", GetXsave),
            resolve!("WHvSetVirtualProcessorXsaveState", SetXsave),
        ) {
            (Some(read), Some(write)) => Some(Self::Legacy { read, write }),
            _ => None,
        }
    }
    pub unsafe fn get(
        &self,
        partition: WHV_PARTITION_HANDLE,
        cpu: u32,
        buffer: *mut c_void,
        size: u32,
        written: *mut u32,
    ) -> HRESULT {
        let _measurement = super::profile::enter("get_xsave");
        // SAFETY: forwards the original stopped-vCPU and writable-buffer contract.
        unsafe {
            match self {
                Self::State { read, .. } => read(
                    partition,
                    cpu,
                    WHvVirtualProcessorStateTypeXsaveState,
                    buffer,
                    size,
                    written,
                ),
                Self::Legacy { read, .. } => read(partition, cpu, buffer, size, written),
            }
        }
    }
    pub unsafe fn set(
        &self,
        partition: WHV_PARTITION_HANDLE,
        cpu: u32,
        buffer: *const c_void,
        size: u32,
    ) -> HRESULT {
        let _measurement = super::profile::enter("set_xsave");
        // SAFETY: forwards the original stopped-vCPU and complete-buffer contract.
        unsafe {
            match self {
                Self::State { write, .. } => write(
                    partition,
                    cpu,
                    WHvVirtualProcessorStateTypeXsaveState,
                    buffer,
                    size,
                ),
                Self::Legacy { write, .. } => write(partition, cpu, buffer, size),
            }
        }
    }
}

macro_rules! api {
    ($($field:ident: $export:literal ($($name:ident: $arg:ty),*) ),* $(,)?) => {
        pub(super) struct Api {
            $(pub $field: unsafe extern "system" fn($($arg),*) -> HRESULT,)*
            pub xsave: Option<XsaveApi>,
            _module: Module,
        }
        impl Api {
            $(
                pub unsafe fn $field(&self, $($name: $arg),*) -> HRESULT {
                    let _measurement = super::profile::enter(stringify!($field));
                    // SAFETY: forwards the caller's original SDK pointer/handle contract.
                    unsafe { (self.$field)($($name),*) }
                }
            )*
            pub fn load() -> Result<Self> {
                let name: Vec<u16> = "WinHvPlatform.dll\0".encode_utf16().collect();
                // SAFETY: terminated UTF-16 name, system directory only.
                let handle = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
                if handle.is_null() {
                    return Err(Error(format!("load WinHvPlatform.dll: {}; enable Windows Hypervisor Platform and reboot", std::io::Error::last_os_error())));
                }
                let module = Module(handle);
                $(
                    // SAFETY: exported Windows ABI signatures match the SDK's
                    // windows-sys definitions. Module outlives every call.
                    let $field = unsafe {
                        let address = GetProcAddress(handle, concat!($export, "\0").as_ptr())
                            .ok_or_else(|| Error(concat!("missing WHP export ", $export).into()))?;
                        std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn($($arg),*) -> HRESULT>(address)
                    };
                )*
                // SAFETY: optional function pairs use the same retained DLL.
                let xsave = unsafe { XsaveApi::load(handle) };
                Ok(Self { $($field,)* xsave, _module: module })
            }
        }
    };
}
api! {
    capability: "WHvGetCapability" (arg0: WHV_CAPABILITY_CODE, arg1: *mut c_void, arg2: u32, arg3: *mut u32),
    create: "WHvCreatePartition" (arg0: *mut WHV_PARTITION_HANDLE),
    delete: "WHvDeletePartition" (arg0: WHV_PARTITION_HANDLE),
    property: "WHvSetPartitionProperty" (arg0: WHV_PARTITION_HANDLE, arg1: WHV_PARTITION_PROPERTY_CODE, arg2: *const c_void, arg3: u32),
    get_property: "WHvGetPartitionProperty" (arg0: WHV_PARTITION_HANDLE, arg1: WHV_PARTITION_PROPERTY_CODE, arg2: *mut c_void, arg3: u32, arg4: *mut u32),
    setup: "WHvSetupPartition" (arg0: WHV_PARTITION_HANDLE),
    create_cpu: "WHvCreateVirtualProcessor" (arg0: WHV_PARTITION_HANDLE, arg1: u32, arg2: u32),
    delete_cpu: "WHvDeleteVirtualProcessor" (arg0: WHV_PARTITION_HANDLE, arg1: u32),
    map: "WHvMapGpaRange" (arg0: WHV_PARTITION_HANDLE, arg1: *const c_void, arg2: u64, arg3: u64, arg4: WHV_MAP_GPA_RANGE_FLAGS),
    unmap: "WHvUnmapGpaRange" (arg0: WHV_PARTITION_HANDLE, arg1: u64, arg2: u64),
    set: "WHvSetVirtualProcessorRegisters" (arg0: WHV_PARTITION_HANDLE, arg1: u32, arg2: *const WHV_REGISTER_NAME, arg3: u32, arg4: *const RegisterValue),
    get: "WHvGetVirtualProcessorRegisters" (arg0: WHV_PARTITION_HANDLE, arg1: u32, arg2: *const WHV_REGISTER_NAME, arg3: u32, arg4: *mut RegisterValue),
    run: "WHvRunVirtualProcessor" (arg0: WHV_PARTITION_HANDLE, arg1: u32, arg2: *mut c_void, arg3: u32),
    cancel: "WHvCancelRunVirtualProcessor" (arg0: WHV_PARTITION_HANDLE, arg1: u32, arg2: u32),
}
impl Api {
    pub fn require_hypervisor(&self) -> Result<()> {
        let mut present = 0i32;
        let mut written = 0;
        // SAFETY: initialized BOOL output and exact SDK size.
        check(
            unsafe {
                self.capability(
                    WHvCapabilityCodeHypervisorPresent,
                    (&raw mut present).cast(),
                    size_of::<i32>() as u32,
                    &mut written,
                )
            },
            "WHvGetCapability(HypervisorPresent)",
        )?;
        if written != 4 || present == 0 {
            return Err(Error("Windows hypervisor is not running; enable firmware virtualization and Windows Hypervisor Platform, then reboot".into()));
        }
        Ok(())
    }
}
