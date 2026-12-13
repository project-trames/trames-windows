// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in cumulative WHP call timings. No sampler, worker, or guest-byte access.
use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        OnceLock,
    },
    time::Instant,
};
const OPERATIONS: &[&str] = &[
    "tlb_request_none",
    "tlb_request_single",
    "tlb_request_full",
    "tlb_ack_full",
    "capability",
    "create",
    "delete",
    "property",
    "setup",
    "create_cpu",
    "delete_cpu",
    "map",
    "unmap",
    "set",
    "get",
    "get_xsave",
    "set_xsave",
    "run",
    "cancel",
    "synchronize",
    "mm_pause",
    "mm_resume",
    "mm_resume_mailbox",
    "mm_resume_monitor",
    "mm_tlb_flush",
    "mm_fallback_context",
    "mm_fallback_deadline",
    "mm_abort",
    "cold_user_deadline",
    "slice_renew",
    "cold_user_control",
    "cold_user_memory",
    "cold_user_lease",
    "cold_user_other",
    "admission",
    "pf_table_wait",
    "pf_install_wait",
    "pf_install_race",
    "import_window_wait",
    "import_window_reuse",
    "import_window_fallback",
    "map_import_window",
    "unmap_import_window",
    "pf_export",
    "import_wait",
    "publish",
    "publish_empty",
    "restore",
    "checkpoint",
    "checkpoint_mailbox",
    "materialize",
    "full_handoff",
    "restore_live",
    "switch",
    "evict",
    "neighbor",
    "get_property",
    "unmap_borrow",
    "unmap_retire",
    "unmap_range_drop",
    "map_borrow_restore",
    "map_storage_new",
    "map_storage_imported",
    "map_storage_reuse",
    "map_range_new",
    "query_range_residency",
    "query_range_residency_pages",
    "pf_absent",
    "pf_cached",
    "pf_upgrade",
    "pf_range_2m",
    "pf_extent_64k",
    "pf_same_va",
    "pf_history_overflow",
    "tlb_peer_requests",
    "pf_fast",
    "pf_slow",
    "sync_noop",
    "sync_range_retire",
    "sync_page_scan",
    "sync_journal_overflow",
    "sync_reset_cow",
    "sync_reset_snapshot",
    "sync_reset_oversized_change",
    "sync_reset_history_expired",
    "sync_reset_new_space",
    "sync_journal",
    "sync_incremental_scan",
    "sync_fallback_scan",
    "sync_fallback_cow",
    "sync_fallback_snapshot",
    "sync_fallback_oversized_change",
    "sync_fallback_history_expired",
    "sync_fallback_new_space",
    "sync_page_select",
    "sync_page_validate",
    "sync_pages_selected",
    "sync_pages_examined",
    "sync_pages_removed",
    "sync_chunks_examined",
    "sync_chunks_retired",
    "pf_new_zero",
    "pf_new_copy",
    "pf_retained",
    "pf_read",
    "pf_write",
    "pf_execute",
    "sync_write_candidates",
    "sync_write_time",
    "sync_write_full",
    "sync_write_refresh",
    "warm_page_reuse",
    "warm_page_release",
    "cold_page_release",
    "lazy_trim",
    "lazy_decommit",
    "shared_prepare",
    "mapping_withdraw",
    "mapping_no_present",
    "mapping_present_removed",
    "tlb_shootdown",
    "shared_pages_examined",
    "shared_pages_changed",
    "shared_tlb_flush",
    "pf_race_hit",
    "other",
];
#[cfg(test)]
static TEST_CALLS: [AtomicU64; OPERATIONS.len()] = [const { AtomicU64::new(0) }; OPERATIONS.len()];
#[cfg(test)]
pub(super) fn test_calls(operation: &str) -> u64 {
    TEST_CALLS[OPERATIONS
        .iter()
        .position(|name| *name == operation)
        .unwrap()]
    .load(Relaxed)
}
// Opt-in only. One bit per faulted virtual page in this mm, including
// remaps of a former VA. No guest addresses leave the process. Bound sparse
// histories and explicitly report missed observations instead of evicting.
type SeenChunks = parking_lot::Mutex<std::collections::BTreeMap<u64, [u64; 8]>>;
#[derive(Default)]
pub(super) struct FaultHistory(OnceLock<Box<[SeenChunks; 16]>>);
impl FaultHistory {
    pub(super) fn observe(&self, va: u64) {
        let chunk = va >> 21;
        let page = ((va >> 12) & 511) as usize;
        let shards = self.0.get_or_init(Default::default);
        let mut seen = shards[chunk as usize % shards.len()].lock();
        if seen.len() >= 512 && !seen.contains_key(&chunk) {
            count("pf_history_overflow", 1);
            return;
        }
        let word = &mut seen.entry(chunk).or_default()[page / 64];
        let bit = 1 << (page % 64);
        if *word & bit != 0 {
            count("pf_same_va", 1);
        }
        *word |= bit;
    }
}
#[derive(Default)]
struct Counter {
    calls: AtomicU64,
    ns: AtomicU64,
}
// Keep individual long pauses for the browser timeline. Concurrent vCPUs
// may park together, so the aggregate counter alone cannot give wall time.
#[derive(Default)]
struct Pauses {
    spans: Vec<[u64; 2]>,
    lost: u64,
}
impl Pauses {
    fn record(&mut self, start: u64, duration: u64) {
        if self.spans.len() < 4096 {
            self.spans.push([start, duration]);
        } else {
            self.lost += 1;
        }
    }
}
struct Profile {
    origin_unix_ns: u64,
    pauses: parking_lot::Mutex<Pauses>,
    path: PathBuf,
    start: Instant,
    next_ns: AtomicU64,
    reporting: AtomicBool,
    counters: [Counter; OPERATIONS.len()],
    syscalls: [AtomicU64; 512],
}
static PROFILE: OnceLock<Option<Profile>> = OnceLock::new();
pub(super) struct Measurement {
    profile: &'static Profile,
    operation: usize,
    start: Instant,
}
impl Measurement {
    pub(super) fn classify(&mut self, operation: &'static str) {
        self.operation = OPERATIONS
            .iter()
            .position(|name| *name == operation)
            .expect("known profile category");
    }
}
impl Drop for Measurement {
    fn drop(&mut self) {
        let counter = &self.profile.counters[self.operation];
        counter.calls.fetch_add(1, Relaxed);
        let ns = self.start.elapsed().as_nanos() as u64;
        counter.ns.fetch_add(ns, Relaxed);
        if ns >= 1_000_000 && OPERATIONS[self.operation] == "mm_pause" {
            let offset = self.start.duration_since(self.profile.start).as_nanos() as u64;
            self.profile.pauses.lock().record(offset, ns);
        }
        self.profile.report(false);
    }
}
pub(super) fn enter(operation: &'static str) -> Option<Measurement> {
    #[cfg(test)]
    TEST_CALLS[OPERATIONS
        .iter()
        .position(|name| *name == operation)
        .unwrap_or(OPERATIONS.len() - 1)]
    .fetch_add(1, Relaxed);
    let profile = PROFILE
        .get_or_init(|| {
            let path = std::env::var_os("TRAMES_WHPX_PROFILE").filter(|p| !p.is_empty())?;
            let origin_unix_ns = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_nanos() as u64;
            Some(Profile {
                origin_unix_ns,
                pauses: parking_lot::Mutex::default(),
                path: path.into(),
                start: Instant::now(),
                next_ns: AtomicU64::new(1_000_000_000),
                reporting: AtomicBool::new(false),
                counters: std::array::from_fn(|_| Counter::default()),
                syscalls: std::array::from_fn(|_| AtomicU64::new(0)),
            })
        })
        .as_ref()?;
    let operation = OPERATIONS
        .iter()
        .position(|name| *name == operation)
        .unwrap_or(OPERATIONS.len() - 1);
    Some(Measurement {
        profile,
        operation,
        start: Instant::now(),
    })
}
/// Aggregate metadata already known at the measured boundary. No extra guest
/// queries, timer or reporting IO is needed for these cardinalities.
pub(super) fn count(operation: &'static str, count: usize) {
    #[cfg(test)]
    TEST_CALLS[OPERATIONS
        .iter()
        .position(|name| *name == operation)
        .unwrap()]
    .fetch_add(count as u64, Relaxed);
    if let Some(Some(profile)) = PROFILE.get() {
        let operation = OPERATIONS
            .iter()
            .position(|name| *name == operation)
            .expect("known profile category");
        profile.counters[operation]
            .calls
            .fetch_add(count as u64, Relaxed);
    }
}
pub(super) fn syscall(number: u64) {
    if let Some(Some(profile)) = PROFILE.get() {
        let slot = usize::try_from(number)
            .ok()
            .filter(|n| *n < 511)
            .unwrap_or(511);
        profile.syscalls[slot].fetch_add(1, Relaxed);
    }
}
pub(super) fn flush() {
    if let Some(Some(profile)) = PROFILE.get() {
        profile.report(true);
    }
}
impl Profile {
    fn report(&self, force: bool) {
        let elapsed = self.start.elapsed().as_nanos() as u64;
        if !force && elapsed < self.next_ns.load(Relaxed) {
            return;
        }
        // Diagnostic writers never wait for each other. There is no lock or
        // atomic read-modify-write in the ordinary, disabled execution path.
        if self.reporting.swap(true, Relaxed) {
            return;
        }
        self.next_ns
            .store(elapsed.saturating_add(1_000_000_000), Relaxed);
        let mut line = format!(
            "{{\"pid\":{},\"elapsed_ns\":{elapsed},\"calls\":{{",
            std::process::id()
        );
        for (i, (name, counter)) in OPERATIONS.iter().zip(&self.counters).enumerate() {
            if i != 0 {
                line.push(',');
            }
            line.push_str(&format!(
                "\"{name}\":{{\"count\":{},\"ns\":{}}}",
                counter.calls.load(Relaxed),
                counter.ns.load(Relaxed)
            ));
        }
        // Move out the bounded batch before formatting or doing file I/O.
        let pauses = std::mem::take(&mut *self.pauses.lock());
        line.push_str(&format!(
            "}},\"origin_unix_ns\":{},\"pause_lost\":{},\"pauses_ns\":{:?},\"syscalls\":{{",
            self.origin_unix_ns, pauses.lost, pauses.spans
        ));
        let mut separator = "";
        for (number, counter) in self.syscalls.iter().enumerate() {
            let count = counter.load(Relaxed);
            if count != 0 {
                line.push_str(&format!("{separator}\"{number}\":{count}"));
                separator = ",";
            }
        }
        line.push_str("}}\n");
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = file.write_all(line.as_bytes());
        }
        self.reporting.store(false, Relaxed);
    }
}
