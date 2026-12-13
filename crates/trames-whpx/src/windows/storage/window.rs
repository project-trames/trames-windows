// SPDX-License-Identifier: GPL-3.0-or-later
//! Register stable host storage in 64 KiB units without populating adjacent
//! user PTEs. Each actually admitted 4 KiB page still owns its own byte gate.
use super::*;

pub(super) type Windows = Mutex<BTreeMap<ImportKey, Weak<Window>>>;

pub(super) struct Window {
    partition: Arc<Partition>,
    key: ImportKey,
    mapping: ManuallyDrop<SharedMapping>,
    gpa: u64,
}

impl Pool {
    fn windows_for(&self, (volume, file, base): ImportKey) -> &Windows {
        let block = base / EXTENT as u64;
        let hash = (file ^ volume.rotate_left(17)).wrapping_mul(0x9e3779b97f4a7c15);
        &self.windows[((hash >> 32) ^ block ^ (block >> 9)) as usize % IMPORT_SHARDS]
    }
}

impl Window {
    // Only an entire, naturally aligned physical interval covered by this
    // retained mapping is eligible. Never round the allocation outwards.
    pub(super) fn backing(
        vm: &Arc<Partition>,
        mapping: &SharedMapping,
        (volume, file, offset): ImportKey,
    ) -> Option<Backing> {
        if !mapping.writable() {
            return None;
        }
        let within = offset as usize % EXTENT;
        let at = mapping.allocation_offset().checked_sub(within)?;
        if at.checked_add(EXTENT)? > mapping.allocation_len() {
            return None;
        }
        let key = (volume, file, offset - within as u64);
        let wait = super::super::profile::enter("import_window_wait");
        let mut windows = vm.storage.windows_for(key).lock().unwrap();
        drop(wait);
        if let Some(window) = windows.get(&key).and_then(Weak::upgrade) {
            super::super::profile::count("import_window_reuse", 1);
            return Some(Backing::Window(window, within));
        }
        let mapping = mapping.with_offset(at)?;
        let gpa = {
            let mut a = vm.storage.addresses.lock().unwrap();
            if let Some(gpa) = a.free_windows.pop() {
                gpa
            } else {
                let gpa = FIRST_GPA + a.next;
                if gpa + EXTENT as u64 > 1 << 36 {
                    return None;
                }
                a.next += EXTENT as u64;
                gpa
            }
        };
        let status = {
            let _new = super::super::profile::enter("map_storage_new");
            let _import = super::super::profile::enter("map_storage_imported");
            let _window = super::super::profile::enter("map_import_window");
            // SAFETY: the whole source interval remains owned by Window until
            // successful unmap. The new GPA interval is exclusive to this owner.
            unsafe {
                vm.api.map(
                    vm.handle,
                    mapping.pointer().cast(),
                    gpa,
                    EXTENT as u64,
                    WHvMapGpaRangeFlagRead | WHvMapGpaRangeFlagWrite | WHvMapGpaRangeFlagExecute,
                )
            }
        };
        if status < 0 {
            vm.storage.addresses.lock().unwrap().free_windows.push(gpa);
            super::super::profile::count("import_window_fallback", 1);
            return None;
        }
        let window = Arc::new(Self {
            partition: vm.clone(),
            key,
            mapping: ManuallyDrop::new(mapping),
            gpa,
        });
        windows.insert(key, Arc::downgrade(&window));
        Some(Backing::Window(window, within))
    }

    pub(super) fn pointer(&self, within: usize) -> usize {
        self.mapping.pointer() as usize + within
    }

    pub(super) fn gpa(&self, within: usize) -> u64 {
        self.gpa + within as u64
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let vm = &self.partition;
        {
            let mut windows = vm.storage.windows_for(self.key).lock().unwrap();
            if windows
                .get(&self.key)
                .is_some_and(|w| std::ptr::eq(w.as_ptr(), self))
            {
                windows.remove(&self.key);
            }
        }
        let _retire = super::super::profile::enter("unmap_retire");
        let _window = super::super::profile::enter("unmap_import_window");
        // No leaf, alias or host borrower can outlive its page's Arc<Window>.
        // A failure quarantines both GPA and the retained host mapping.
        if unsafe { vm.api.unmap(vm.handle, self.gpa, EXTENT as u64) } >= 0 {
            vm.storage
                .addresses
                .lock()
                .unwrap()
                .free_windows
                .push(self.gpa);
            unsafe { ManuallyDrop::drop(&mut self.mapping) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::profile::test_calls;

    #[test]
    fn concurrent_window_imports_share_registration_but_keep_page_gates() {
        let vm = Partition::shared().unwrap();
        let file = trames_shared::SharedFile::anonymous().unwrap();
        file.set_len(65536).unwrap();
        let base = unsafe { SharedMapping::from_shared_file(file.map(0, EXTENT).unwrap()) };
        let maps = test_calls("map_import_window");
        let unmaps = test_calls("unmap_import_window");
        let barrier = std::sync::Barrier::new(8);
        let mut pages = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|i| {
                    let mapping = base.with_offset(i * PAGE).unwrap();
                    let (barrier, vm) = (&barrier, &vm);
                    scope.spawn(move || {
                        barrier.wait();
                        vm.import(mapping).unwrap()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|w| w.join().unwrap())
                .collect::<Vec<_>>()
        });
        let gpa = pages[0].physical_address();
        assert!(!vm.known_page(gpa + 8 * PAGE as u64));
        for i in 8..16 {
            pages.push(vm.import(base.with_offset(i * PAGE).unwrap()).unwrap());
        }
        for (i, page) in pages.iter().enumerate() {
            assert_eq!(page.physical_address(), gpa + (i * PAGE) as u64);
        }
        let alias = unsafe { SharedMapping::from_shared_file(file.map(0, EXTENT).unwrap()) };
        let first = vm.import(alias).unwrap();
        assert_eq!(first.physical_address(), gpa);
        first.begin_host_access();
        let wait = vm
            .wait_for_lease(pages[0].physical_address())
            .unwrap()
            .0
            .unwrap();
        assert!(vm
            .wait_for_lease(pages[1].physical_address())
            .unwrap()
            .0
            .is_none());
        first.end_host_access();
        assert!(wait.ready());
        drop(pages);
        assert!(!vm.known_page(gpa + PAGE as u64));
        let second = vm.import(base.with_offset(PAGE).unwrap()).unwrap();
        assert_eq!(second.physical_address(), gpa + PAGE as u64);
        drop(first);
        assert_eq!(test_calls("map_import_window"), maps + 1);
        assert_eq!(test_calls("unmap_import_window"), unmaps);
        drop(second);
        assert_eq!(test_calls("unmap_import_window"), unmaps + 1);
        assert!(!vm.known_page(gpa));
        assert!(vm
            .storage
            .addresses
            .lock()
            .unwrap()
            .free_windows
            .contains(&gpa));
    }

    #[test]
    fn sparse_windows_recycle_after_competing_import_and_last_release() {
        const SLOTS: usize = 128;
        let vm = Partition::shared().unwrap();
        let file = trames_shared::SharedFile::anonymous().unwrap();
        file.set_len(SLOTS * EXTENT).unwrap();
        let base = unsafe { SharedMapping::from_shared_file(file.map(0, SLOTS * EXTENT).unwrap()) };
        let before = vm.slot_count();
        let maps = test_calls("map_import_window");
        let unmaps = test_calls("unmap_import_window");
        let sparse = || {
            (0..SLOTS)
                .map(|i| vm.import(base.with_offset(i * EXTENT).unwrap()).unwrap())
                .collect::<Vec<_>>()
        };
        let pages = sparse();
        assert_eq!(vm.slot_count(), before + SLOTS);
        for page in &pages {
            assert!(!vm.known_page(page.physical_address() + PAGE as u64));
        }
        assert_eq!(test_calls("map_import_window"), maps + SLOTS as u64);
        let barrier = std::sync::Barrier::new(2);
        let replaced = std::thread::scope(|scope| {
            let gate = &barrier;
            scope.spawn(move || {
                for page in pages {
                    gate.wait();
                    drop(page);
                }
            });
            (0..SLOTS)
                .map(|i| {
                    barrier.wait();
                    vm.import(base.with_offset(i * EXTENT).unwrap()).unwrap()
                })
                .collect::<Vec<_>>()
        });
        for page in &replaced {
            assert!(vm.known_page(page.physical_address()));
            page.begin_host_access();
            let wait = vm
                .wait_for_lease(page.physical_address())
                .unwrap()
                .0
                .unwrap();
            page.end_host_access();
            assert!(wait.ready());
        }
        drop(replaced);
        assert_eq!(vm.slot_count(), before);
        assert_eq!(
            test_calls("map_import_window") - maps,
            test_calls("unmap_import_window") - unmaps
        );
        let high = vm.storage.addresses.lock().unwrap().next;
        drop(sparse());
        assert_eq!(vm.storage.addresses.lock().unwrap().next, high);
    }

    #[test]
    fn short_shared_allocation_stays_page_sized() {
        let vm = Partition::shared().unwrap();
        let file = trames_shared::SharedFile::anonymous().unwrap();
        file.set_len(4096).unwrap();
        let base = unsafe { SharedMapping::from_shared_file(file.map(0, PAGE).unwrap()) };
        let maps = test_calls("map_import_window");
        let page = vm.import(base).unwrap();
        assert!(vm.known_page(page.physical_address()));
        assert_eq!(test_calls("map_import_window"), maps);
    }
}
