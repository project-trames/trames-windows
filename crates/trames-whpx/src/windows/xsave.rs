// SPDX-License-Identifier: GPL-3.0-or-later
//! Public WHP XSAVE wire adaptation, separate from the standard Linux user ABI.
//! WHP includes its own components: this host returns 872 compacted bytes with
//! CET user/supervisor entries, even though guest XCR0 is only 7. Keep that tail
//! per vCPU. No CET/PKRU/etc is exposed or enabled by the current guest profile;
//! extending it must model the corresponding task state instead of this tail.
use super::*;
use trames_execution::{X86_64AvxState, X86_64FpState};
use windows_sys::Win32::Foundation::WHV_E_INSUFFICIENT_BUFFER;

#[repr(C, align(64))]
#[derive(Clone, Copy)]
// Accessed through the complete Vec allocation's byte view, not a reference
// limited to the first 64-byte field.
struct Block(#[allow(dead_code)] [u8; 64]);
pub(super) struct Buffer {
    storage: Vec<Block>,
    size: u32,
}
impl Buffer {
    pub fn new(partition: &Partition, cpu: u32) -> Result<Self> {
        let api = partition
            .api
            .xsave
            .as_ref()
            .ok_or_else(|| Error("WHP has no public XSAVE state API".into()))?;
        let mut size = 0;
        // SAFETY: cold, stopped vCPU; SDK's documented required-size query.
        let status = unsafe { api.get(partition.handle, cpu, std::ptr::null_mut(), 0, &mut size) };
        if status != WHV_E_INSUFFICIENT_BUFFER {
            check(status, "WHP XSAVE required-size query")?;
            return Err(Error("WHP XSAVE did not report its required size".into()));
        }
        if !(X86_64AvxState::XSAVE_SIZE as u32..=65536).contains(&size) {
            return Err(Error(format!("unsupported WHP XSAVE state size {size}")));
        }
        let mut buffer = Self {
            storage: vec![Block([0; 64]); (size as usize).div_ceil(64)],
            size,
        };
        buffer.read(partition, cpu)?;
        Ok(buffer)
    }
    fn pointer(&mut self) -> *mut std::ffi::c_void {
        self.storage.as_mut_ptr().cast()
    }
    fn bytes(&self) -> &[u8] {
        // SAFETY: initialized owned blocks, exact checked API byte count. This
        // allocation is not guest RAM and no native operation is still active.
        unsafe { std::slice::from_raw_parts(self.storage.as_ptr().cast(), self.size as usize) }
    }
    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: same owned bounds, exclusive original worker's RefCell borrow.
        unsafe {
            std::slice::from_raw_parts_mut(self.storage.as_mut_ptr().cast(), self.size as usize)
        }
    }
    fn word(&self, offset: usize) -> u64 {
        u64::from_le_bytes(self.bytes()[offset..offset + 8].try_into().unwrap())
    }
    fn read(&mut self, partition: &Partition, cpu: u32) -> Result<()> {
        let api = partition.api.xsave.as_ref().unwrap();
        let mut written = 0;
        let size = self.size;
        // SAFETY: stopped vCPU, 64-aligned complete owned API allocation.
        check(
            unsafe { api.get(partition.handle, cpu, self.pointer(), size, &mut written) },
            "WHP get complete XSAVE state",
        )?;
        if written != size {
            return Err(Error(format!(
                "WHP XSAVE size changed: {written}, expected {size}"
            )));
        }
        let present = self.word(512);
        let compacted = self.word(520);
        if compacted & (1 << 63) == 0
            || compacted & 7 != 7
            || present & (1 << 63) != 0
            || present & !compacted != 0
        {
            return Err(Error("unsupported WHP compacted XSAVE header".into()));
        }
        Ok(())
    }
    pub fn capture(
        &mut self,
        partition: &Partition,
        cpu: u32,
    ) -> Result<(X86_64FpState, X86_64AvxState)> {
        self.read(partition, cpu)?;
        let mut user = [0; X86_64AvxState::XSAVE_SIZE];
        user[..512].copy_from_slice(&self.bytes()[..512]);
        user[576..].copy_from_slice(&self.bytes()[576..832]);
        let present = self.word(512) & X86_64AvxState::XFEATURES;
        user[512..520].copy_from_slice(&present.to_le_bytes());
        // Compacted XRSTOR initializes MXCSR when SSE's BV is clear. Standard
        // user XRSTOR instead loads it for requested SSE/AVX; normalize here.
        if present & 2 == 0 {
            user[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
        }
        X86_64AvxState::from_xsave(&user, 7)
            .ok_or_else(|| Error("invalid WHP user XSAVE components".into()))
    }
    pub fn restore(
        &mut self,
        partition: &Partition,
        cpu: u32,
        fp: &X86_64FpState,
        avx: &X86_64AvxState,
    ) -> Result<()> {
        let user = avx.to_xsave(fp);
        let present = (self.word(512) & !X86_64AvxState::XFEATURES) | X86_64AvxState::XFEATURES;
        let bytes = self.bytes_mut();
        // Replace architectural user components only. Retain the API's MXCSR
        // mask, software bytes, full compaction mask, reserved fields and tail.
        bytes[..28].copy_from_slice(&user[..28]);
        bytes[32..416].copy_from_slice(&user[32..416]);
        bytes[576..832].copy_from_slice(&user[576..832]);
        bytes[512..520].copy_from_slice(&present.to_le_bytes());
        let api = partition.api.xsave.as_ref().unwrap();
        let size = self.size;
        // SAFETY: same stopped owner; complete API format with its opaque
        // per-vCPU components retained, never a guest-provided native buffer.
        check(
            unsafe { api.set(partition.handle, cpu, self.pointer(), size) },
            "WHP set complete XSAVE state",
        )
    }
}
