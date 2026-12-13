// SPDX-License-Identifier: GPL-3.0-or-later
//! Canonical Runtime pages, revoking only their native hardware aliases during
//! original host byte borrows. No slice crosses hardware execution.
use super::*;
use std::sync::Weak;
use trames_memory::{HardwareStorage, HardwareWait, MemoryError, SharedMapping};
use trames_platform::fd::{AsRawFd, RawFd};
const PAGE: usize = 4096;
pub(super) const EXTENT: usize = 64 * 1024;
const FIRST_GPA: u64 = 0x4000_0000;
mod dense;
mod private;
mod range;
mod window;
#[derive(Default)]
struct Addresses {
    next: u64,
    free: Vec<u64>,
    live: usize,
    owners: BTreeMap<u64, Weak<Storage>>,
    retired: BTreeMap<u64, Backing>,
    ranges: BTreeMap<u64, Weak<range::Range>>,
    free_ranges: Vec<u64>,
    free_windows: Vec<u64>,
}
#[derive(Default)]
struct Leases {
    // True only after a successful registration; a borrow/map failure or an
    // unfinished byte gate cannot produce a premapped warm slot.
    gpa_mapped: bool,
    count: usize,
    generation: u64,
    waiters: Vec<Arc<HardwareWait>>,
}
type ImportKey = (u64, u64, u64);
type Imports = Mutex<BTreeMap<ImportKey, Weak<Storage>>>;
const IMPORT_SHARDS: usize = 32;

#[derive(Default)]
pub(super) struct Pool {
    addresses: Mutex<Addresses>,
    imports: [Imports; IMPORT_SHARDS],
    windows: [window::Windows; IMPORT_SHARDS],
    private: private::Allocator,
    dense: dense::Allocator,
    extents: dense::SlotAllocator<EXTENT>,
}
impl Pool {
    // A file page (or canonical driver pointer) has one GPA and one borrow
    // gate, even across address spaces. Only collide on the lock, never on
    // the lookup: all three original key fields still participate in equality.
    fn imports_for(&self, (volume, file, offset): ImportKey) -> &Imports {
        let page = offset / PAGE as u64;
        let hash = (file ^ volume.rotate_left(17)).wrapping_mul(0x9e3779b97f4a7c15);
        &self.imports[((hash >> 32) ^ page ^ (page >> 9)) as usize % IMPORT_SHARDS]
    }
}
enum Backing {
    Private(private::Page),
    Dense(dense::Page),
    Imported(SharedMapping),
    Window(Arc<window::Window>, usize),
}

struct Storage {
    partition: Arc<Partition>,
    pointer: usize,
    gpa: u64,
    hosts: Mutex<Leases>,
    // A native unmap failure deliberately retains physical storage and GPA.
    backing: ManuallyDrop<Backing>,
    mapped: bool,
    retired: std::sync::atomic::AtomicBool,
    import_key: OnceLock<ImportKey>,
}
// SAFETY: stable retained private RAM/file mapping, shared per-physical-page
// alias exclusion, and synchronous native GPA map/unmap. Original SharedPage
// guards retain host/host and external device synchronization responsibility.
unsafe impl Send for Storage {}
unsafe impl Sync for Storage {}
impl Storage {
    fn new(partition: &Arc<Partition>, backing: Backing) -> Result<Arc<Self>> {
        let pointer = match &backing {
            Backing::Private(page) => page.pointer() as usize,
            Backing::Dense(page) => page.pointer() as usize,
            Backing::Imported(mapping) => mapping.pointer() as usize,
            Backing::Window(window, offset) => window.pointer(*offset),
        };
        let slot = match &backing {
            Backing::Window(window, offset) => Some((window.gpa(*offset), true)),
            Backing::Private(page) | Backing::Dense(page) => Some((page.gpa(), page.premapped)),
            _ => None,
        };
        let gpa = if let Some((gpa, _)) = slot {
            if !matches!(&backing, Backing::Dense(_)) {
                partition.storage.addresses.lock().unwrap().live += 1;
            }
            gpa
        } else {
            let mut addresses = partition.storage.addresses.lock().unwrap();
            let gpa = if let Some(gpa) = addresses.free.pop() {
                gpa
            } else {
                let gpa = FIRST_GPA + addresses.next;
                if gpa >= 1 << 36 {
                    return Err(Error("WHPX physical address space exhausted".into()));
                }
                addresses.next += PAGE as u64;
                gpa
            };
            addresses.live += 1;
            gpa
        };
        let mut storage = Self {
            partition: partition.clone(),
            pointer,
            gpa,
            hosts: Mutex::new(Leases::default()),
            backing: ManuallyDrop::new(backing),
            mapped: false,
            retired: std::sync::atomic::AtomicBool::new(false),
            import_key: OnceLock::new(),
        };
        if !slot.is_some_and(|(_, premapped)| premapped) {
            storage.map(if slot.is_some() {
                "map_storage_reuse"
            } else {
                "map_storage_imported"
            })?;
        }
        storage.mapped = true;
        storage.hosts.get_mut().unwrap().gpa_mapped = true;
        let storage = Arc::new(storage);
        partition
            .storage
            .addresses
            .lock()
            .unwrap()
            .owners
            .insert(gpa, Arc::downgrade(&storage));
        Ok(storage)
    }
    fn map(&self, reason: &'static str) -> Result<()> {
        let _measurement = super::profile::enter(reason);
        let _storage_new =
            (reason != "map_borrow_restore").then(|| super::profile::enter("map_storage_new"));
        let writable = match &*self.backing {
            Backing::Private(_) | Backing::Dense(_) | Backing::Window(..) => true,
            Backing::Imported(mapping) => mapping.writable(),
        };
        let flags = WHvMapGpaRangeFlagRead
            | WHvMapGpaRangeFlagExecute
            | if writable { WHvMapGpaRangeFlagWrite } else { 0 };
        check(
            unsafe {
                self.partition.api.map(
                    self.partition.handle,
                    self.pointer as *const _,
                    self.gpa,
                    PAGE as u64,
                    flags,
                )
            },
            "WHvMapGpaRange(canonical)",
        )
    }
    fn begin(&self) {
        let mut hosts = self.hosts.lock().unwrap();
        if hosts.count == 0 {
            hosts.gpa_mapped = false;
            assert!(
                unsafe {
                    let _measurement = super::profile::enter("unmap_borrow");
                    self.partition
                        .api
                        .unmap(self.partition.handle, self.gpa, PAGE as u64)
                } >= 0,
                "cannot revoke WHPX byte access"
            );
        }
        hosts.count += 1;
        hosts.generation = hosts.generation.wrapping_add(1);
    }
    fn end(&self) {
        let mut hosts = self.hosts.lock().unwrap();
        assert!(hosts.count != 0);
        hosts.count -= 1;
        hosts.generation = hosts.generation.wrapping_add(1);
        if hosts.count == 0 {
            if !self.retired.load(std::sync::atomic::Ordering::Relaxed) {
                self.map("map_borrow_restore")
                    .expect("cannot restore WHPX byte access");
                hosts.gpa_mapped = true;
            }
            let waiters = std::mem::take(&mut hosts.waiters);
            drop(hosts);
            for wait in waiters {
                wait.fire();
            }
        }
    }
}
impl Drop for Storage {
    fn drop(&mut self) {
        // Detach public lookup before retirement. Existing host borrows retain
        // Storage, and Runtime's joined mapping transition retires CPU aliases.
        if let Some(key) = self.import_key.get().copied() {
            let mut imports = self.partition.storage.imports_for(key).lock().unwrap();
            if imports
                .get(&key)
                .is_some_and(|entry| std::ptr::eq(entry.as_ptr(), self))
            {
                imports.remove(&key);
            }
        }
        let mut backing = unsafe { ManuallyDrop::take(&mut self.backing) };
        let mapped = self.mapped && !self.retired.load(std::sync::atomic::Ordering::Relaxed);
        // Only private stable allocations may keep their GPA registration.
        // Relocated storage was already withdrawn and must remain a cold slot;
        // imported mappings retain their immediate owner-release contract.
        let known_mapped = self
            .hosts
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .gpa_mapped;
        if matches!(&backing, Backing::Window(..)) {
            // A sibling can still own this registration. Retire only the
            // logical page, and never remove a concurrent re-import's owner.
            let mut addresses = self.partition.storage.addresses.lock().unwrap();
            if addresses
                .owners
                .get(&self.gpa)
                .is_some_and(|w| std::ptr::eq(w.as_ptr(), self))
            {
                addresses.owners.remove(&self.gpa);
            }
            addresses.live -= 1;
            drop(addresses);
            drop(backing);
            return;
        }
        let recycle = mapped
            && known_mapped
            && match &mut backing {
                Backing::Private(page) | Backing::Dense(page) => page.try_recycle(),
                Backing::Imported(_) | Backing::Window(..) => false,
            };
        if recycle {
            let mut addresses = self.partition.storage.addresses.lock().unwrap();
            addresses.owners.remove(&self.gpa);
            if matches!(&backing, Backing::Private(_)) {
                addresses.live -= 1;
            }
            drop(addresses);
            drop(backing);
            return;
        }
        let dense = matches!(&backing, Backing::Dense(_));
        let arena_owned = matches!(&backing, Backing::Private(_) | Backing::Dense(_));
        let batch = mapped && matches!(&backing, Backing::Private(_) | Backing::Dense(_));
        if mapped
            && !batch
            && unsafe {
                let _measurement = super::profile::enter("unmap_retire");
                self.partition
                    .api
                    .unmap(self.partition.handle, self.gpa, PAGE as u64)
            } < 0
        {
            std::mem::forget(backing);
            return;
        }
        let retired = {
            let mut addresses = self.partition.storage.addresses.lock().unwrap();
            addresses.owners.remove(&self.gpa);
            if !dense {
                addresses.live -= 1;
            }
            if batch {
                addresses.retired.insert(self.gpa, backing);
                // Only private 4KiB owners batch. Imported views may retain a
                // much larger driver allocation and must retire immediately.
                // Keep at most 63 unowned pages until the next retirement or
                // partition destruction. Never free/reuse GPA/backing early.
                (addresses.retired.len() >= 64).then(|| std::mem::take(&mut addresses.retired))
            } else {
                if !arena_owned {
                    addresses.free.push(self.gpa);
                }
                drop(addresses);
                drop(backing);
                None
            }
        };
        if let Some(retired) = retired {
            self.partition.retire_pages(retired);
        }
    }
}
impl Partition {
    fn retire_pages(&self, retired: BTreeMap<u64, Backing>) {
        let mut pages = retired.into_iter().peekable();
        while let Some(first) = pages.next() {
            let base = first.0;
            let mut run = vec![first];
            while pages
                .peek()
                .is_some_and(|(gpa, _)| *gpa == base + (run.len() * PAGE) as u64)
            {
                run.push(pages.next().unwrap());
            }
            // The SDK permits one range to revoke adjacent mappings. Byte
            // gates still revoke/restore one live page; only dead owners batch.
            let ok = unsafe {
                let _measurement = super::profile::enter("unmap_retire");
                self.api.unmap(self.handle, base, (run.len() * PAGE) as u64)
            } >= 0;
            for (gpa, backing) in run {
                if ok {
                    let _ = gpa;
                    // All private page GPAs belong to their retained arena.
                    // Never hold allocation/cache locks during owner teardown.
                    drop(backing);
                } else {
                    // As on the original single-page path, failed revocation
                    // must retain bytes and GPA rather than expose freed RAM.
                    std::mem::forget(backing);
                }
            }
        }
    }
}
// SAFETY: each export retains its exact original pointer and the shared native
// physical gate; canonical storage is never copied during ordinary execution.
unsafe impl HardwareStorage for Storage {
    fn pointer(&self) -> *mut u8 {
        self.pointer as *mut u8
    }
    fn physical_address(&self) -> u64 {
        self.gpa
    }
    fn is_live(&self) -> bool {
        !self.retired.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn relocatable(&self) -> bool {
        matches!(&*self.backing, Backing::Private(_) | Backing::Dense(_))
    }
    unsafe fn retire_for_relocation(&self) -> bool {
        if !self.relocatable() {
            return false;
        }
        let hosts = self.hosts.lock().unwrap();
        assert!(
            hosts.count != 0,
            "private relocation requires an active native gate"
        );
        // begin() already revoked the original GPA. Its last host release must
        // never remap it; the next original-mm mapping journal retires CPU PTEs.
        self.retired
            .store(true, std::sync::atomic::Ordering::Relaxed);
        true
    }
    fn begin_host_access(&self) {
        self.begin();
    }
    fn end_host_access(&self) {
        self.end();
    }
}
struct Imported {
    original: SharedMapping,
    storage: Arc<Storage>,
}
// SAFETY: all independently mapped aliases of this original file offset share
// the same native GPA and gate; this wrapper preserves the caller's pointer.
unsafe impl HardwareStorage for Imported {
    fn pointer(&self) -> *mut u8 {
        self.original.pointer()
    }
    fn physical_address(&self) -> u64 {
        self.storage.gpa
    }
    fn shared_mapping(&self) -> Option<SharedMapping> {
        Some(self.original.clone())
    }
    fn begin_host_access(&self) {
        self.storage.begin();
    }
    fn end_host_access(&self) {
        self.storage.end();
    }
}
impl Partition {
    pub(super) fn page(
        self: &Arc<Self>,
        bytes: Option<&[u8]>,
    ) -> std::result::Result<Arc<dyn HardwareStorage>, MemoryError> {
        let page = self.storage.private.allocate(self)?;
        let pointer = page.pointer();
        if let Some(bytes) = bytes {
            assert_eq!(bytes.len(), PAGE);
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, PAGE);
            }
        }
        Storage::new(self, Backing::Private(page))
            .map(|s| s as Arc<dyn HardwareStorage>)
            .map_err(|_| MemoryError::BackingIo(12))
    }
    pub(super) fn dense_page(
        self: &Arc<Self>,
        bytes: Option<&[u8]>,
    ) -> std::result::Result<Arc<dyn HardwareStorage>, MemoryError> {
        let page = self.storage.dense.allocate(self)?;
        if let Some(bytes) = bytes {
            assert_eq!(bytes.len(), PAGE);
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), page.pointer(), PAGE);
            }
        }
        Storage::new(self, Backing::Dense(page))
            .map(|s| s as Arc<dyn HardwareStorage>)
            .map_err(|_| MemoryError::BackingIo(12))
    }
    pub(super) fn import(
        self: &Arc<Self>,
        mapping: SharedMapping,
    ) -> std::result::Result<Arc<dyn HardwareStorage>, MemoryError> {
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        };
        let unsupported = || MemoryError::BackingIo(95);
        if !(mapping.pointer() as usize).is_multiple_of(PAGE) {
            return Err(unsupported());
        }
        // Driver allocations have no file alias. Their stable virtual page is
        // canonical while the retained mapping owns the original allocation.
        // Keep file identities for independently mapped shared-file aliases.
        if mapping.file_descriptor().is_none() {
            let key = (u64::MAX, 0, mapping.pointer() as u64);
            return self.import_key(mapping, key);
        }
        if !mapping.file_geometry_owned() {
            return Err(unsupported());
        }
        let fd = mapping.file_descriptor().ok_or_else(unsupported)?;
        let RawFd::File(handle) = fd.as_raw_fd() else {
            return Err(unsupported());
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(handle as _, &mut info) } == 0 {
            return Err(MemoryError::BackingIo(5));
        }
        let offset = mapping
            .file_offset()
            .ok_or_else(unsupported)?
            .checked_add(mapping.allocation_offset() as u64)
            .ok_or_else(unsupported)?;
        if !offset.is_multiple_of(PAGE as u64) {
            return Err(unsupported());
        }
        let key = (
            u64::from(info.dwVolumeSerialNumber),
            (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
            offset,
        );
        self.import_key(mapping, key)
    }
    fn import_key(
        self: &Arc<Self>,
        mapping: SharedMapping,
        key: ImportKey,
    ) -> std::result::Result<Arc<dyn HardwareStorage>, MemoryError> {
        let storage = {
            let wait = super::profile::enter("import_wait");
            let mut imports = self.storage.imports_for(key).lock().unwrap();
            drop(wait);
            if let Some(storage) = imports.get(&key).and_then(Weak::upgrade) {
                storage
            } else {
                let backing = window::Window::backing(self, &mapping, key)
                    .unwrap_or_else(|| Backing::Imported(mapping.clone()));
                let storage =
                    Storage::new(self, backing).map_err(|_| MemoryError::BackingIo(12))?;
                storage.import_key.set(key).unwrap();
                imports.insert(key, Arc::downgrade(&storage));
                storage
            }
        };
        Ok(Arc::new(Imported {
            original: mapping,
            storage,
        }))
    }
    pub(super) fn known_page(&self, gpa: u64) -> bool {
        let addresses = self.storage.addresses.lock().unwrap();
        addresses
            .owners
            .get(&(gpa & !4095))
            .is_some_and(|owner| owner.strong_count() != 0)
            || addresses
                .ranges
                .range(..=gpa)
                .next_back()
                .is_some_and(|(&base, owner)| {
                    gpa - base < trames_memory::HARDWARE_MAPPING_CHUNK_SIZE
                        && owner.strong_count() != 0
                })
    }
    pub(super) fn slot_count(&self) -> usize {
        self.storage.addresses.lock().unwrap().live
    }
    pub(super) fn publish_code(&self, _: u64, _: *mut u8) -> Result<()> {
        Ok(())
    }
    pub(super) fn wait_for_lease(&self, gpa: u64) -> Result<(Option<Arc<HardwareWait>>, u64)> {
        // Subscribe only to the faulted physical page. An unrelated console,
        // device or address space borrow never postpones this CPU's retry.
        let owner = {
            let addresses = self.storage.addresses.lock().unwrap();
            if let Some(owner) = addresses.owners.get(&(gpa & !4095)).and_then(Weak::upgrade) {
                owner
            } else if let Some(range) = addresses
                .ranges
                .range(..=gpa)
                .next_back()
                .filter(|(base, _)| gpa - **base < trames_memory::HARDWARE_MAPPING_CHUNK_SIZE)
                .and_then(|(_, range)| range.upgrade())
            {
                drop(addresses);
                return Ok(range.wait(((gpa - range.physical_address()) as usize) & !(PAGE - 1)));
            } else {
                return Err(Error("WHPX faulted storage has retired".into()));
            }
        };
        let mut leases = owner.hosts.lock().unwrap();
        let wait = if leases.count != 0 {
            let wait = Arc::new(HardwareWait::default());
            leases.waiters.push(wait.clone());
            Some(wait)
        } else {
            None
        };
        Ok((wait, leases.generation))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trames_platform::fd::AsFd;
    #[test]
    fn imported_owner_retires_without_waiting_for_a_private_page_batch() {
        struct Owner(NonNull<u8>);
        unsafe impl Send for Owner {}
        unsafe impl Sync for Owner {}
        impl Drop for Owner {
            fn drop(&mut self) {
                unsafe { VirtualFree(self.0.as_ptr().cast(), 0, MEM_RELEASE) };
            }
        }
        let pointer = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                PAGE,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        };
        let owner = Arc::new(Owner(NonNull::new(pointer.cast()).unwrap()));
        let weak = Arc::downgrade(&owner);
        let mapping =
            unsafe { SharedMapping::from_allocation(owner.0.as_ptr(), PAGE, owner.clone()) };
        let vm = Partition::shared().unwrap();
        let imported = vm.import(mapping).unwrap();
        drop(owner);
        assert!(weak.upgrade().is_some());
        drop(imported);
        assert!(
            weak.upgrade().is_none(),
            "native GPU/file owner must not await unrelated page retirement"
        );
    }
    #[test]
    fn independent_physical_borrows_complete_only_their_own_waiters() {
        let vm = Partition::shared().unwrap();
        let a = vm.page(None).unwrap();
        let b = vm.page(None).unwrap();
        a.begin_host_access();
        b.begin_host_access();
        let aw = vm.wait_for_lease(a.physical_address()).unwrap().0.unwrap();
        let bw = vm.wait_for_lease(b.physical_address()).unwrap().0.unwrap();
        a.end_host_access();
        assert!(aw.ready());
        assert!(!bw.ready());
        assert!(vm.wait_for_lease(a.physical_address()).unwrap().0.is_none());
        b.end_host_access();
        assert!(bw.ready());
    }
    #[test]
    fn concurrent_imports_share_one_gate_without_serializing_adjacent_pages() {
        let vm = Partition::shared().unwrap();
        let file = trames_shared::SharedFile::anonymous().unwrap();
        file.set_len(65536).unwrap();
        let page = unsafe { SharedMapping::from_shared_file(file.map(0, 65536).unwrap()) };
        let barrier = std::sync::Barrier::new(8);
        let aliases = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        vm.import(page.clone()).unwrap()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        let gpa = aliases[0].physical_address();
        assert!(aliases.iter().all(|alias| alias.physical_address() == gpa));
        let original = vm.storage.addresses.lock().unwrap().owners[&gpa]
            .upgrade()
            .unwrap();
        let (volume, file, offset) = *original.import_key.get().unwrap();
        let guard = vm
            .storage
            .imports_for((volume, file, offset))
            .lock()
            .unwrap();
        assert!(vm
            .storage
            .imports_for((volume, file, offset + PAGE as u64))
            .try_lock()
            .is_ok());
        drop(guard);
        aliases[0].begin_host_access();
        let wait = vm
            .wait_for_lease(aliases[1].physical_address())
            .unwrap()
            .0
            .unwrap();
        aliases[0].end_host_access();
        assert!(wait.ready());
    }
    #[test]
    fn original_file_aliases_share_a_physical_gate_and_keep_their_own_pointers() {
        let vm = Partition::shared().unwrap();
        let file = trames_shared::SharedFile::anonymous().unwrap();
        file.set_len(131072).unwrap();
        let imported_file =
            trames_shared::SharedFile::import(file.as_fd().try_clone_to_owned().unwrap()).unwrap();
        let left = unsafe { SharedMapping::from_shared_file(file.map(0, 65536).unwrap()) };
        let right =
            unsafe { SharedMapping::from_shared_file(imported_file.map(0, 131072).unwrap()) };
        assert_ne!(left.pointer(), right.pointer());
        let l = vm.import(left.clone()).unwrap();
        let r = vm.import(right.clone()).unwrap();
        assert_eq!(l.pointer(), left.pointer());
        assert_eq!(r.pointer(), right.pointer());
        assert_eq!(l.physical_address(), r.physical_address());
        l.begin_host_access();
        r.begin_host_access();
        let (wait, _) = vm.wait_for_lease(l.physical_address()).unwrap();
        assert!(wait.is_some());
        l.end_host_access();
        assert!(vm.wait_for_lease(l.physical_address()).unwrap().0.is_some());
        r.end_host_access();
        let original = vm.storage.addresses.lock().unwrap().owners[&l.physical_address()]
            .upgrade()
            .unwrap();
        let key = *original.import_key.get().unwrap();
        assert!(
            vm.storage.imports_for(key).lock().unwrap()[&key].ptr_eq(&Arc::downgrade(&original))
        );
        assert_eq!(original.hosts.lock().unwrap().count, 0);
        drop(original);
        drop(l);
        drop(r);
        assert!(!vm
            .storage
            .imports_for(key)
            .lock()
            .unwrap()
            .contains_key(&key));
    }
    #[test]
    fn dense_private_slots_share_registration_but_reuse_zeroes_and_page_gates() {
        let vm = Partition::shared().unwrap();
        let allocator = dense::Allocator::default();
        let allocate =
            || Storage::new(&vm, Backing::Dense(allocator.allocate(&vm).unwrap())).unwrap();
        let mut pages: Vec<_> = (0..128).map(|_| allocate()).collect();
        let length = trames_memory::HARDWARE_MAPPING_CHUNK_SIZE;
        let base = pages[0].gpa & !(length - 1);
        assert!(pages.iter().all(|p| p.gpa & !(length - 1) == base));
        pages[0].begin();
        pages[1].begin();
        let a = vm.wait_for_lease(pages[0].gpa).unwrap().0.unwrap();
        let b = vm.wait_for_lease(pages[1].gpa).unwrap().0.unwrap();
        pages[0].end();
        assert!(a.ready());
        assert!(!b.ready());
        pages[1].end();
        assert!(b.ready());
        let old: BTreeSet<_> = pages[..64].iter().map(|p| p.gpa).collect();
        for page in &pages[..64] {
            page.begin();
            unsafe {
                page.pointer().cast::<u64>().write(713);
            }
            page.end();
        }
        let survivors = pages.split_off(64);
        drop(pages);
        let replacements: Vec<_> = (0..128).map(|_| allocate()).collect();
        let mut reused = false;
        for page in &replacements {
            if old.contains(&page.gpa) {
                reused = true;
            }
            page.begin();
            let value = unsafe { page.pointer().cast::<u64>().read() };
            page.end();
            assert_eq!(
                value, 0,
                "reused slots must not expose previous private bytes"
            );
        }
        assert!(
            reused,
            "retired slots should be reusable within their original arena"
        );
        drop(survivors);
        drop(replacements);
    }
    #[test]
    fn registered_private_slots_commit_only_owned_pages_and_reuse_zeroes() {
        use windows_sys::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION};
        let vm = Partition::shared().unwrap();
        let allocator = private::Allocator::default();
        let allocate = || {
            let slot = allocator.allocate(&vm).unwrap();
            Storage::new(&vm, Backing::Private(slot)).unwrap()
        };
        let mut pages: Vec<_> = (0..128).map(|_| allocate()).collect();
        let base = pages[0].gpa;
        assert!(base.is_multiple_of(trames_memory::HARDWARE_MAPPING_CHUNK_SIZE));
        for (i, page) in pages.iter().enumerate() {
            assert_eq!(page.gpa, base + (i * PAGE) as u64);
            assert_eq!(page.pointer, pages[0].pointer + i * PAGE);
        }
        let mut state = MEMORY_BASIC_INFORMATION::default();
        assert_ne!(
            unsafe {
                VirtualQuery(
                    (pages[0].pointer + 128 * PAGE) as _,
                    &mut state,
                    std::mem::size_of_val(&state),
                )
            },
            0
        );
        assert_eq!(
            state.State, MEM_RESERVE,
            "GPA registration must not commit unused quota slots"
        );
        pages[0].begin();
        pages[1].begin();
        let a = vm.wait_for_lease(pages[0].gpa).unwrap().0.unwrap();
        let b = vm.wait_for_lease(pages[1].gpa).unwrap().0.unwrap();
        pages[0].end();
        assert!(a.ready());
        assert!(!b.ready());
        pages[1].end();
        assert!(b.ready());
        let old: BTreeSet<_> = pages[..64].iter().map(|p| p.gpa).collect();
        for page in &pages[..64] {
            page.begin();
            unsafe {
                page.pointer().cast::<u64>().write(713);
            }
            page.end();
        }
        let survivors = pages.split_off(64);
        drop(pages);
        let replacements: Vec<_> = (0..128).map(|_| allocate()).collect();
        let mut reused = false;
        for page in &replacements {
            reused |= old.contains(&page.gpa);
            page.begin();
            assert_eq!(unsafe { page.pointer().cast::<u64>().read() }, 0);
            page.end();
        }
        assert!(reused);
        drop(survivors);
        drop(replacements);
    }
    #[test]
    fn warm_private_reuse_zeroes_bytes_without_native_map_or_unmap() {
        use crate::windows::profile::test_calls;
        let vm = Partition::shared().unwrap();
        let pending = std::mem::take(&mut vm.storage.addresses.lock().unwrap().retired);
        vm.retire_pages(pending);
        let allocator = dense::Allocator::with_warm_limit(8);
        let allocate = || {
            Storage::new(
                &vm,
                Backing::Private(allocator.allocate_reserved(&vm).unwrap()),
            )
            .unwrap()
        };
        let live_before = vm.slot_count();
        let maps_before = test_calls("map");
        let anchor = allocate();
        assert_eq!(
            test_calls("map"),
            maps_before + 1,
            "the real fresh 2 MiB registration is counted"
        );
        let first = allocate();
        let gpa = first.gpa;
        unsafe {
            first.pointer().write_bytes(0xa5, PAGE);
        }
        drop(first);
        assert_eq!(
            vm.slot_count(),
            live_before + 1,
            "warm free pages are not live Runtime slots"
        );
        let maps = test_calls("map");
        let unmaps = test_calls("unmap");
        for _ in 0..1000 {
            let page = allocate();
            assert_eq!(page.gpa, gpa);
            // This owner has never been installed in a user PTE. No other byte actor
            // or Rust reference exists; exercise the real retained native bytes.
            for offset in [0, 1, 31, 2048, PAGE - 1] {
                assert_eq!(unsafe { page.pointer().add(offset).read() }, 0);
            }
            unsafe {
                page.pointer().write_bytes(0x77, PAGE);
            }
            drop(page);
        }
        assert_eq!(
            test_calls("map"),
            maps,
            "warm recycling must not re-register 4 KiB slots"
        );
        assert_eq!(
            test_calls("unmap"),
            unmaps,
            "warm recycling must not shoot down EPT"
        );
        assert_eq!(vm.slot_count(), live_before + 1);
        drop(anchor);
        assert_eq!(
            test_calls("unmap"),
            unmaps,
            "idle arena stays registered within the lazy cache bound"
        );
        assert_eq!(vm.slot_count(), live_before);
        assert!(vm.known_page(gpa));
        drop(allocator);
        assert_eq!(test_calls("unmap"), unmaps + 1);
        assert!(!vm.known_page(gpa));
    }

    #[test]
    fn lazy_pressure_decommits_free_runs_with_no_gpa_withdrawal_and_keeps_exact_charge() {
        use crate::windows::profile::test_calls;
        let vm = Partition::shared().unwrap();
        let pending = std::mem::take(&mut vm.storage.addresses.lock().unwrap().retired);
        vm.retire_pages(pending);
        let allocator = dense::Allocator::with_warm_limit(2);
        let allocate = || {
            Storage::new(
                &vm,
                Backing::Private(allocator.allocate_reserved(&vm).unwrap()),
            )
            .unwrap()
        };
        let before = vm.slot_count();
        let anchor = allocate();
        let pages: Vec<_> = (0..66).map(|_| allocate()).collect();
        for page in &pages {
            unsafe {
                page.pointer().write_bytes(0xcc, PAGE);
            }
        }
        let pointers: Vec<_> = pages.iter().map(|p| p.pointer).collect();
        let unmaps = test_calls("unmap");
        drop(pages);
        assert_eq!(
            test_calls("unmap"),
            unmaps,
            "pressure retains source-VA registration"
        );
        use windows_sys::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION};
        let mut committed = 0;
        for pointer in pointers {
            let mut info = MEMORY_BASIC_INFORMATION::default();
            assert_ne!(
                unsafe { VirtualQuery(pointer as _, &mut info, std::mem::size_of_val(&info)) },
                0
            );
            assert!(info.State == MEM_COMMIT || info.State == MEM_RESERVE);
            committed += usize::from(info.State == MEM_COMMIT);
        }
        assert_eq!(
            committed, 2,
            "cached host commit obeys the exact two-page bound"
        );
        assert!(vm.storage.addresses.lock().unwrap().retired.is_empty());
        assert_eq!(vm.slot_count(), before + 1);
        let maps = test_calls("map");
        let replacements: Vec<_> = (0..66).map(|_| allocate()).collect();
        assert_eq!(
            test_calls("map"),
            maps,
            "warm reuse and cold recommit both retain their GPA registration"
        );
        for page in &replacements {
            assert_eq!(unsafe { page.pointer().cast::<u64>().read() }, 0);
        }
        drop(replacements);
        drop(anchor);
        assert_eq!(vm.slot_count(), before);
    }
    #[test]
    fn revoked_private_slot_is_remapped_or_quarantined_before_reuse() {
        use crate::windows::profile::test_calls;
        let vm = Partition::shared().unwrap();
        let pending = std::mem::take(&mut vm.storage.addresses.lock().unwrap().retired);
        vm.retire_pages(pending);
        for relocated in [false, true] {
            let allocator = dense::Allocator::with_warm_limit(8);
            let allocate = || {
                Storage::new(
                    &vm,
                    Backing::Private(allocator.allocate_reserved(&vm).unwrap()),
                )
                .unwrap()
            };
            let anchor = allocate();
            let old = allocate();
            let gpa = old.gpa;
            old.begin();
            if relocated {
                // No user PTE or external byte actor exists for this fresh owner.
                assert!(unsafe { old.retire_for_relocation() });
                old.end();
            }
            // The other case intentionally aborts a byte gate by dropping its
            // unobserved owner. Neither case has a known live GPA registration.
            drop(old);
            let pending = std::mem::take(&mut vm.storage.addresses.lock().unwrap().retired);
            vm.retire_pages(pending);
            let maps = test_calls("map");
            let replacement = allocate();
            if replacement.gpa == gpa {
                assert_eq!(
                    test_calls("map"),
                    maps + 1,
                    "a withdrawn slot cannot be called premapped"
                );
            }
            assert_eq!(unsafe { replacement.pointer().cast::<u64>().read() }, 0);
            drop(replacement);
            drop(anchor);
        }
    }
    #[test]
    fn lazy_idle_arenas_reuse_whole_working_sets_and_evict_whole_ranges_at_pressure() {
        use crate::windows::profile::test_calls;
        let vm = Partition::shared().unwrap();
        let allocator = dense::Allocator::with_warm_limit(512);
        let allocate = || {
            Storage::new(
                &vm,
                Backing::Private(allocator.allocate_reserved(&vm).unwrap()),
            )
            .unwrap()
        };
        let live = vm.slot_count();
        let maps = test_calls("map");
        let unmaps = test_calls("unmap");
        let decommits = test_calls("lazy_decommit");
        let mut addresses = BTreeSet::new();
        for cycle in 0..3 {
            let pages: Vec<_> = (0..512).map(|_| allocate()).collect();
            let current: BTreeSet<_> = pages.iter().map(|p| p.gpa).collect();
            if cycle == 0 {
                addresses = current;
            } else {
                assert_eq!(current, addresses);
            }
            assert_eq!(vm.slot_count(), live + 512);
            for p in &pages {
                assert_eq!(unsafe { p.pointer().cast::<u64>().read() }, 0);
                unsafe {
                    p.pointer().write_bytes(0xa5, PAGE);
                }
            }
            drop(pages);
            assert_eq!(vm.slot_count(), live);
            assert_eq!(test_calls("map"), maps + 1);
            assert_eq!(test_calls("unmap"), unmaps);
            assert_eq!(test_calls("lazy_decommit"), decommits);
        }
        let pages: Vec<_> = (0..513).map(|_| allocate()).collect();
        let extra = pages[512].gpa;
        drop(pages);
        assert_eq!(test_calls("map"), maps + 2);
        assert_eq!(
            test_calls("unmap"),
            unmaps + 1,
            "pressure prefers the complete 512-page idle arena"
        );
        assert_eq!(test_calls("lazy_decommit"), decommits);
        assert!(addresses.iter().all(|gpa| !vm.known_page(*gpa)));
        assert!(vm.known_page(extra));
        assert_eq!(vm.slot_count(), live);
        drop(allocator);
        assert_eq!(test_calls("unmap"), unmaps + 2);
        assert!(!vm.known_page(extra));
    }

    #[test]
    fn lazy_pressure_recommit_is_zero_and_coherent_on_twenty_native_vcpus() {
        use crate::windows::{profile::test_calls, Exit, Machine, Permissions};
        use trames_execution::X86_64UserState;
        use windows_sys::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION};
        const CODE: u64 = 0x400000;
        const DATA: u64 = 0x1_0000_0000;
        let vm = Partition::shared().unwrap();
        let allocator = dense::Allocator::with_warm_limit(0);
        let allocate = || {
            Storage::new(
                &vm,
                Backing::Private(allocator.allocate_reserved(&vm).unwrap()),
            )
            .unwrap()
        };
        let anchor = allocate();
        let mut code = vec![0x90; 64];
        code[..10].copy_from_slice(&[0x48, 0x8b, 0x1f, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
        code[32..39].copy_from_slice(&[0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
        let mut machines: Vec<_> = (0..20)
            .map(|_| {
                let mut machine = Machine::new().unwrap();
                machine.map_page(CODE, &code, Permissions::RX).unwrap();
                machine
            })
            .collect();
        assert_eq!(
            machines
                .iter()
                .map(|m| m.cpu.id)
                .collect::<BTreeSet<_>>()
                .len(),
            20
        );
        let execute = |machine: &mut Machine, offset| {
            let mut state = X86_64UserState::for_exec(CODE + offset, 0x701000);
            state.regs.rdi = DATA;
            machine.restore_user(&state).unwrap();
            assert!(matches!(machine.run().unwrap(), Exit::Syscall));
            machine.checkpoint_user().unwrap().regs.rbx
        };
        let mut gpa = None;
        for cycle in 0..10u64 {
            let owner = allocate();
            assert_eq!(*gpa.get_or_insert(owner.gpa), owner.gpa);
            for machine in &mut machines {
                machine.map(DATA, Some((owner.gpa, false, false))).unwrap();
                assert_eq!(
                    execute(machine, 0),
                    0,
                    "fresh recommit on every cached vCPU"
                );
            }
            // Every vCPU is stopped; no byte reference or active guest actor.
            unsafe {
                owner.pointer().cast::<u64>().write(713 + cycle);
            }
            for machine in &mut machines {
                assert_eq!(execute(machine, 0), 713 + cycle);
            }
            for machine in &mut machines {
                machine.map(DATA, None).unwrap();
                execute(machine, 32);
                machine.after_flush(); // real monitor ACK before releasing owner
            }
            let pointer = owner.pointer;
            let unmaps = test_calls("unmap");
            let maps = test_calls("map");
            drop(owner);
            assert_eq!(test_calls("unmap"), unmaps);
            assert_eq!(test_calls("map"), maps);
            let mut info = MEMORY_BASIC_INFORMATION::default();
            assert_ne!(
                unsafe { VirtualQuery(pointer as _, &mut info, std::mem::size_of_val(&info)) },
                0
            );
            assert_eq!(
                info.State, MEM_RESERVE,
                "zero-cache pressure releases real host commit"
            );
        }
        drop(anchor);
        drop(allocator);
        eprintln!("WHPX_LAZY_RECOMMIT vcpus=20 cycles=10 all_zero_and_updated_reads=passed");
    }
}
