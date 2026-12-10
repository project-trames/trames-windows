// SPDX-License-Identifier: GPL-3.0-or-later
//! One control byte orders run admission against requests. It carries no guest
//! data; the scheduler/View handoff publishes that data at its existing locks.
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
pub(crate) const ORDINARY: u8 = 1;
pub(crate) const MEMORY: u8 = 2;
const RUNNING: u8 = 128;
pub(crate) const TLB: u8 = 4;
#[derive(Default)]
pub(crate) struct Requests(AtomicU8);
impl Requests {
    /// Returns whether the request met an admitted hardware run. A stopped CPU
    /// keeps the bit without issuing an idle native cancellation.
    pub(crate) fn request(&self, reason: u8) -> bool {
        self.0.fetch_or(reason, Relaxed) & RUNNING != 0
    }
    pub(crate) fn take(&self) -> u8 {
        self.0
            .fetch_and(RUNNING, std::sync::atomic::Ordering::Acquire)
            & !RUNNING
    }
    // Unlike scheduler hints this bit publishes preceding PTE/generation writes.
    pub(crate) fn request_tlb(&self) -> bool {
        self.0.fetch_or(TLB, std::sync::atomic::Ordering::Release) & RUNNING != 0
    }
    pub(crate) fn take_tlb(&self) -> bool {
        self.0.fetch_and(!TLB, std::sync::atomic::Ordering::Acquire) & TLB != 0
    }
    pub(crate) fn running(&self) -> bool {
        self.0.load(Relaxed) & RUNNING != 0
    }
    pub(crate) fn peek(&self) -> u8 {
        self.0.load(Relaxed) & !RUNNING
    }
    pub(crate) fn ordinary(&self) -> bool {
        self.0.load(Relaxed) & ORDINARY != 0
    }
    pub(crate) fn enter(&self) -> Option<Running<'_>> {
        // Either a prior request prevents entry, or its fetch_or sees RUNNING
        // and must kick this run. No separate flag/store-load handshake.
        self.0.compare_exchange(0, RUNNING, Relaxed, Relaxed).ok()?;
        Some(Running(self))
    }
}
pub(crate) struct Running<'a>(&'a Requests);
impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.0.fetch_and(!RUNNING, Relaxed);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopped_memory_request_blocks_entry_without_a_native_kick() {
        let r = Requests::default();
        assert!(!r.request(MEMORY));
        assert_eq!(r.peek(), MEMORY);
        assert!(r.enter().is_none());
        assert_eq!(r.take(), MEMORY);
        assert_eq!(r.peek(), 0);
        assert!(r.enter().is_some());
    }
    #[test]
    fn running_requests_coalesce_without_losing_the_control_upgrade() {
        let r = Requests::default();
        let run = r.enter().unwrap();
        assert!(r.request(MEMORY));
        assert!(r.request(ORDINARY));
        assert!(r.ordinary());
        drop(run);
        assert_eq!(r.take(), MEMORY | ORDINARY);
        assert!(!r.ordinary());
        assert!(r.enter().is_some());
    }
    #[test]
    fn request_racing_entry_is_either_latched_or_kicks_the_original_run() {
        use std::sync::{Arc, Barrier};
        for _ in 0..256 {
            let r = Arc::new(Requests::default());
            let barrier = Arc::new(Barrier::new(2));
            let done = Arc::new(Barrier::new(2));
            let peer = {
                let r = r.clone();
                let barrier = barrier.clone();
                let done = done.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    let kick = r.request(MEMORY);
                    done.wait();
                    kick
                })
            };
            barrier.wait();
            let run = r.enter();
            done.wait();
            let kick = peer.join().unwrap();
            assert_eq!(kick, run.is_some());
            drop(run);
            assert_eq!(r.take(), MEMORY);
        }
    }
}
