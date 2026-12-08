// SPDX-License-Identifier: GPL-3.0-or-later
//! Canonical page arenas. Warm released slots keep their existing GPA mapping;
//! cold pressure uses the original bounded retirement batch before decommit.
use super::*;
const LENGTH: usize = trames_memory::HARDWARE_MAPPING_CHUNK_SIZE as usize;
const SLOTS: usize = LENGTH / PAGE;
// Private and dense allocators have independent pools: <=128 MiB combined.
const WARM_SLOTS: usize = 64 * 1024 * 1024 / PAGE;
#[derive(Default, Clone)]
pub(super) struct Allocator(Arc<Mutex<Available>>);
struct Available {
    arenas: BTreeMap<usize, Slots>,
    nonfull: BTreeSet<usize>,
    warm: usize,
    warm_limit: usize,
}
impl Default for Available {
    fn default() -> Self {
        Self {
            arenas: BTreeMap::new(),
            nonfull: BTreeSet::new(),
            warm: 0,
            warm_limit: WARM_SLOTS,
        }
    }
}
struct Slots {
    arena: Weak<Arena>,
    free: Vec<Free>,
    // Includes reserved warm returns until Page::drop puts them in free.
    warm: usize,
}
struct Free {
    slot: usize,
    premapped: bool,
    committed: bool,
    warm: bool,
}
struct Arena(Arc<range::Range>);
enum Recycle {
    Cold,
    Warm,
    FinalCandidate,
}
pub(super) struct Page {
    arena: Arc<Arena>,
    slot: usize,
    allocator: Allocator,
    committed: bool,
    recycle: Recycle,
    pub(super) premapped: bool,
}
impl Page {
    pub(super) fn pointer(&self) -> *mut u8 {
        self.arena.0.pointer().wrapping_add(self.slot * PAGE)
    }
    pub(super) fn gpa(&self) -> u64 {
        self.arena.0.physical_address() + (self.slot * PAGE) as u64
    }
    /// Only Storage's final owner may call this, while its GPA is still mapped.
    /// Frozen Views retain the actual HardwareStorage Arc; removal/replacement
    /// advances Runtime's mapping journal before an inactive root can reenter.
    /// Control tables similarly retain their owner through the full-TLB ack.
    pub(super) fn try_recycle(&mut self) -> bool {
        debug_assert!(matches!(self.recycle, Recycle::Cold));
        let base = self.arena.0.pointer() as usize;
        let mut available = self.allocator.0.lock().unwrap();
        let slots = available.arenas.get(&base).expect("live dense arena");
        if slots.free.len() + 1 == SLOTS {
            // Recheck in drop: another allocator can consume a free slot.
            self.recycle = Recycle::FinalCandidate;
        } else if available.warm < available.warm_limit {
            available.warm += 1;
            available.arenas.get_mut(&base).unwrap().warm += 1;
            self.recycle = Recycle::Warm;
        } else {
            return false; // retain Storage's original 64-page cold batching.
        }
        true
    }
}
impl Drop for Page {
    fn drop(&mut self) {
        let base = self.arena.0.pointer() as usize;
        if !matches!(self.recycle, Recycle::Cold) {
            let mut available = self.allocator.0.lock().unwrap();
            if available.arenas[&base].free.len() + 1 == SLOTS {
                let slots = available.arenas.remove(&base).unwrap();
                available.nonfull.remove(&base);
                available.warm -= slots.warm;
                // No per-page withdrawal/decommit. The last Arc releases this
                // entire 2 MiB registration after the allocator lock is gone.
                return;
            }
            if matches!(self.recycle, Recycle::Warm) || available.warm < available.warm_limit {
                let _measurement = super::super::profile::enter("warm_page_release");
                if matches!(self.recycle, Recycle::FinalCandidate) {
                    available.warm += 1;
                    available.arenas.get_mut(&base).unwrap().warm += 1;
                }
                available.arenas.get_mut(&base).unwrap().free.push(Free {
                    slot: self.slot,
                    premapped: true,
                    committed: true,
                    warm: true,
                });
                available.nonfull.insert(base);
                return;
            }
            // Rare final-candidate race at a full cache: preserve the bound,
            // without keeping the allocator lock across a native withdrawal.
            drop(available);
            if !self.arena.0.retire_page(self.slot * PAGE) {
                // Preserve bytes/GPA exactly like Storage's unmap-failure path;
                // this slot is never returned to a free list.
                std::mem::forget(self.arena.clone());
                return;
            }
        }
        let _measurement = super::super::profile::enter("cold_page_release");
        // Cold Storage retirement has completed its native unmap first.
        if self.committed {
            assert_ne!(
                unsafe { VirtualFree(self.pointer().cast(), PAGE, MEM_DECOMMIT) },
                0
            );
        }
        let mut available = self.allocator.0.lock().unwrap();
        let slots = available.arenas.get_mut(&base).expect("live dense arena");
        slots.free.push(Free {
            slot: self.slot,
            premapped: false,
            committed: false,
            warm: false,
        });
        if slots.free.len() == SLOTS {
            let warm = slots.warm;
            available.arenas.remove(&base);
            available.nonfull.remove(&base);
            available.warm -= warm;
        } else {
            available.nonfull.insert(base);
        }
    }
}
impl Allocator {
    #[cfg(test)]
    pub(super) fn with_warm_limit(slots: usize) -> Self {
        Self(Arc::new(Mutex::new(Available {
            warm_limit: slots,
            ..Available::default()
        })))
    }
    pub(super) fn allocate(&self, vm: &Arc<Partition>) -> std::result::Result<Page, MemoryError> {
        self.allocate_mode(vm, true)
    }
    pub(super) fn allocate_reserved(
        &self,
        vm: &Arc<Partition>,
    ) -> std::result::Result<Page, MemoryError> {
        self.allocate_mode(vm, false)
    }
    fn allocate_mode(
        &self,
        vm: &Arc<Partition>,
        committed: bool,
    ) -> std::result::Result<Page, MemoryError> {
        let selected = {
            let mut available = self.0.lock().unwrap();
            available.nonfull.first().copied().map(|base| {
                let slots = available.arenas.get_mut(&base).unwrap();
                let arena = slots.arena.upgrade().expect("live dense arena");
                let free = slots.free.pop().unwrap();
                if free.warm {
                    slots.warm -= 1;
                }
                let full = slots.free.is_empty();
                if free.warm {
                    available.warm -= 1;
                }
                if full {
                    available.nonfull.remove(&base);
                }
                (arena, free)
            })
        };
        let (arena, free) = if let Some(selected) = selected {
            selected
        } else {
            let native = if committed {
                range::Range::new(vm)?
            } else {
                range::Range::reserved(vm)?
            };
            let arena = Arc::new(Arena(native));
            let base = arena.0.pointer() as usize;
            let mut available = self.0.lock().unwrap();
            available.arenas.insert(
                base,
                Slots {
                    arena: Arc::downgrade(&arena),
                    warm: 0,
                    free: (1..SLOTS)
                        .rev()
                        .map(|slot| Free {
                            slot,
                            premapped: true,
                            committed,
                            warm: false,
                        })
                        .collect(),
                },
            );
            available.nonfull.insert(base);
            (
                arena,
                Free {
                    slot: 0,
                    premapped: true,
                    committed,
                    warm: false,
                },
            )
        };
        let mut page = Page {
            arena,
            slot: free.slot,
            allocator: self.clone(),
            premapped: free.premapped,
            committed: free.committed,
            recycle: Recycle::Cold,
        };
        if !page.committed {
            if unsafe { VirtualAlloc(page.pointer().cast(), PAGE, MEM_COMMIT, PAGE_READWRITE) }
                .is_null()
            {
                return Err(MemoryError::BackingIo(12));
            }
            page.committed = true;
        }
        if free.warm {
            let _measurement = super::super::profile::enter("warm_page_reuse");
            // The previous Storage owner is gone; no active frozen View or
            // control table can still name it. No Rust guest-byte reference.
            unsafe {
                std::ptr::write_bytes(page.pointer(), 0, PAGE);
            }
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pages_share_reservations_but_reclaim_and_zero_independently() {
        let vm = Partition::shared().unwrap();
        let allocator = Allocator::default();
        let mut pages: Vec<_> = (0..SLOTS)
            .map(|_| allocator.allocate_reserved(&vm).unwrap())
            .collect();
        assert_eq!(allocator.0.lock().unwrap().arenas.len(), 1);
        assert!(pages.iter().all(|p| Arc::ptr_eq(&p.arena, &pages[0].arena)));
        let old = pages.remove(7);
        let address = old.pointer();
        unsafe { std::ptr::write_bytes(address, 0xa5, PAGE) };
        drop(old);
        let replacement = allocator.allocate_reserved(&vm).unwrap();
        assert_eq!(replacement.pointer(), address);
        let extra = allocator.allocate_reserved(&vm).unwrap();
        assert_eq!(allocator.0.lock().unwrap().arenas.len(), 2);
        let bytes = unsafe { std::slice::from_raw_parts(replacement.pointer(), PAGE) };
        assert!(bytes.iter().all(|&b| b == 0));
        assert!(pages.iter().all(|p| p.pointer() != replacement.pointer()));
        drop(extra);
        drop(pages);
        drop(replacement);
        assert!(allocator.0.lock().unwrap().arenas.is_empty());
        assert!(allocator.0.lock().unwrap().nonfull.is_empty());
    }
}
