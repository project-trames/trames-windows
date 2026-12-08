// SPDX-License-Identifier: GPL-3.0-or-later
//! Runtime-owned uniform anonymous extents. Stage-one permissions, COW and
//! bounded accounting stay in Runtime; native byte exclusion remains per page.
use super::*;
use trames_memory::HardwareRange;
use windows_sys::Win32::System::{
    ProcessStatus::{K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION},
    Threading::GetCurrentProcess,
};
const LENGTH: usize = trames_memory::HARDWARE_MAPPING_CHUNK_SIZE as usize;
#[derive(Default)]
struct Gates {
    whole: usize,
    generation: u64,
    pages: BTreeMap<usize, Leases>,
}
pub(super) struct Range {
    partition: Arc<Partition>,
    pointer: usize,
    gpa: u64,
    gates: Mutex<Gates>,
    mapped: bool,
    accounted_slots: usize,
}
// SAFETY: VirtualAlloc retains initialized, stable private bytes. Exact native
// GPA withdrawal completes before a host borrow; no Rust slice spans execution.
unsafe impl Send for Range {}
unsafe impl Sync for Range {}
impl Range {
    fn map(&self, offset: usize, len: usize, reason: &'static str) -> Result<()> {
        let _measurement = super::profile::enter(reason);
        check(
            unsafe {
                self.partition.api.map(
                    self.partition.handle,
                    (self.pointer + offset) as *const _,
                    self.gpa + offset as u64,
                    len as u64,
                    WHvMapGpaRangeFlagRead | WHvMapGpaRangeFlagWrite | WHvMapGpaRangeFlagExecute,
                )
            },
            "WHvMapGpaRange(anonymous extent)",
        )
    }
    pub(super) fn retire_page(&self, offset: usize) -> bool {
        debug_assert!(offset.is_multiple_of(PAGE) && offset < LENGTH);
        let _measurement = super::super::profile::enter("unmap_retire");
        let status = unsafe {
            self.partition
                .api
                .unmap(self.partition.handle, self.gpa + offset as u64, PAGE as u64)
        };
        status >= 0
    }
    fn unmap(&self, offset: usize, len: usize) {
        let _measurement = super::profile::enter("unmap_borrow");
        assert!(
            unsafe {
                self.partition.api.unmap(
                    self.partition.handle,
                    self.gpa + offset as u64,
                    len as u64,
                )
            } >= 0,
            "cannot revoke WHPX anonymous bytes"
        );
    }
    fn wake(gates: &mut Gates) -> Vec<Arc<HardwareWait>> {
        if gates.whole != 0 {
            return Vec::new();
        }
        gates
            .pages
            .values_mut()
            .filter(|p| p.count == 0)
            .flat_map(|p| std::mem::take(&mut p.waiters))
            .collect()
    }
    pub(super) fn wait(&self, offset: usize) -> (Option<Arc<HardwareWait>>, u64) {
        let mut gates = self.gates.lock().unwrap();
        let whole = gates.whole;
        let generation = gates.generation;
        let page = gates.pages.entry(offset).or_default();
        let wait = if whole != 0 || page.count != 0 {
            let wait = Arc::new(HardwareWait::default());
            page.waiters.push(wait.clone());
            Some(wait)
        } else {
            None
        };
        (wait, generation.wrapping_add(page.generation))
    }
    fn resident(&self, offset: usize, pages: &mut [u8]) -> std::result::Result<(), MemoryError> {
        if !offset.is_multiple_of(PAGE) || offset > LENGTH || pages.len() > (LENGTH - offset) / PAGE
        {
            return Err(MemoryError::InvalidRange);
        }
        if pages.is_empty() {
            return Ok(());
        }
        let mut entries: Vec<_> = (0..pages.len())
            .map(|i| PSAPI_WORKING_SET_EX_INFORMATION {
                VirtualAddress: (self.pointer + offset + i * PAGE) as *mut _,
                ..Default::default()
            })
            .collect();
        // Native metadata only: this does not touch or create references to RAM.
        if unsafe {
            K32QueryWorkingSetEx(
                GetCurrentProcess(),
                entries.as_mut_ptr().cast(),
                std::mem::size_of_val(entries.as_slice()) as u32,
            )
        } == 0
        {
            return Err(MemoryError::BackingIo(5));
        }
        for (page, entry) in pages.iter_mut().zip(entries) {
            *page = (unsafe { entry.VirtualAttributes.Flags } & 1) as u8;
        }
        Ok(())
    }
}
// SAFETY: all aliases of this extent share these exact object/page gates.
unsafe impl HardwareStorage for Range {
    fn pointer(&self) -> *mut u8 {
        self.pointer as *mut _
    }
    fn physical_address(&self) -> u64 {
        self.gpa
    }
    fn begin_host_access(&self) {
        let mut gates = self.gates.lock().unwrap();
        if gates.whole == 0 {
            self.unmap(0, LENGTH);
        }
        gates.whole += 1;
        gates.generation = gates.generation.wrapping_add(1);
    }
    fn end_host_access(&self) {
        let mut gates = self.gates.lock().unwrap();
        assert_ne!(gates.whole, 0);
        gates.whole -= 1;
        gates.generation = gates.generation.wrapping_add(1);
        if gates.whole == 0 {
            let mut first = 0;
            for (&offset, _) in gates.pages.iter().filter(|(_, p)| p.count != 0) {
                if offset > first {
                    self.map(first, offset - first, "map_borrow_restore")
                        .expect("restore anonymous extent");
                }
                first = offset + PAGE;
            }
            if first < LENGTH {
                self.map(first, LENGTH - first, "map_borrow_restore")
                    .expect("restore anonymous extent");
            }
        }
        let wake = Self::wake(&mut gates);
        drop(gates);
        for wait in wake {
            wait.fire();
        }
    }
}
// SAFETY: one uniform demand-zero extent, with page offset gates and live host
// residency metadata. Runtime owns admission and every partial mapping edit.
unsafe impl HardwareRange for Range {
    fn len(&self) -> usize {
        LENGTH
    }
    fn resident_bytes(&self) -> usize {
        let mut pages = [0; LENGTH / PAGE];
        // A failed metadata query must not undercount a live native allocation.
        if self.resident(0, &mut pages).is_err() {
            return LENGTH;
        }
        pages.iter().map(|&p| usize::from(p) * PAGE).sum()
    }
    fn residency(&self, offset: usize, pages: &mut [u8]) -> std::result::Result<(), MemoryError> {
        self.resident(offset, pages)
    }
    fn begin_host_page(&self, offset: usize) {
        assert!(offset.is_multiple_of(PAGE) && offset < LENGTH);
        let mut gates = self.gates.lock().unwrap();
        let whole = gates.whole;
        let page = gates.pages.entry(offset).or_default();
        if whole == 0 && page.count == 0 {
            self.unmap(offset, PAGE);
        }
        page.count += 1;
        page.generation = page.generation.wrapping_add(1);
    }
    fn end_host_page(&self, offset: usize) {
        assert!(offset.is_multiple_of(PAGE) && offset < LENGTH);
        let mut gates = self.gates.lock().unwrap();
        let whole = gates.whole;
        let page = gates
            .pages
            .get_mut(&offset)
            .expect("original anonymous page borrow");
        assert_ne!(page.count, 0);
        page.count -= 1;
        page.generation = page.generation.wrapping_add(1);
        if whole == 0 && page.count == 0 {
            self.map(offset, PAGE, "map_borrow_restore")
                .expect("restore anonymous page");
        }
        let wake = Self::wake(&mut gates);
        drop(gates);
        for wait in wake {
            wait.fire();
        }
    }
}
impl Drop for Range {
    fn drop(&mut self) {
        let ok = !self.mapped
            || unsafe {
                let _measurement = super::profile::enter("unmap_range_drop");
                self.partition
                    .api
                    .unmap(self.partition.handle, self.gpa, LENGTH as u64)
            } >= 0;
        let mut addresses = self.partition.storage.addresses.lock().unwrap();
        addresses.ranges.remove(&self.gpa);
        addresses.live -= self.accounted_slots;
        if ok {
            addresses.free_ranges.push(self.gpa);
        }
        drop(addresses);
        if ok {
            unsafe { VirtualFree(self.pointer as *mut _, 0, MEM_RELEASE) };
        }
        // Failed withdrawal keeps both RAM and GPA reserved, like Storage.
    }
}
impl Range {
    pub(super) fn new(partition: &Arc<Partition>) -> std::result::Result<Arc<Self>, MemoryError> {
        Self::allocate(partition, true)
    }
    pub(super) fn reserved(
        partition: &Arc<Partition>,
    ) -> std::result::Result<Arc<Self>, MemoryError> {
        Self::allocate(partition, false)
    }
    fn allocate(
        partition: &Arc<Partition>,
        committed: bool,
    ) -> std::result::Result<Arc<Self>, MemoryError> {
        let pointer = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                LENGTH,
                MEM_RESERVE | if committed { MEM_COMMIT } else { 0 },
                PAGE_READWRITE,
            )
        };
        if pointer.is_null() {
            return Err(MemoryError::BackingIo(12));
        }
        let gpa = {
            let mut addresses = partition.storage.addresses.lock().unwrap();
            if let Some(gpa) = addresses.free_ranges.pop() {
                gpa
            } else {
                let gpa = (FIRST_GPA + addresses.next).next_multiple_of(LENGTH as u64);
                if gpa + LENGTH as u64 > 1 << 36 {
                    unsafe { VirtualFree(pointer, 0, MEM_RELEASE) };
                    return Err(MemoryError::BackingIo(12));
                }
                addresses.next = gpa + LENGTH as u64 - FIRST_GPA;
                gpa
            }
        };
        let mut range = Arc::new(Range {
            partition: partition.clone(),
            pointer: pointer as usize,
            gpa,
            gates: Default::default(),
            mapped: false,
            accounted_slots: if committed { LENGTH / PAGE } else { 0 },
        });
        // WHP retains a source VA range, including reserved/uncommitted pages.
        // A reserved arena commits only exact Storage slots after Runtime's
        // admission. No user PTE can name the other uncommitted GPA slots.
        partition.storage.addresses.lock().unwrap().live += range.accounted_slots;
        if range.map(0, LENGTH, "map_range_new").is_err() {
            return Err(MemoryError::BackingIo(12));
        }
        Arc::get_mut(&mut range).unwrap().mapped = true;
        partition
            .storage
            .addresses
            .lock()
            .unwrap()
            .ranges
            .insert(gpa, Arc::downgrade(&range));
        Ok(range)
    }
}
impl Partition {
    pub(in crate::windows) fn range(
        self: &Arc<Self>,
    ) -> std::result::Result<Arc<dyn HardwareRange>, MemoryError> {
        Range::new(self).map(|r| r as Arc<dyn HardwareRange>)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_range_page_and_whole_borrows_preserve_independent_waiters() {
        let vm = Partition::shared().unwrap();
        let range = vm.range().unwrap();
        let gpa = range.physical_address();
        assert!(gpa.is_multiple_of(LENGTH as u64));
        assert!(vm.known_page(gpa + LENGTH as u64 - PAGE as u64));
        range.begin_host_page(PAGE);
        let a = vm.wait_for_lease(gpa + PAGE as u64).unwrap().0.unwrap();
        assert!(vm.wait_for_lease(gpa).unwrap().0.is_none());
        range.begin_host_access();
        let b = vm.wait_for_lease(gpa).unwrap().0.unwrap();
        range.end_host_access(); // native range contains an already-unmapped hole
        assert!(b.ready());
        assert!(!a.ready());
        range.end_host_page(PAGE);
        assert!(a.ready());
        range.begin_host_access();
        range.begin_host_page(2 * PAGE);
        range.end_host_page(2 * PAGE);
        let c = vm.wait_for_lease(gpa + 2 * PAGE as u64).unwrap().0.unwrap();
        assert!(!c.ready());
        range.end_host_access();
        assert!(c.ready());
        range.begin_host_page(3 * PAGE);
        unsafe {
            range.pointer().add(3 * PAGE).cast::<u64>().write(713);
        }
        range.end_host_page(3 * PAGE);
        let mut flags = [0; 4];
        range.residency(0, &mut flags).unwrap();
        assert_eq!(flags[3], 1);
        drop(range);
        assert!(!vm.known_page(gpa));
    }
}
