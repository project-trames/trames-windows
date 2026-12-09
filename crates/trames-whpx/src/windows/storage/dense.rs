// SPDX-License-Identifier: GPL-3.0-or-later
//! Released slots stay committed and GPA-registered in a bounded lazy cache.
//! Pressure first retires whole idle arenas, then coalesces decommit of free
//! slots without withdrawing their registered VA. Live slots never change.
use super::*;
const LENGTH: usize = trames_memory::HARDWARE_MAPPING_CHUNK_SIZE as usize;
const SLOTS: usize = LENGTH / PAGE;
// Independent private/dense caches: at most 128 MiB free committed RAM total.
const WARM_SLOTS: usize = 64 * 1024 * 1024 / PAGE;
#[derive(Default, Clone)]
pub(super) struct Allocator(Arc<Mutex<Available>>);
struct Available {
    arenas: BTreeMap<usize, Slots>,
    nonfull: BTreeSet<usize>,
    idle: BTreeSet<usize>,
    warm: usize,
    warm_limit: usize,
}
impl Default for Available {
    fn default() -> Self {
        Self {
            arenas: BTreeMap::new(),
            nonfull: BTreeSet::new(),
            idle: BTreeSet::new(),
            warm: 0,
            warm_limit: WARM_SLOTS,
        }
    }
}
struct Slots {
    arena: Weak<Arena>,
    // Only completely free arenas need a cache lease. The production Partition
    // already has a process-lifetime owner; no new lifetime/service thread.
    idle: Option<Arc<Arena>>,
    free: Vec<Free>,
    warm: usize,
}
struct Free {
    slot: usize,
    premapped: bool,
    committed: bool,
    warm: bool,
    dirty: bool,
}
struct Arena(Arc<range::Range>);
enum Recycle {
    Cold,
    Mapped,
}
pub(super) struct Page {
    arena: Arc<Arena>,
    slot: usize,
    allocator: Allocator,
    committed: bool,
    recycle: Recycle,
    pub(super) premapped: bool,
}
impl Available {
    fn retire_idle(&mut self, base: usize) -> Arc<Arena> {
        self.idle.remove(&base);
        self.nonfull.remove(&base);
        let slots = self.arenas.remove(&base).unwrap();
        debug_assert_eq!(slots.free.len(), SLOTS);
        self.warm -= slots.warm;
        slots.idle.unwrap()
    }
    fn trim(&mut self) -> Vec<Arc<Arena>> {
        let mut retired = Vec::new();
        if self.warm > self.warm_limit {
            let _measurement = super::super::profile::enter("lazy_trim");
            // Hysteresis: one pressure event makes room for 16 MiB of returns
            // at the default limit. Ordinary release changes metadata only.
            let target = self.warm_limit * 3 / 4;
            while self.warm > target {
                let Some(base) = self
                    .idle
                    .iter()
                    .copied()
                    .max_by_key(|base| self.arenas[base].warm)
                else {
                    break;
                };
                retired.push(self.retire_idle(base));
            }
            let mut remaining = self.warm.saturating_sub(target);
            for slots in self.arenas.values_mut() {
                if remaining == 0 {
                    break;
                }
                if slots.warm == 0 {
                    continue;
                }
                let arena = slots.arena.upgrade().expect("live arena or idle lease");
                // Preserve the allocation LIFO: reclaim older free owners,
                // sorting only this pressure work by physical slot for batching.
                let mut selected: Vec<_> = (0..slots.free.len())
                    .filter(|&i| slots.free[i].warm)
                    .take(remaining)
                    .collect();
                selected.sort_unstable_by_key(|&i| slots.free[i].slot);
                let mut first = 0;
                while first < selected.len() {
                    let mut end = first + 1;
                    while end < selected.len()
                        && slots.free[selected[end]].slot == slots.free[selected[end - 1]].slot + 1
                    {
                        end += 1;
                    }
                    let _decommit = super::super::profile::enter("lazy_decommit");
                    // Only free owners participate. The allocator lock excludes
                    // recommit/reuse of this run during the OS operation; it
                    // never covers a WHP map/unmap or any guest execution.
                    // WHP registers source VA, including reserved pages (the
                    // same contract as fresh reserved arenas). Recommit is OS
                    // demand-zero; no stale PFN survives the MM transition.
                    assert_ne!(
                        unsafe {
                            VirtualFree(
                                arena
                                    .0
                                    .pointer()
                                    .add(slots.free[selected[first]].slot * PAGE)
                                    .cast(),
                                (end - first) * PAGE,
                                MEM_DECOMMIT,
                            )
                        },
                        0,
                        "decommit lazy free run"
                    );
                    for &i in &selected[first..end] {
                        let free = &mut slots.free[i];
                        free.warm = false;
                        free.committed = false;
                        free.dirty = false;
                        // The source VA reservation and GPA registration stay.
                        free.premapped = true;
                    }
                    let count = end - first;
                    remaining -= count;
                    slots.warm -= count;
                    self.warm -= count;
                    first = end;
                }
            }
        }
        // Also bound idle VA/GPA reservations, even after partial decommit.
        let idle_limit = self.warm_limit.div_ceil(SLOTS);
        while self.idle.len() > idle_limit {
            retired.push(self.retire_idle(*self.idle.first().unwrap()));
        }
        retired
    }
}
impl Page {
    pub(super) fn pointer(&self) -> *mut u8 {
        self.arena.0.pointer().wrapping_add(self.slot * PAGE)
    }
    pub(super) fn gpa(&self) -> u64 {
        self.arena.0.physical_address() + (self.slot * PAGE) as u64
    }
    /// Only Storage's final, known-mapped owner can choose this path. Frozen
    /// Views/old roots already retain live owners until their original join/ACK.
    pub(super) fn try_recycle(&mut self) -> bool {
        debug_assert!(matches!(self.recycle, Recycle::Cold));
        self.recycle = Recycle::Mapped;
        true
    }
}
impl Drop for Page {
    fn drop(&mut self) {
        let base = self.arena.0.pointer() as usize;
        if matches!(self.recycle, Recycle::Mapped) {
            let retired = {
                let mut available = self.allocator.0.lock().unwrap();
                let slots = available.arenas.get_mut(&base).expect("live arena");
                slots.free.push(Free {
                    slot: self.slot,
                    premapped: true,
                    committed: true,
                    warm: true,
                    dirty: true,
                });
                slots.warm += 1;
                if slots.free.len() == SLOTS {
                    slots.idle = Some(self.arena.clone());
                    available.idle.insert(base);
                }
                available.nonfull.insert(base);
                available.warm += 1;
                let _measurement = super::super::profile::enter("warm_page_release");
                available.trim()
            };
            // One whole native withdrawal per victim; no allocator/address
            // lock is held across WHP or final arena teardown.
            drop(retired);
            return;
        }
        let _measurement = super::super::profile::enter("cold_page_release");
        // Aborted/withdrawn/relocated owners retain the original cold contract.
        if self.committed {
            assert_ne!(
                unsafe { VirtualFree(self.pointer().cast(), PAGE, MEM_DECOMMIT) },
                0
            );
        }
        let mut available = self.allocator.0.lock().unwrap();
        let slots = available.arenas.get_mut(&base).expect("live arena");
        slots.free.push(Free {
            slot: self.slot,
            premapped: false,
            committed: false,
            warm: false,
            dirty: false,
        });
        if slots.free.len() == SLOTS {
            let slots = available.arenas.remove(&base).unwrap();
            available.nonfull.remove(&base);
            available.idle.remove(&base);
            available.warm -= slots.warm;
            // No idle lease existed while this live cold Page was outstanding.
            debug_assert!(slots.idle.is_none());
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
                let was_idle = slots.idle.take().is_some();
                if free.warm {
                    slots.warm -= 1;
                }
                let full = slots.free.is_empty();
                if was_idle {
                    available.idle.remove(&base);
                }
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
                    idle: None,
                    warm: if committed { SLOTS - 1 } else { 0 },
                    free: (1..SLOTS)
                        .rev()
                        .map(|slot| Free {
                            slot,
                            premapped: true,
                            committed,
                            warm: committed,
                            dirty: false,
                        })
                        .collect(),
                },
            );
            available.nonfull.insert(base);
            available.warm += if committed { SLOTS - 1 } else { 0 };
            let retired = available.trim();
            drop(available);
            drop(retired);
            (
                arena,
                Free {
                    slot: 0,
                    premapped: true,
                    committed,
                    warm: false,
                    dirty: false,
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
        if free.dirty {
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
