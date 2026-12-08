// SPDX-License-Identifier: GPL-3.0-or-later
//! Host-managed canonical page arenas: one native registration for fresh slots.
//! Bounded Runtime quotas keep the original demand-committed 4KiB allocator.
use super::*;
const LENGTH: usize = trames_memory::HARDWARE_MAPPING_CHUNK_SIZE as usize;
const SLOTS: usize = LENGTH / PAGE;
#[derive(Default, Clone)]
pub(super) struct Allocator(Arc<Mutex<Available>>);
#[derive(Default)]
struct Available {
    arenas: BTreeMap<usize, Slots>,
    nonfull: BTreeSet<usize>,
}
struct Slots {
    arena: Weak<Arena>,
    free: Vec<(usize, bool)>,
}
struct Arena(Arc<range::Range>);
pub(super) struct Page {
    arena: Arc<Arena>,
    slot: usize,
    allocator: Allocator,
    pub(super) premapped: bool,
}
impl Page {
    pub(super) fn pointer(&self) -> *mut u8 {
        self.arena.0.pointer().wrapping_add(self.slot * PAGE)
    }
    pub(super) fn gpa(&self) -> u64 {
        self.arena.0.physical_address() + (self.slot * PAGE) as u64
    }
}
impl Drop for Page {
    fn drop(&mut self) {
        // Storage has withdrawn this exact GPA before releasing its backing.
        // Decommit makes a reused slot fresh zeroes, not a stale private page.
        assert_ne!(
            unsafe { VirtualFree(self.pointer().cast(), PAGE, MEM_DECOMMIT) },
            0
        );
        let base = self.arena.0.pointer() as usize;
        let mut available = self.allocator.0.lock().unwrap();
        let slots = available.arenas.get_mut(&base).expect("live dense arena");
        slots.free.push((self.slot, false));
        if slots.free.len() == SLOTS {
            available.arenas.remove(&base);
            available.nonfull.remove(&base);
        } else {
            available.nonfull.insert(base);
        }
        // The final Arena drops after this lock and revokes its native extent.
    }
}
impl Allocator {
    pub(super) fn allocate(&self, vm: &Arc<Partition>) -> std::result::Result<Page, MemoryError> {
        let selected = {
            let mut available = self.0.lock().unwrap();
            available.nonfull.first().copied().map(|base| {
                let slots = available.arenas.get_mut(&base).unwrap();
                let arena = slots.arena.upgrade().expect("live dense arena");
                let (slot, premapped) = slots.free.pop().unwrap();
                if slots.free.is_empty() {
                    available.nonfull.remove(&base);
                }
                (arena, slot, premapped)
            })
        };
        let (arena, slot, premapped) = if let Some(selected) = selected {
            selected
        } else {
            let arena = Arc::new(Arena(range::Range::new(vm)?));
            let base = arena.0.pointer() as usize;
            let mut available = self.0.lock().unwrap();
            available.arenas.insert(
                base,
                Slots {
                    arena: Arc::downgrade(&arena),
                    free: (1..SLOTS).rev().map(|i| (i, true)).collect(),
                },
            );
            available.nonfull.insert(base);
            (arena, 0, true)
        };
        let page = Page {
            arena,
            slot,
            allocator: self.clone(),
            premapped,
        };
        if !premapped
            && unsafe { VirtualAlloc(page.pointer().cast(), PAGE, MEM_COMMIT, PAGE_READWRITE) }
                .is_null()
        {
            return Err(MemoryError::BackingIo(12));
        }
        Ok(page)
    }
}
