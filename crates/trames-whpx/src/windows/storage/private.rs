// SPDX-License-Identifier: GPL-3.0-or-later
//! Dense host reservations for canonical 4KiB pages. GPA mappings, byte gates
//! and guest resident charges remain per page; unused slots are uncommitted.
use super::*;
const WINDOW: usize = 1 << 20;
const SLOTS: usize = WINDOW / PAGE;
#[derive(Default, Clone)]
pub(super) struct Allocator(Arc<Mutex<Available>>);
#[derive(Default)]
struct Available {
    arenas: BTreeMap<usize, Slots>,
    nonfull: BTreeSet<usize>,
}
struct Slots {
    arena: Weak<Arena>,
    free: Vec<usize>,
}
struct Arena(NonNull<u8>);
// SAFETY: immutable reservation owner; disjoint slots are committed/reclaimed
// by their unique Page. Original Storage/SharedPage gates own all byte access.
unsafe impl Send for Arena {}
unsafe impl Sync for Arena {}
impl Drop for Arena {
    fn drop(&mut self) {
        unsafe { VirtualFree(self.0.as_ptr().cast(), 0, MEM_RELEASE) };
    }
}
pub(super) struct Page {
    arena: Arc<Arena>,
    slot: usize,
    allocator: Allocator,
}
impl Page {
    pub(super) fn pointer(&self) -> *mut u8 {
        unsafe { self.arena.0.as_ptr().add(self.slot * PAGE) }
    }
}
impl Drop for Page {
    fn drop(&mut self) {
        // Storage has already synchronously unmapped this exact GPA. Decommit
        // releases its charge and makes a reused slot demand-zero again.
        assert_ne!(
            unsafe { VirtualFree(self.pointer().cast(), PAGE, MEM_DECOMMIT) },
            0
        );
        let base = self.arena.0.as_ptr() as usize;
        let mut available = self.allocator.0.lock().unwrap();
        let slots = available.arenas.get_mut(&base).expect("live private arena");
        slots.free.push(self.slot);
        if slots.free.len() == SLOTS {
            available.arenas.remove(&base);
            available.nonfull.remove(&base);
        } else {
            available.nonfull.insert(base);
        }
        // The last Arc releases the reservation after this allocator lock.
    }
}
impl Allocator {
    pub(super) fn allocate(&self) -> std::result::Result<Page, MemoryError> {
        let selected = {
            let mut available = self.0.lock().unwrap();
            available.nonfull.first().copied().map(|base| {
                let slots = available.arenas.get_mut(&base).unwrap();
                let arena = slots.arena.upgrade().expect("live nonfull private arena");
                let slot = slots.free.pop().unwrap();
                if slots.free.is_empty() {
                    available.nonfull.remove(&base);
                }
                (arena, slot)
            })
        };
        let (arena, slot) = if let Some(selected) = selected {
            selected
        } else {
            let pointer =
                unsafe { VirtualAlloc(std::ptr::null(), WINDOW, MEM_RESERVE, PAGE_READWRITE) };
            let arena = Arc::new(Arena(
                NonNull::new(pointer.cast()).ok_or(MemoryError::BackingIo(12))?,
            ));
            let base = arena.0.as_ptr() as usize;
            let mut available = self.0.lock().unwrap();
            available.arenas.insert(
                base,
                Slots {
                    arena: Arc::downgrade(&arena),
                    free: (1..SLOTS).rev().collect(),
                },
            );
            available.nonfull.insert(base);
            (arena, 0)
        };
        let page = Page {
            arena,
            slot,
            allocator: self.clone(),
        };
        // No allocator lock spans an OS call. The reserved slot is exclusive,
        // and failure drops it through the same reclamation path.
        let pointer =
            unsafe { VirtualAlloc(page.pointer().cast(), PAGE, MEM_COMMIT, PAGE_READWRITE) };
        if pointer.is_null() {
            return Err(MemoryError::BackingIo(12));
        }
        Ok(page)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pages_share_reservations_but_reclaim_and_zero_independently() {
        let allocator = Allocator::default();
        let mut pages: Vec<_> = (0..SLOTS).map(|_| allocator.allocate().unwrap()).collect();
        assert_eq!(allocator.0.lock().unwrap().arenas.len(), 1);
        assert!(pages[..SLOTS]
            .iter()
            .all(|p| Arc::ptr_eq(&p.arena, &pages[0].arena)));
        let old = pages.remove(7);
        let address = old.pointer();
        unsafe { std::ptr::write_bytes(address, 0xa5, PAGE) };
        drop(old);
        // Allocation prefers the first reservation with a free slot.
        let replacement = allocator.allocate().unwrap();
        assert_eq!(replacement.pointer(), address);
        let extra = allocator.allocate().unwrap();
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
