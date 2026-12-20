// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use trames_execution::ExecutionInterrupt as _;
use trames_memory::{parallel::Registry, Memory, Permissions};
trait PreparedView {
    fn hardware_view(&mut self, registry: &mut Registry) -> Option<View>;
}
impl PreparedView for Memory {
    fn hardware_view(&mut self, registry: &mut Registry) -> Option<View> {
        if self.parallel_views_quiescent() {
            SharedSpace::prepare(self, registry).unwrap();
        }
        self.parallel_view(registry)
    }
}
struct TestPage {
    owner: std::sync::Weak<dyn HardwareStorage>,
    info: HardwarePageInfo,
}
struct TestRange {
    owner: std::sync::Weak<dyn HardwareRange>,
    mapped: [u64; 8],
}
impl TestRange {
    fn pages(&self) -> usize {
        self.mapped.iter().map(|w| w.count_ones() as usize).sum()
    }
    fn contains(&self, address: u64) -> bool {
        let i = (address & (RANGE - 1)) as usize / PAGE;
        self.mapped[i / 64] & (1 << (i % 64)) != 0
    }
}
impl Executor {
    fn is_user_2m(&self, va: u64) -> bool {
        self.space().tables.binding(va).is_some_and(|b| b.large)
    }
    fn pages(&self) -> std::collections::BTreeMap<u64, TestPage> {
        self.space()
            .tables
            .bindings()
            .into_iter()
            .filter(|(_, b)| b.range.is_none())
            .map(|(va, b)| {
                (
                    va,
                    TestPage {
                        owner: Arc::downgrade(&b.owner),
                        info: b.info.unwrap(),
                    },
                )
            })
            .collect()
    }
    fn ranges(&self) -> std::collections::BTreeMap<u64, TestRange> {
        let mut ranges = std::collections::BTreeMap::new();
        for (va, binding) in self.space().tables.bindings() {
            if let Some(owner) = binding.range {
                let range = ranges
                    .entry(va & !(owner.len() as u64 - 1))
                    .or_insert_with(|| TestRange {
                        owner: Arc::downgrade(&owner),
                        mapped: [0; 8],
                    });
                let i = (va & (RANGE - 1)) as usize / PAGE;
                range.mapped[i / 64] |= 1 << (i % 64);
            }
        }
        ranges
    }
}

const CODE: u64 = 0x400000;
const DATA: u64 = 0x1_0000_0000;
fn memory(code: &[u8]) -> Memory {
    let mut memory = Memory::default();
    memory.map(CODE, 4096, Permissions::RW).unwrap();
    memory.write(CODE, code).unwrap();
    memory.protect(CODE, 4096, Permissions::RX).unwrap();
    memory.map(DATA, 4096, Permissions::RW).unwrap();
    memory.prepare_hardware().unwrap();
    memory
}
#[test]
fn host_byte_lease_returns_wait_and_recovers_after_original_wakeup() {
    let mut memory = memory(&[0x48, 0x8b, 0x1f, 0x48, 0xc7, 0xc0, 39, 0, 0, 0, 0x0f, 0x05]);
    memory.write_array(DATA, 7u64.to_le_bytes()).unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    let mut e = Executor::new().unwrap();
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.regs.rbx, 7);
    let owner = e.pages()[&DATA].owner.upgrade().unwrap();
    owner.begin_host_access();
    state.regs.rip = CODE;
    let outcome = e.run(&mut state, &mut view, Duration::from_secs(1));
    assert!(matches!(outcome, Outcome::Yield { .. }), "{outcome:?}");
    let wait = e.take_wait().expect("original storage lease has a waiter");
    assert!(!wait.ready());
    assert_eq!(state.regs.rip, CODE, "revoked load has not retired");
    unsafe {
        owner.pointer().cast::<u64>().write(99);
    }
    owner.end_host_access();
    assert!(
        wait.ready(),
        "original storage completion wakes without a polling bus"
    );
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.regs.rbx, 99);
}
#[test]
fn typed_host_atomic_races_a_running_vcpu_without_native_map_changes() {
    use trames_memory::{AtomicOp, CpuMemory};
    // mov ecx,20000; lock add dword [rdi],1; dec ecx; jnz loop; getpid
    let mut memory = memory(&[
        0xb9, 0x20, 0x4e, 0, 0, 0xf0, 0x83, 0x07, 1, 0xff, 0xc9, 0x75, 0xf8, 0xb8, 39, 0, 0, 0,
        0x0f, 0x05,
    ]);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut e = Executor::new().unwrap();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(view.read_array::<4>(DATA).unwrap(), 20_000u32.to_le_bytes());
    view.write_array(DATA, 0u32.to_le_bytes()).unwrap();
    state.regs.rip = CODE;
    let mut host_view = view.clone();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let ready = barrier.clone();
    let maps = super::super::profile::test_calls("map");
    let unmaps = super::super::profile::test_calls("unmap");
    let host = std::thread::spawn(move || {
        ready.wait();
        for _ in 0..20_000 {
            host_view.atomic_op(DATA, 4, AtomicOp::Add(1)).unwrap();
        }
    });
    barrier.wait();
    // Executor stays on the thread that owns its native vCPU.
    let outcome = e.run(&mut state, &mut view, Duration::from_secs(1));
    host.join().unwrap();
    assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    assert_eq!(view.read_array::<4>(DATA).unwrap(), 40_000u32.to_le_bytes());
    assert_eq!(super::super::profile::test_calls("map"), maps);
    assert_eq!(super::super::profile::test_calls("unmap"), unmaps);
}

#[test]
fn assignment_keeps_short_syscall_budget_and_rearms_shorter_deadline() {
    let mut memory = memory(&[0x0f, 0x05, 0xeb, 0xfc]);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    let mut e = Executor::new().unwrap();
    e.begin_assignment().unwrap();
    let mut end = None;
    for _ in 0..16 {
        assert!(matches!(
            e.run(&mut state, &mut view, Duration::from_secs(2)),
            Outcome::Syscall { .. }
        ));
        let now = e.budget.as_ref().unwrap().0;
        assert_eq!(
            *end.get_or_insert(now),
            now,
            "short syscall must not renew the assignment budget"
        );
    }
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_millis(1)),
        Outcome::Syscall { .. }
    ));
    let short = e.budget.as_ref().unwrap().0;
    assert!(short < end.unwrap());
    std::thread::sleep(Duration::from_millis(25));
    let saved = state.clone();
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(2)),
        Outcome::Yield { .. }
    ));
    assert_eq!(state, saved);
    assert!(e.budget.is_none());
    let residency = e.residency_end;
    assert!(
        matches!(
            e.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Yield { .. }
        ),
        "a cold return cannot reset the same assignment's residency cap"
    );
    assert_eq!(state, saved);
    assert_eq!(e.residency_end, residency);
    // The production worker releases its execution lease after Yield. A fresh
    // assignment owns a new residency budget, just as it owns a new quantum.
    e.finish_assignment();
    e.begin_assignment().unwrap();
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    e.finish_assignment();
    assert!(e.budget.is_none());
}

const LOAD: &[u8] = &[0x48, 0x8b, 0x1f, 0x0f, 0x05];
fn execute(
    e: &mut Executor,
    memory: &mut Memory,
    registry: &mut Registry,
    pc: u64,
) -> (Outcome, X86_64UserState) {
    let mut view = memory.hardware_view(registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(pc, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    state.regs.rbx = 73;
    let outcome = e.run(&mut state, &mut view, Duration::from_secs(1));
    drop(view);
    memory.commit_parallel().unwrap();
    (outcome, state)
}
fn load(e: &mut Executor, memory: &mut Memory, registry: &mut Registry, expected: u64) {
    let (outcome, state) = execute(e, memory, registry, CODE);
    assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    assert_eq!(state.regs.rbx, expected);
}
#[test]
fn cached_roots_isolate_same_addresses_without_repeated_shadow_faults() {
    let mut a = memory(LOAD);
    a.write_array(DATA, 11u64.to_le_bytes()).unwrap();
    let mut b = a.clone();
    b.write_array(DATA, 22u64.to_le_bytes()).unwrap();
    b.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut e = Executor::new().unwrap();
    load(&mut e, &mut a, &mut registry, 11);
    let first = e.machine.root_address();
    load(&mut e, &mut b, &mut registry, 22);
    let second = e.machine.root_address();
    assert_eq!(first, second, "private monitor root is reused across mms");
    let faults = e.shadow_faults;
    for _ in 0..16 {
        load(&mut e, &mut a, &mut registry, 11);
        assert_eq!(e.machine.root_address(), first);
        load(&mut e, &mut b, &mut registry, 22);
        assert_eq!(e.machine.root_address(), second);
    }
    assert_eq!(
        e.shadow_faults, faults,
        "warm mm switches must not rebuild translations"
    );
    assert_eq!(e.mapped_bytes(), 2 * PAGE);
}
#[test]
fn cached_root_revalidates_inactive_protection_replacement_and_cow() {
    let mut code = LOAD.to_vec();
    code.resize(16, 0x90);
    code.extend_from_slice(&[0x48, 0x89, 0x1f, 0x0f, 0x05]); // mov [rdi], rbx; syscall
    let mut a = memory(&code);
    a.write_array(DATA, 11u64.to_le_bytes()).unwrap();
    let mut b = memory(LOAD);
    b.write_array(DATA, 22u64.to_le_bytes()).unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut e = Executor::new().unwrap();
    load(&mut e, &mut a, &mut registry, 11);
    load(&mut e, &mut b, &mut registry, 22);
    a.protect(DATA, PAGE as u64, Permissions::R).unwrap();
    let (outcome, _) = execute(&mut e, &mut a, &mut registry, CODE + 16);
    assert!(
        matches!(outcome, Outcome::Fault(Fault::Memory { .. })),
        "{outcome:?}"
    );
    load(&mut e, &mut b, &mut registry, 22);
    a.unmap(DATA, PAGE as u64).unwrap();
    let (outcome, _) = execute(&mut e, &mut a, &mut registry, CODE);
    assert!(
        matches!(outcome, Outcome::Fault(Fault::Memory { .. })),
        "{outcome:?}"
    );
    load(&mut e, &mut b, &mut registry, 22);
    a.map(DATA, PAGE as u64, Permissions::RW).unwrap();
    a.write_array(DATA, 33u64.to_le_bytes()).unwrap();
    load(&mut e, &mut a, &mut registry, 33);
    load(&mut e, &mut b, &mut registry, 22);
    let mut child = a.clone();
    child.prepare_hardware().unwrap();
    let (outcome, _) = execute(&mut e, &mut a, &mut registry, CODE + 16);
    assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    load(&mut e, &mut child, &mut registry, 33);
    load(&mut e, &mut a, &mut registry, 73);
    load(&mut e, &mut b, &mut registry, 22);
}
#[test]
fn retired_mm_storage_lives_until_the_original_cpu_detaches_its_root() {
    let mut e = Executor::new().unwrap();
    let mut registry = Registry::default();
    let mut previous = None;
    for index in 0..36 {
        let mut m = memory(LOAD);
        m.write_array(DATA, (index as u64).to_le_bytes()).unwrap();
        load(&mut e, &mut m, &mut registry, index as u64);
        if let Some(owner) = previous.take() {
            assert!(
                std::sync::Weak::<dyn HardwareStorage>::upgrade(&owner).is_none(),
                "previous mm must retire after root detachment"
            );
        }
        let owner = e.pages()[&DATA].owner.clone();
        drop(m);
        assert!(
            owner.upgrade().is_some(),
            "current root retains its physical pages until detachment"
        );
        previous = Some(owner);
    }
    drop(e);
    assert!(previous.unwrap().upgrade().is_none());
}

#[test]
fn original_host_borrow_revokes_a_page_while_another_native_cpu_is_running() {
    let (ready_send, ready) = std::sync::mpsc::channel();
    let (stopped_send, stopped) = std::sync::mpsc::channel();
    let (resume, resume_receive) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut code = vec![0x48, 0xbb];
        code.extend_from_slice(&DATA.to_le_bytes());
        code.extend_from_slice(&[0x48, 0x8b, 0x03, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
        code.extend_from_slice(&[0x49, 0xff, 0xc4, 0x48, 0xff, 0x03, 0xeb, 0xf8]);
        code.resize(64, 0x90);
        code.extend_from_slice(&[0x4c, 0x8b, 0x2b, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
        let mut memory = memory(&code);
        memory.write_array(DATA, 7u64.to_le_bytes()).unwrap();
        let mut registry = Registry::default();
        registry.use_hardware();
        let mut view = memory.hardware_view(&mut registry).unwrap();
        view.enable_hardware();
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        let mut executor = Executor::new().unwrap();
        assert!(matches!(
            executor.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        ready_send
            .send(executor.pages()[&DATA].owner.upgrade().unwrap())
            .unwrap();
        let result = executor.run(&mut state, &mut view, Duration::from_secs(2));
        assert!(matches!(result, Outcome::Yield { .. }), "{result:?}");
        let wait = executor
            .take_wait()
            .expect("actual native data lease caused the exit");
        stopped_send.send((state.regs.r12, wait.clone())).unwrap();
        resume_receive.recv().unwrap();
        assert!(wait.ready());
        state.regs.rip = CODE + 64;
        assert!(matches!(
            executor.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        assert_eq!(state.regs.r13, 99);
    });
    let original: Arc<dyn HardwareStorage> = ready.recv_timeout(Duration::from_secs(2)).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    struct Borrow(Arc<dyn HardwareStorage>);
    impl Drop for Borrow {
        fn drop(&mut self) {
            self.0.end_host_access();
        }
    }
    original.begin_host_access();
    let borrow = Borrow(original.clone());
    // The native unmap must exclude writes before returning, not merely kick
    // the other CPU for eventual retirement. Only then may host bytes change.
    unsafe {
        original.pointer().cast::<u64>().write_volatile(99);
    }
    let (iterations, wait) = stopped.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(iterations > 100, "the actual native loop must have run");
    assert!(!wait.ready());
    assert_eq!(
        unsafe { original.pointer().cast::<u64>().read_volatile() },
        99
    );
    drop(borrow);
    resume.send(()).unwrap();
    worker.join().unwrap();
}

#[test]
fn private_heap_growth_does_not_regather_every_unchanged_write_token() {
    let mut memory = memory(LOAD);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut executor = Executor::new().unwrap();
    for page in 0..128u64 {
        let address = DATA + page * PAGE as u64;
        if page != 0 {
            memory.map(address, PAGE as u64, Permissions::RW).unwrap();
        }
        memory
            .write_array(address, (page + 17).to_le_bytes())
            .unwrap();
        let mut view = memory.hardware_view(&mut registry).unwrap();
        view.enable_hardware();
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        state.regs.rdi = address;
        let outcome = executor.run(&mut state, &mut view, Duration::from_secs(1));
        assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
        assert_eq!(state.regs.rbx, page + 17);
        drop(view);
        memory.commit_parallel().unwrap();
    }
    assert_eq!(executor.pages().len(), 129);
    assert!(
        executor.space().tables.writer_counts().0 == 0,
        "canonical private heap needs no per-page publication"
    );
    assert!(
        executor.write_frame_queries <= 256,
        "unrelated growth regathered {} metadata tokens",
        executor.write_frame_queries
    );
}

#[test]
fn retained_publication_membership_tracks_shared_epochs_after_private_growth_and_protection() {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    let revision = Arc::new(AtomicU64::new(0));
    let file = trames_shared::SharedFile::anonymous().unwrap();
    file.set_len(PAGE).unwrap();
    let mapping = file.map(0, PAGE).unwrap();
    // The original SharedFile capability retains physical file geometry.
    let shared = unsafe { trames_memory::SharedMapping::from_shared_file(mapping) }
        .with_external_revision(revision.clone());
    let mut code = LOAD.to_vec();
    code.resize(16, 0x90);
    code.extend_from_slice(&[0x48, 0x89, 0x1f, 0x0f, 0x05]);
    let mut memory = memory(&code);
    memory.import_mapping(DATA, PAGE as u64, shared).unwrap();
    memory.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut executor = Executor::new().unwrap();
    for page in 0..16u64 {
        let address = DATA + (page + 1) * PAGE as u64;
        memory.map(address, PAGE as u64, Permissions::RW).unwrap();
        let before = revision.load(Relaxed);
        let (outcome, _) = execute(&mut executor, &mut memory, &mut registry, CODE + 16);
        assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
        assert!(revision.load(Relaxed) > before);
        assert_eq!(file.read_at(0, 8).unwrap(), 73u64.to_le_bytes());
        assert_eq!(executor.space().tables.writer_counts().0, 1);
    }
    // Finish the final structural join before measuring data-only joins.
    let (outcome, _) = execute(&mut executor, &mut memory, &mut registry, CODE + 16);
    assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    let queries = executor.write_frame_queries;
    for _ in 0..32 {
        let before = revision.load(Relaxed);
        let (outcome, _) = execute(&mut executor, &mut memory, &mut registry, CODE + 16);
        assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
        assert!(revision.load(Relaxed) > before);
    }
    assert_eq!(
        executor.write_frame_queries, queries,
        "data-only joins must retain publication membership without token queries"
    );
    memory.protect(DATA, PAGE as u64, Permissions::R).unwrap();
    let (outcome, _) = execute(&mut executor, &mut memory, &mut registry, CODE);
    assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    assert!(executor.space().tables.writer_counts().0 == 0);
    let before = revision.load(Relaxed);
    memory
        .map(DATA + 0x40000, PAGE as u64, Permissions::RW)
        .unwrap();
    let (outcome, _) = execute(&mut executor, &mut memory, &mut registry, CODE);
    assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    assert_eq!(
        revision.load(Relaxed),
        before,
        "withdrawn writable provider must not publish"
    );
}

#[test]
fn retained_driver_pointer_imports_share_canonical_storage_and_revoke_aliases() {
    use std::alloc::{alloc_zeroed, dealloc, Layout};
    struct Owner(usize);
    impl Drop for Owner {
        fn drop(&mut self) {
            unsafe {
                dealloc(
                    self.0 as *mut u8,
                    Layout::from_size_align(PAGE, PAGE).unwrap(),
                )
            };
        }
    }
    let pointer = unsafe { alloc_zeroed(Layout::from_size_align(PAGE, PAGE).unwrap()) };
    assert!(!pointer.is_null());
    let owner = Arc::new(Owner(pointer as usize));
    let mapping =
        unsafe { trames_memory::SharedMapping::from_allocation(pointer, PAGE, owner.clone()) };
    let mut memory = memory(LOAD);
    memory
        .import_mapping(DATA, PAGE as u64, mapping.clone())
        .unwrap();
    memory
        .map(DATA + PAGE as u64, PAGE as u64, Permissions::RW)
        .unwrap();
    memory
        .import_mapping(DATA + PAGE as u64, PAGE as u64, mapping)
        .unwrap();
    memory.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut executor = Executor::new().unwrap();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    unsafe { pointer.cast::<u64>().write(7) };
    state.regs.rdi = DATA;
    assert!(matches!(
        executor.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.regs.rbx, 7);
    state.regs.rip = CODE;
    state.regs.rdi = DATA + PAGE as u64;
    assert!(matches!(
        executor.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    let first = executor.pages()[&DATA].owner.upgrade().unwrap();
    let second = executor.pages()[&(DATA + PAGE as u64)]
        .owner
        .upgrade()
        .unwrap();
    assert_eq!(first.physical_address(), second.physical_address());
    first.begin_host_access();
    state.regs.rip = CODE;
    assert!(matches!(
        executor.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Yield { .. }
    ));
    let wait = executor.take_wait().unwrap();
    assert!(!wait.ready());
    unsafe { pointer.cast::<u64>().write(99) };
    first.end_host_access();
    assert!(wait.ready());
    assert!(matches!(
        executor.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.regs.rbx, 99);
}

#[test]
fn native_registered_private_page_retires_old_gpa_before_hardware_reentry() {
    // mov rbx,[rdi]; add qword ptr [rdi],1; mov rax,39; syscall
    let mut memory = memory(&[
        0x48, 0x8b, 0x1f, 0x48, 0x83, 0x07, 0x01, 0x48, 0xc7, 0xc0, 39, 0, 0, 0, 0x0f, 0x05,
    ]);
    memory.write_array(DATA, 17u64.to_le_bytes()).unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    let mut executor = Executor::new().unwrap();
    assert!(matches!(
        executor.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.regs.rbx, 17);
    let old = executor.pages()[&DATA].owner.upgrade().unwrap();
    drop(view);
    memory.commit_parallel().unwrap();
    let registered = memory.pin_native_rw(DATA, 4096).unwrap();
    assert!(!old.is_live());
    assert_eq!(unsafe { old.pointer().cast::<u64>().read_volatile() }, 18);
    for value in [99u64, 123, 456] {
        unsafe {
            registered.pointer().cast::<u64>().write_volatile(value);
        }
        let mut view = memory.hardware_view(&mut registry).unwrap();
        view.enable_hardware();
        state.regs.rip = CODE;
        assert!(matches!(
            executor.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        assert_eq!(state.regs.rbx, value);
        assert_eq!(
            unsafe { registered.pointer().cast::<u64>().read_volatile() },
            value + 1
        );
        assert_eq!(unsafe { old.pointer().cast::<u64>().read_volatile() }, 18);
        assert_eq!(
            executor.pages()[&DATA].owner.upgrade().unwrap().pointer(),
            registered.pointer()
        );
        drop(view);
        memory.commit_parallel().unwrap();
    }
}

#[test]
fn native_range_execution_keeps_page_borrows_and_original_cow_bytes() {
    native_extent_execution(DATA, RANGE);
}
#[test]
fn short_extent_shares_one_fault_and_keeps_page_borrows_and_cow() {
    native_extent_execution(DATA + EXTENT, EXTENT);
}
#[test]
fn guest_dirty_tracking_skips_clean_joins_and_rearms_on_migration() {
    let mut vfs = trames_vfs::Vfs::default();
    let fd = vfs.memfd_create(b"tracked", 0).unwrap();
    vfs.truncate_fd(fd, PAGE as u64).unwrap();
    let pages = vfs.mapping_pages(fd, 0, PAGE as u64, true, true).unwrap();
    let source = pages[0].clone();
    let mut code = LOAD.to_vec();
    let store = CODE + code.len() as u64;
    code.extend_from_slice(&[0x48, 0x83, 0x07, 0x01, 0x0f, 0x05]); // add qword [rdi],1 / syscall
    let mut memory = memory(&code);
    memory.unmap(DATA, PAGE as u64).unwrap();
    memory
        .map_backed(DATA, pages, true, Permissions::RW, false)
        .unwrap();
    memory.write_array(DATA, 0u64.to_le_bytes()).unwrap();
    let mut registry = Registry::default();
    let mut workers = [Executor::new().unwrap(), Executor::new().unwrap()];
    for (index, write) in [true, false, false, true, false, true, true, false]
        .into_iter()
        .enumerate()
    {
        let mut view = memory.hardware_view(&mut registry).unwrap();
        view.enable_hardware();
        let mut state =
            X86_64UserState::for_exec(if write { store } else { CODE }, 0x7fff_ffff_e000);
        state.regs.rdi = DATA;
        let mut before = [0; 8];
        source.read(0, &mut before).unwrap();
        let result = workers[index % 2].run(&mut state, &mut view, Duration::from_secs(1));
        assert!(matches!(result, Outcome::Syscall { .. }), "{result:?}");
        assert_eq!(workers[index % 2].space().tables.writer_counts().1, 1);
        drop(view);
        let prev = source.parallel_change_domain().unwrap();
        memory.commit_parallel().unwrap();
        let now = source.parallel_change_domain().unwrap();
        assert_eq!(now != prev, write, "join {index}");
        let mut after = [0; 8];
        source.read(0, &mut after).unwrap();
        assert_eq!(
            u64::from_le_bytes(after),
            u64::from_le_bytes(before) + u64::from(write)
        );
    }
}

#[test]
fn guest_activates_staged_extent_without_a_host_fault_and_revokes_it() {
    let mut memory = Memory::new(trames_memory::ADDRESS_LIMIT as usize);
    memory.map(CODE, 4096, Permissions::RW).unwrap();
    memory.write(CODE, LOAD).unwrap();
    memory.protect(CODE, 4096, Permissions::RX).unwrap();
    memory.map(DATA, 3 * EXTENT, Permissions::RW).unwrap();
    memory.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    let mut executor = Executor::new().unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let run = |e: &mut Executor, view: &mut View, address| {
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        state.regs.rdi = address;
        let result = e.run(&mut state, view, Duration::from_secs(1));
        assert!(matches!(result, Outcome::Syscall { .. }), "{result:?}");
        assert_eq!(state.regs.rbx, 0);
    };
    assert!(view.hardware_ranges_enabled());
    executor.synchronize(&view).unwrap();
    executor
        .map_page(&mut view, DATA + EXTENT - PAGE as u64, Access::Write, CODE)
        .unwrap();
    run(&mut executor, &mut view, DATA + EXTENT);
    assert!(executor.machine.fault_window.is_some());
    let before = executor.shadow_faults;
    let hits = |e: &Executor| {
        e.machine
            .cpu
            .ram
            .word(super::super::MAILBOX + trames_x86_64::monitor::WINDOW_HITS as usize)
    };
    let start = hits(&executor);
    for i in 0..16 {
        run(
            &mut executor,
            &mut view,
            DATA + 2 * EXTENT + i * PAGE as u64,
        );
    }
    assert_eq!(executor.shadow_faults, before);
    assert_eq!(hits(&executor), start + 16);
    drop(view);
    memory.commit_parallel().unwrap();
    memory.unmap(DATA + 2 * EXTENT, EXTENT).unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA + 2 * EXTENT;
    assert!(matches!(
        executor.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Fault(Fault::Memory { .. })
    ));
}

#[test]
fn isolated_faults_stay_small_and_descending_runs_can_extend() {
    let mut memory = Memory::new(trames_memory::ADDRESS_LIMIT as usize);
    memory.map(DATA, 4 * EXTENT, Permissions::RW).unwrap();
    let mut registry = Registry::default();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut e = Executor::new().unwrap();
    e.synchronize(&view).unwrap();
    for i in [0, 1, 3] {
        e.map_page(&mut view, DATA + i * EXTENT, Access::Write, CODE)
            .unwrap();
    }
    assert_eq!(e.space().tables.mapped_pages(), 3);
    e.map_page(
        &mut view,
        DATA + 3 * EXTENT - PAGE as u64,
        Access::Write,
        CODE,
    )
    .unwrap();
    assert_eq!(
        e.ranges()[&(DATA + 2 * EXTENT)].pages(),
        EXTENT as usize / PAGE
    );
    assert_eq!(e.space().tables.mapped_pages(), 3 + EXTENT as usize / PAGE);
}
fn native_extent_execution(base: u64, length: u64) {
    let load = |e: &mut Executor, memory: &mut Memory, registry: &mut Registry, expected: u64| {
        let mut view = memory.hardware_view(registry).unwrap();
        view.enable_hardware();
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        state.regs.rdi = base;
        let outcome = e.run(&mut state, &mut view, Duration::from_secs(1));
        assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
        assert_eq!(state.regs.rbx, expected);
        drop(view);
        memory.commit_parallel().unwrap();
    };
    let mut memory = Memory::new(trames_memory::ADDRESS_LIMIT as usize);
    memory.map(CODE, 4096, Permissions::RW).unwrap();
    memory.write(CODE, LOAD).unwrap();
    memory.protect(CODE, 4096, Permissions::RX).unwrap();
    let prefix = if length == EXTENT { PAGE as u64 } else { 0 };
    memory
        .map(base - prefix, length + prefix, Permissions::RW)
        .unwrap();
    memory.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut e = Executor::new().unwrap();
    if prefix != 0 {
        let mut view = memory.hardware_view(&mut registry).unwrap();
        view.enable_hardware();
        e.synchronize(&view).unwrap();
        e.map_page(&mut view, base - prefix, Access::Write, CODE)
            .unwrap();
        drop(view);
        memory.commit_parallel().unwrap();
    }
    load(&mut e, &mut memory, &mut registry, 0);
    let owner = e.ranges()[&base].owner.upgrade().unwrap();
    assert_eq!(owner.len() as u64, length);
    assert_eq!(e.is_user_2m(base), length == RANGE);
    assert_eq!(e.ranges()[&base].pages(), length as usize / PAGE);
    let faults = e.shadow_faults;
    let mut bulk_view = memory.hardware_view(&mut registry).unwrap();
    bulk_view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    for offset in (4096..length).step_by(4096) {
        state.regs.rip = CODE;
        state.regs.rdi = base + offset;
        assert!(matches!(
            e.run(&mut state, &mut bulk_view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        assert_eq!(state.regs.rbx, 0);
    }
    assert_eq!(
        e.shadow_faults, faults,
        "all extent leaves were admitted by one range fault"
    );
    let mut second = Executor::new().unwrap();
    state.regs.rip = CODE;
    state.regs.rdi = base;
    assert!(matches!(
        second.run(&mut state, &mut bulk_view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert!(Arc::ptr_eq(
        &owner,
        &second.ranges()[&base].owner.upgrade().unwrap()
    ));
    drop(second);
    drop(bulk_view);
    memory.commit_parallel().unwrap();
    let gpa = owner.physical_address();
    assert!(gpa.is_multiple_of(length));
    assert!(e.vm.known_page(gpa + length - 4096));
    owner.begin_host_page(0);
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = base + 4096;
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(
        state.regs.rbx, 0,
        "another page remains executable while this page is borrowed"
    );
    state.regs.rip = CODE;
    state.regs.rdi = base;
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Yield { .. }
    ));
    let wait = e.take_wait().unwrap();
    assert!(!wait.ready());
    unsafe {
        owner.pointer().cast::<u64>().write(99);
    }
    owner.end_host_page(0);
    assert!(wait.ready());
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.regs.rbx, 99);
    drop(view);
    memory.commit_parallel().unwrap();
    assert_eq!(memory.read_array::<8>(base).unwrap(), 99u64.to_le_bytes());
    let mut child = memory.clone();
    child.write_array(base, 713u64.to_le_bytes()).unwrap();
    child.prepare_hardware().unwrap();
    load(&mut e, &mut child, &mut registry, 713);
    load(&mut e, &mut memory, &mut registry, 99);
    memory
        .protect(
            base + 4096,
            4096,
            Permissions {
                read: false,
                write: false,
                execute: false,
            },
        )
        .unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    state.regs.rip = CODE;
    state.regs.rdi = base + 4096;
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Fault(_)
    ));
}

#[test]
fn bulk_range_native_store_is_preserved_by_unmaterialized_fork_and_partial_unmap() {
    let group = trames_memory::MemoryCgroup::new(None);
    let target_group = Arc::new(trames_memory::CgroupMemoryTarget::default());
    target_group.set(Some(group.clone()));
    let _scope = target_group.scope();
    const LENGTH: u64 = trames_memory::HARDWARE_MAPPING_CHUNK_SIZE;
    let store = [0x48, 0x89, 0x1f, 0xb8, 39, 0, 0, 0, 0x0f, 0x05];
    let mut memory = Memory::new(trames_memory::ADDRESS_LIMIT as usize);
    memory.map(CODE, 4096, Permissions::RW).unwrap();
    memory.write(CODE, &store).unwrap();
    memory.protect(CODE, 4096, Permissions::RX).unwrap();
    memory.map(DATA, LENGTH, Permissions::RW).unwrap();
    memory.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut e = Executor::new().unwrap();
    let target = DATA + LENGTH / 2;
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = target;
    state.regs.rbx = 713;
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert!(e.ranges().contains_key(&DATA));
    assert!(!e.pages().contains_key(&target));
    drop(view);
    memory.commit_parallel().unwrap();
    // Do not materialize a software page in the parent before the fork.
    let before = group.current();
    let mut child = memory.clone();
    assert_eq!(
        group.current(),
        before,
        "fork preserves one physical cgroup charge"
    );
    assert_eq!(child.read_array::<8>(target).unwrap(), 713u64.to_le_bytes());
    child.write_array(target, 99u64.to_le_bytes()).unwrap();
    assert_eq!(
        memory.read_array::<8>(target).unwrap(),
        713u64.to_le_bytes()
    );
    memory.unmap(target, 4096).unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    state.regs.rip = CODE;
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Fault(_)
    ));
    assert!(!e.ranges().contains_key(&DATA));
}

#[test]
fn partial_bulk_retirement_keeps_neighbors_and_sparse_holes_across_journal_expiry() {
    partial_extent_retirement(DATA, RANGE);
}
fn partial_extent_retirement(base: u64, length: u64) {
    fn step(
        e: &mut Executor,
        memory: &mut Memory,
        registry: &mut Registry,
        address: u64,
        write: Option<u64>,
    ) -> (Outcome, X86_64UserState) {
        let mut view = memory.hardware_view(registry).unwrap();
        view.enable_hardware();
        let mut state = X86_64UserState::for_exec(
            if write.is_some() { CODE } else { CODE + 16 },
            0x7fff_ffff_e000,
        );
        state.regs.rdi = address;
        state.regs.rbx = write.unwrap_or(0);
        let outcome = e.run(&mut state, &mut view, Duration::from_secs(1));
        drop(view);
        memory.commit_parallel().unwrap();
        (outcome, state)
    }
    let mut code = vec![0x48, 0x89, 0x1f, 0xb8, 39, 0, 0, 0, 0x0f, 0x05];
    code.resize(16, 0x90);
    code.extend_from_slice(LOAD);
    let mut a = Memory::new(trames_memory::ADDRESS_LIMIT as usize);
    a.map(CODE, 4096, Permissions::RW).unwrap();
    a.write(CODE, &code).unwrap();
    a.protect(CODE, 4096, Permissions::RX).unwrap();
    a.map(base, length.max(0x20000), Permissions::RW).unwrap();
    a.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut e = Executor::new().unwrap();
    let hole = base + PAGE as u64;
    let readonly = base + 2 * PAGE as u64;
    let neighbor = base + 3 * PAGE as u64;
    for (address, value) in [(hole, 91), (readonly, 272), (neighbor, 713)] {
        assert!(matches!(
            step(&mut e, &mut a, &mut registry, address, Some(value)).0,
            Outcome::Syscall { .. }
        ));
    }
    assert_eq!(e.ranges()[&base].pages(), length as usize / PAGE);
    assert_eq!(
        e.space().tables.binding(base).is_some_and(|b| b.large),
        length == RANGE,
        "only complete aligned extents install a PS PDE"
    );
    let original = e.ranges()[&base]
        .owner
        .upgrade()
        .unwrap()
        .physical_address();
    // Reconcile an inactive root, not only the current address space.
    let mut b = memory(LOAD);
    load(&mut e, &mut b, &mut registry, 0);
    let faults = e.shadow_faults;
    a.discard(hole, PAGE as u64).unwrap();
    a.protect(readonly, PAGE as u64, Permissions::R).unwrap();
    let (outcome, state) = step(&mut e, &mut a, &mut registry, neighbor, None);
    assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    assert_eq!(state.regs.rbx, 713);
    assert_eq!(
        e.shadow_faults, faults,
        "unchanged neighbor must not refault"
    );
    let range = &e.ranges()[&base];
    assert_eq!(range.owner.upgrade().unwrap().physical_address(), original);
    assert_eq!(range.pages(), length as usize / PAGE - 2);
    assert!(
        !e.space().tables.binding(base).is_some_and(|b| b.large),
        "partial invalidation must split the large PDE"
    );
    assert!(!range.contains(hole) && !range.contains(readonly) && range.contains(neighbor));
    let (outcome, _) = step(&mut e, &mut a, &mut registry, readonly, Some(999));
    assert!(
        matches!(outcome, Outcome::Fault(Fault::Memory { .. })),
        "{outcome:?}"
    );
    let (outcome, state) = step(&mut e, &mut a, &mut registry, hole, None);
    assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    assert_eq!(
        state.regs.rbx, 0,
        "discard must not expose the old range byte"
    );
    assert!(e.pages().contains_key(&hole));
    assert_eq!(e.ranges()[&base].pages(), length as usize / PAGE - 2);
    // Exceed the bounded mapping journal while the range and a sparse hole
    // coexist. A whole-2MiB unmap here would silently erase the valid hole PTE.
    for round in 0..2056 {
        a.protect(
            CODE,
            4096,
            if round % 2 == 0 {
                Permissions::R
            } else {
                Permissions::RX
            },
        )
        .unwrap();
        drop(a.parallel_view(&mut registry).unwrap());
    }
    // Also change this chunk: unchanged persistent chunk stamps can retain a
    // range even when another chunk's interval history has expired.
    a.protect(base + 4 * PAGE as u64, PAGE as u64, Permissions::R)
        .unwrap();
    let (outcome, state) = step(&mut e, &mut a, &mut registry, hole, None);
    assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    assert_eq!(state.regs.rbx, 0);
    assert!(
        e.space().tables.binding(hole).is_some(),
        "fallback must retain the independently populated hole"
    );
    let (outcome, state) = step(&mut e, &mut a, &mut registry, neighbor, None);
    assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    assert_eq!(state.regs.rbx, 713);
    a.unmap(base, length).unwrap();
    assert!(matches!(
        step(&mut e, &mut a, &mut registry, neighbor, None).0,
        Outcome::Fault(Fault::Memory { .. })
    ));
}

#[test]
fn mapping_journal_visits_only_intersecting_bulk_ranges() {
    const COUNT: u64 = 64;
    let mut memory = Memory::new(trames_memory::ADDRESS_LIMIT as usize);
    memory.map(DATA, COUNT * RANGE, Permissions::RW).unwrap();
    memory.map(CODE, PAGE as u64, Permissions::RW).unwrap();
    memory.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut e = Executor::new().unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    e.synchronize(&view).unwrap();
    for i in 0..COUNT {
        e.map_page(&mut view, DATA + i * RANGE, Access::Write, CODE)
            .unwrap();
    }
    drop(view);
    memory.commit_parallel().unwrap();
    let before = e.space().inspections[1].load(std::sync::atomic::Ordering::Relaxed);
    memory.protect(CODE, PAGE as u64, Permissions::R).unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    e.synchronize(&view).unwrap();
    assert_eq!(
        e.space().inspections[1].load(std::sync::atomic::Ordering::Relaxed),
        before,
        "unrelated edits do not walk bulk mappings"
    );
    assert_eq!(e.ranges().len(), COUNT as usize);
    drop(view);
    memory.commit_parallel().unwrap();
    let hole = DATA + 17 * RANGE + PAGE as u64;
    memory.unmap(hole, PAGE as u64).unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    e.synchronize(&view).unwrap();
    assert_eq!(
        e.space().inspections[1].load(std::sync::atomic::Ordering::Relaxed),
        before + 1
    );
    assert_eq!(e.ranges()[&(hole & !(RANGE - 1))].pages(), 511);
    drop(view);
    memory.commit_parallel().unwrap();
    // Editing a hole changes the chunk stamp but cannot retire its 511 live
    // neighboring leaves, even when it contributes no mapped leaf itself.
    memory.map(hole, PAGE as u64, Permissions::R).unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    e.synchronize(&view).unwrap();
    assert_eq!(
        e.space().inspections[1].load(std::sync::atomic::Ordering::Relaxed),
        before + 2
    );
    assert_eq!(e.ranges()[&(hole & !(RANGE - 1))].pages(), 511);
    assert!(!e.ranges()[&(hole & !(RANGE - 1))].contains(hole));
    assert!(e.space().tables.binding(DATA).is_some_and(|b| b.large));
    assert!(e.is_user_2m(DATA + (COUNT - 1) * RANGE));
}

#[test]
fn registered_reservation_never_admits_a_page_beyond_runtime_quota() {
    let mut memory = Memory::new(8192);
    memory.map(CODE, 4096, Permissions::RW).unwrap();
    memory.write(CODE, LOAD).unwrap();
    memory.protect(CODE, 4096, Permissions::RX).unwrap();
    memory.map(DATA, 8192, Permissions::RW).unwrap();
    memory.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut e = Executor::new().unwrap();
    load(&mut e, &mut memory, &mut registry, 0);
    assert!(
        e.ranges().is_empty(),
        "bounded mappings keep exact page admission"
    );
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA + 4096;
    let event = e.run(&mut state, &mut view, Duration::from_secs(1));
    assert!(
        matches!(
            event,
            Outcome::Fault(Fault::Memory {
                error: MemoryError::Limit,
                ..
            })
        ),
        "{event:?}"
    );
    assert!(!e.pages().contains_key(&(DATA + 4096)));
}

#[test]
fn warmed_syscall_register_traffic_is_bounded() {
    let mut memory = memory(&[0x0f, 0x05]);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    let mut e = Executor::new().unwrap();
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    e.machine.register_traffic.clear();
    let started = Instant::now();
    let iterations = 1000;
    for _ in 0..iterations {
        state.regs.rip = CODE;
        state.regs.rax = 39;
        assert!(matches!(
            e.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
    }
    let t = &e.machine.register_traffic;
    eprintln!(
        "WHPX_REGISTER_TRAFFIC {{\"iterations\":{iterations},\"gets\":{},\"sets\":{},\"get_registers\":{},\"set_registers\":{},\"get_ns\":{},\"set_ns\":{},\"total_ns\":{}}}",
        t.gets.get(),
        t.sets.get(),
        t.get_registers.get(),
        t.set_registers.get(),
        t.get_ns.get(),
        t.set_ns.get(),
        started.elapsed().as_nanos()
    );
    assert!(
        t.gets.get() == 0 && t.sets.get() == iterations,
        "ordinary mailbox roundtrip must batch its register transfer"
    );
    assert!(
        t.set_registers.get() == iterations,
        "unchanged syscall context must omit FP/kernel register writes"
    );
}

#[test]
#[ignore = "native deadline timing diagnostic; run explicitly without competing tests"]
fn native_deadline_latency_has_no_15ms_floor() {
    let mut memory = memory(&[0x49, 0xff, 0xc4, 0xeb, 0xfb]);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    let mut e = Executor::new().unwrap();
    let mut samples = Vec::new();
    for _ in 0..40 {
        let started = Instant::now();
        assert!(matches!(
            e.run(&mut state, &mut view, Duration::from_millis(2)),
            Outcome::Yield { .. }
        ));
        samples.push(started.elapsed().as_nanos() as u64);
    }
    assert!(state.regs.r12 > 0);
    samples.sort_unstable();
    eprintln!(
        "WHPX_DEADLINE_LATENCY {{\"requested_ns\":2000000,\"median_ns\":{},\"p95_ns\":{},\"max_ns\":{}}}",
        samples[20], samples[37], samples[39]
    );
    assert!(
        samples[20] < 10_000_000,
        "2ms deadline must not round to a 15.6ms tick"
    );
}

#[test]
fn migrated_worker_prefills_only_retained_pages_without_residency_or_permission_changes() {
    const PAGES: u64 = 96;
    let mut memory = memory(LOAD);
    memory
        .map(DATA + PAGE as u64, PAGES * PAGE as u64, Permissions::RW)
        .unwrap();
    for i in 0..PAGES {
        memory
            .write_array(DATA + i * PAGE as u64, (713 + i).to_le_bytes())
            .unwrap();
    }
    memory
        .protect(DATA, PAGES * PAGE as u64, Permissions::R)
        .unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut first = Executor::new().unwrap();
    let mut second = Executor::new().unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    for i in 0..PAGES {
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        state.regs.rdi = DATA + i * PAGE as u64;
        assert!(matches!(
            first.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        assert_eq!(state.regs.rbx, 713 + i);
    }
    let resident = memory.resident_bytes();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    assert!(matches!(
        second.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    let faults = second.shadow_faults;
    assert_eq!(
        faults, 0,
        "another CPU reuses the existing shared code/data mappings"
    );
    for i in 0..PAGES {
        let address = DATA + i * PAGE as u64;
        let a = first.pages()[&address].owner.upgrade().unwrap();
        let b = second.pages()[&address].owner.upgrade().unwrap();
        assert_eq!(a.physical_address(), b.physical_address());
        state.regs.rip = CODE;
        state.regs.rdi = address;
        assert!(matches!(
            second.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        assert_eq!(state.regs.rbx, 713 + i);
    }
    assert_eq!(second.shadow_faults, faults);
    assert!(!second.pages().contains_key(&(DATA + PAGES * PAGE as u64)));
    assert_eq!(
        memory.resident_bytes(),
        resident,
        "prefill cannot charge untouched pages"
    );
    drop(view);
    memory.commit_parallel().unwrap();
    memory
        .protect(DATA + 4 * PAGE as u64, PAGE as u64, Permissions::RW)
        .unwrap();
    memory.unmap(DATA + 5 * PAGE as u64, PAGE as u64).unwrap();
    load(&mut second, &mut memory, &mut registry, 713);
    assert!(second.pages()[&(DATA + 4 * PAGE as u64)].info.writable);
    assert!(!second.pages().contains_key(&(DATA + 5 * PAGE as u64)));
}

#[test]
fn migrated_worker_reuses_shared_ram_and_its_mm_publication_membership() {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    let revision = Arc::new(AtomicU64::new(0));
    let mut code = LOAD.to_vec();
    let store = CODE + code.len() as u64;
    code.extend_from_slice(&[0x48, 0x89, 0x1f, 0x0f, 0x05]);
    let mut memory = memory(&code);
    memory
        .map(DATA + PAGE as u64, 15 * PAGE as u64, Permissions::RW)
        .unwrap();
    for index in 0..8u64 {
        memory
            .write_array(DATA + index * PAGE as u64, (713 + index).to_le_bytes())
            .unwrap();
    }
    let external = DATA + 8 * PAGE as u64;
    let file = trames_shared::SharedFile::anonymous().unwrap();
    file.set_len(PAGE).unwrap();
    let mapping =
        unsafe { trames_memory::SharedMapping::from_shared_file(file.map(0, PAGE).unwrap()) }
            .with_external_revision(revision.clone());
    memory
        .import_mapping(external, PAGE as u64, mapping)
        .unwrap();
    memory.write_array(external, 99u64.to_le_bytes()).unwrap();
    memory.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut first = Executor::new().unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    for index in 0..=8u64 {
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        state.regs.rdi = DATA + index * PAGE as u64;
        assert!(matches!(
            first.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
    }
    assert_eq!(first.space().tables.writer_counts().0, 0);
    // Reading an RW import does not grant write access. Establish a real
    // writable binding, then migrate to another worker on this same root.
    let mut state = X86_64UserState::for_exec(store, 0x7fff_ffff_e000);
    state.regs.rdi = external;
    state.regs.rbx = 107;
    assert!(matches!(
        first.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    let resident = memory.resident_bytes();
    let before = revision.load(Relaxed);
    let mut second = Executor::new().unwrap();
    for index in 0..8u64 {
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        state.regs.rdi = DATA + index * PAGE as u64;
        assert!(matches!(
            second.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        assert_eq!(state.regs.rbx, 713 + index);
    }
    assert_eq!(
        second.shadow_faults, 0,
        "same mm uses the existing shared mappings without new faults"
    );
    assert_eq!(second.pages().len(), 10);
    assert!(second.pages().contains_key(&external));
    assert!(!second.pages().contains_key(&(external + PAGE as u64)));
    assert_eq!(second.space().tables.writer_counts().0, 1);
    assert!(
        revision.load(Relaxed) > before,
        "shared writable providers publish for the complete mm"
    );
    assert_eq!(file.read_at(0, 8).unwrap(), 107u64.to_le_bytes());
    assert_eq!(memory.resident_bytes(), resident);
}

#[test]
fn journal_expiry_checks_only_changed_cached_chunks() {
    const CHANGED: u64 = DATA + RANGE;
    const COLD: u64 = DATA + 3 * RANGE;
    let mut memory = memory(LOAD);
    memory
        .map(DATA + PAGE as u64, 31 * PAGE as u64, Permissions::RW)
        .unwrap();
    memory
        .map(CHANGED, 32 * PAGE as u64, Permissions::RW)
        .unwrap();
    memory.map(COLD, PAGE as u64, Permissions::RW).unwrap();
    for base in [DATA, CHANGED] {
        for i in 0..32u64 {
            memory
                .write_array(base + i * PAGE as u64, 713u64.to_le_bytes())
                .unwrap();
        }
    }
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut e = Executor::new().unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    for base in [DATA, CHANGED] {
        for i in 0..32u64 {
            let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
            state.regs.rdi = base + i * PAGE as u64;
            assert!(matches!(
                e.run(&mut state, &mut view, Duration::from_secs(1)),
                Outcome::Syscall { .. }
            ));
        }
    }
    drop(view);
    memory.commit_parallel().unwrap();
    let before = e.space().inspections[0].load(std::sync::atomic::Ordering::Relaxed);
    let update_cold = |memory: &mut Memory, registry: &mut Registry| {
        for i in 0..2056 {
            memory
                .protect(
                    COLD,
                    PAGE as u64,
                    if i % 2 == 0 {
                        Permissions::R
                    } else {
                        Permissions::RW
                    },
                )
                .unwrap();
            drop(memory.parallel_view(registry).unwrap());
            memory.commit_parallel().unwrap();
        }
    };
    update_cold(&mut memory, &mut registry);
    load(&mut e, &mut memory, &mut registry, 713);
    assert_eq!(
        e.space().inspections[0].load(std::sync::atomic::Ordering::Relaxed),
        before
    );
    memory
        .protect(CHANGED, PAGE as u64, Permissions::R)
        .unwrap();
    update_cold(&mut memory, &mut registry);
    load(&mut e, &mut memory, &mut registry, 713);
    assert_eq!(
        e.space().inspections[0].load(std::sync::atomic::Ordering::Relaxed),
        before + 32
    );
    assert!(!e.pages()[&CHANGED].info.writable);
    let inspected = e.space().inspections[0].load(std::sync::atomic::Ordering::Relaxed);
    let retired = super::super::profile::test_calls("sync_chunks_retired");
    memory.unmap(CHANGED, 32 * PAGE as u64).unwrap();
    update_cold(&mut memory, &mut registry);
    load(&mut e, &mut memory, &mut registry, 713);
    assert_eq!(
        e.space().inspections[0].load(std::sync::atomic::Ordering::Relaxed),
        inspected,
        "an absent chunk needs no leaf metadata queries"
    );
    assert_eq!(
        super::super::profile::test_calls("sync_chunks_retired"),
        retired + 1
    );
    assert!(e.space().tables.chunk_pages(CHANGED) == 0);
    // The neighboring hot load above crossed the real monitor TLB boundary.
    // A load from the removed chunk must now fault before retiring.
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = CHANGED;
    let outcome = e.run(&mut state, &mut view, Duration::from_secs(1));
    assert!(matches!(outcome, Outcome::Fault(_)), "{outcome:?}");
    assert_eq!(state.regs.rip, CODE);
}

#[test]
fn batched_register_transfers_preserve_x87_sse_and_mxcsr_across_syscalls_and_preemption() {
    let mut code = vec![
        0xd9, 0xe8, // fld1
        0xd9, 0xeb, // fldpi
        0x66, 0x0f, 0x6f, 0x07, // movdqa xmm0, [rdi]
        0x66, 0x44, 0x0f, 0x6f, 0x7f, 0x10, // movdqa xmm15, [rdi+16]
    ];
    let syscall = CODE + code.len() as u64;
    code.extend_from_slice(&[0x0f, 0x05, 0x49, 0xff, 0xc4, 0xeb, 0xfb]);
    let mut memory = memory(&code);
    let data: Vec<u8> = (0..32).map(|i| (i * 7 + 3) as u8).collect();
    memory.write(DATA, &data).unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut e = Executor::new().unwrap();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    state.fp.0[24..28].copy_from_slice(&0x3f80u32.to_le_bytes());
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(&state.fp.0[160..176], &data[..16]);
    assert_eq!(&state.fp.0[400..416], &data[16..]);
    assert_eq!(&state.fp.0[24..28], &0x3f80u32.to_le_bytes());
    assert_ne!(state.fp.0[4], 0, "guest x87 stack must be nonempty");
    let saved = state.fp.clone();
    for _ in 0..3 {
        assert!(matches!(
            e.run(&mut state, &mut view, Duration::from_millis(2)),
            Outcome::Yield { .. }
        ));
        assert_eq!(
            state.fp, saved,
            "live CPL3 interruption preserves every FP byte"
        );
        state.regs.rip = syscall;
        assert!(matches!(
            e.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        assert_eq!(state.fp, saved, "mailbox resume preserves every FP byte");
    }
}

#[test]
fn closed_out_reestablishes_event_proof_but_event_writers_withdraw_it() {
    use super::super::{WHvRegisterPendingInterruption, WHV_REGISTER_VALUE};
    let mut e = Executor::new().unwrap();
    let mut memory = memory(&[0x0f, 0x05]);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert!(e.machine.settled_event_proof.get());
    e.machine.register_traffic.clear();
    e.machine.restore(&state).unwrap();
    assert_eq!(e.machine.register_traffic.gets.get(), 0);
    e.machine
        .set(
            &[WHvRegisterPendingInterruption],
            &[WHV_REGISTER_VALUE { Reg64: 0 }],
        )
        .unwrap();
    assert!(!e.machine.settled_event_proof.get());
    e.machine.restore(&state).unwrap();
    assert_eq!(e.machine.register_traffic.gets.get(), 1);
    state.regs.rip = CODE;
    e.machine.restore(&state).unwrap();
    assert!(matches!(e.machine.event().unwrap(), Event::Doorbell(1)));
    assert!(
        e.machine.settled_event_proof.get(),
        "an authenticated OUT reestablishes the closed-source proof"
    );
    e.machine.capture(Location::Restoring).unwrap();
    assert!(e.machine.settled_event_proof.get());
}

#[test]
fn vdso_clock_domain_tracks_twenty_processors_and_idle_time() {
    use trames_engine::Cpu as _;
    let mut machines: Vec<_> = (0..20).map(|_| Machine::new().unwrap()).collect();
    let code = [
        0x0f, 0x31, 0x48, 0xc1, 0xe2, 0x20, 0x48, 0x09, 0xd0, 0x49, 0x89, 0xc4, 0xb8, 39, 0, 0, 0,
        0x0f, 0x05,
    ];
    let mut max_error = 0u64;
    for machine in &mut machines {
        machine
            .map_page(CODE, &code, super::super::Permissions::RX)
            .unwrap();
        let before = super::super::Cpu::clock_sample().expect("native calibrated clock");
        machine
            .restore_user(&X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000))
            .unwrap();
        assert!(matches!(
            machine.run().unwrap(),
            super::super::Exit::Syscall
        ));
        let after = super::super::Cpu::clock_sample().unwrap();
        let actual = machine.checkpoint_user().unwrap().regs.r12;
        let slack = before.frequency / 100_000; // native counter/reference quantization + exit timestamp skew, 10 us
        assert!(
            before.ticks.saturating_sub(slack) <= actual && actual <= after.ticks + slack,
            "guest TSC {actual}, sample bracket [{},{}]",
            before.ticks,
            after.ticks
        );
        max_error = max_error
            .max(before.ticks.saturating_sub(actual))
            .max(actual.saturating_sub(after.ticks));
    }
    let before = super::super::Cpu::clock_sample().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let after = super::super::Cpu::clock_sample().unwrap();
    assert!(after.ticks - before.ticks > before.frequency / 100);
    let mut fastest = std::time::Duration::MAX;
    for _ in 0..64 {
        let start = std::time::Instant::now();
        assert!(super::super::Cpu::clock_sample().is_some());
        fastest = fastest.min(start.elapsed());
    }
    eprintln!(
        "WHPX_VDSO_CLOCK frequency={} max_bracket_error_ticks={max_error} fastest_sample_ns={}",
        before.frequency,
        fastest.as_nanos()
    );
}

#[test]
fn vdso_getcpu_descriptor_follows_the_runtime_slot_without_register_calls() {
    let mut machine = Machine::new().unwrap();
    // mov ax,0x4b; mov ds,ax; lsl r12d,eax; mov eax,39; syscall
    let code = [
        0x66, 0xb8, 0x4b, 0, 0x8e, 0xd8, 0x44, 0x0f, 0x03, 0xe0, 0xb8, 39, 0, 0, 0, 0x0f, 0x05,
    ];
    machine
        .map_page(CODE, &code, super::super::Permissions::RX)
        .unwrap();
    for processor in [0, 7, 19, 1] {
        machine.set_processor(processor).unwrap();
        machine
            .restore_user(&X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000))
            .unwrap();
        assert!(matches!(
            machine.run().unwrap(),
            super::super::Exit::Syscall
        ));
        assert_eq!(
            machine.checkpoint_user().unwrap().regs.r12,
            u64::from(processor)
        );
    }
}

#[test]
fn native_out_rip_probe_bypasses_deferred_completion() {
    use super::super::{
        WHvRunVpExitReasonX64IoPortAccess, WHvX64RegisterRip, WHV_RUN_VP_EXIT_CONTEXT,
    };
    let mut machine = Machine::new().unwrap();
    let code = [
        0xb8, 39, 0, 0, 0, 0x0f, 0x05, 0x49, 0x89, 0xc4, 0xb8, 110, 0, 0, 0, 0x0f, 0x05,
    ];
    machine
        .map_page(CODE, &code, super::super::Permissions::RX)
        .unwrap();
    machine
        .restore_user(&X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000))
        .unwrap();
    machine.register_traffic.clear();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Syscall
    ));
    assert_eq!(machine.register_traffic.sets.get(), 0);
    let doorbell = super::super::monitor::VIRTUAL_BASE + 0x200;
    let native_rip = machine.get64(WHvX64RegisterRip).unwrap();
    assert!(
        native_rip == doorbell || native_rip == doorbell + 2,
        "unexpected native RIP {native_rip:#x}"
    );
    let advanced = native_rip == doorbell + 2;
    if !advanced {
        let mut exit = WHV_RUN_VP_EXIT_CONTEXT::default();
        // SAFETY: sole creator-thread CPU, stopped at an authenticated monitor
        // OUT; no guest RAM borrow or scheduler token. Deliberately bypass the
        // Machine wrapper's pending_io RIP completion for this one native run.
        let status = unsafe {
            machine.partition.api.run(
                machine.partition.handle,
                machine.cpu.id,
                (&raw mut exit).cast(),
                std::mem::size_of::<WHV_RUN_VP_EXIT_CONTEXT>() as u32,
            )
        };
        super::super::check(status, "independent OUT continuation probe").unwrap();
        assert_eq!(exit.ExitReason, WHvRunVpExitReasonX64IoPortAccess);
        assert_eq!(exit.VpContext.Rip, doorbell);
        let io = unsafe { exit.Anonymous.IoPortAccess };
        assert_eq!((io.PortNumber, io.Rax as u8), (0xf4, 1));
        assert_eq!(machine.register_traffic.sets.get(), 0);
        machine.syscall_return(77).unwrap();
        assert!(matches!(
            machine.run().unwrap(),
            super::super::Exit::Syscall
        ));
        let state = machine.checkpoint_user().unwrap();
        assert_eq!((state.orig_rax, state.regs.r12), (110, 77));
        assert_eq!(machine.register_traffic.sets.get(), 1);
    }
    eprintln!("WHPX_OUT_RIP_PROBE native_rip={native_rip:#x} doorbell={doorbell:#x} automatically_advanced={advanced} direct_reentry_repeats_out={} explicit_completion_sets={}", !advanced, machine.register_traffic.sets.get());
}

#[test]
fn accepted_out_continuation_is_lazy_and_direct_run_still_completes_it() {
    let mut machine = Machine::new().unwrap();
    let code = [
        0xb8, 39, 0, 0, 0, 0x0f, 0x05, 0x49, 0x89, 0xc4, 0xb8, 110, 0, 0, 0, 0x0f, 0x05,
    ];
    machine
        .map_page(CODE, &code, super::super::Permissions::RX)
        .unwrap();
    machine
        .restore_user(&X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000))
        .unwrap();
    machine.register_traffic.clear();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Syscall
    ));
    assert_eq!(
        machine.register_traffic.sets.get(),
        0,
        "OUT must not eagerly write RIP"
    );
    assert_eq!(machine.checkpoint_user().unwrap().orig_rax, 39);
    machine.syscall_return(77).unwrap();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Syscall
    ));
    let state = machine.checkpoint_user().unwrap();
    assert_eq!(state.orig_rax, 110);
    assert_eq!(state.regs.r12, 77);
    assert_eq!(
        machine.register_traffic.sets.get(),
        1,
        "direct run completes one deferred OUT"
    );
}

#[test]
fn internal_fault_retries_preserve_fp_tls_and_materialize_only_at_handoff() {
    // mov eax,0x12345678; movd xmm0,eax; fld1; mov ecx,64;
    // loop: mov rbx,[rdi]; add rdi,4096; dec ecx; jnz loop
    let prefix = [
        0xb8, 0x78, 0x56, 0x34, 0x12, 0x66, 0x0f, 0x6e, 0xc0, 0xd9, 0xe8, 0xb9, 64, 0, 0, 0, 0x48,
        0x8b, 0x1f, 0x48, 0x81, 0xc7, 0, 0x10, 0, 0, 0xff, 0xc9, 0x75, 0xf2,
    ];
    for real_fault in [false, true] {
        let mut code = prefix.to_vec();
        let fault_pc = CODE + code.len() as u64 + 7;
        if real_fault {
            code.extend_from_slice(&[0x48, 0x81, 0xef, 0, 0, 4, 0, 0x48, 0x89, 0x1f]);
        }
        code.extend_from_slice(&[0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
        let mut memory = memory(&code);
        memory
            .map(DATA + PAGE as u64, 63 * PAGE as u64, Permissions::RW)
            .unwrap();
        for page in 0..64u64 {
            memory
                .write_array(DATA + page * PAGE as u64, (page + 1).to_le_bytes())
                .unwrap();
        }
        memory
            .protect(DATA, 64 * PAGE as u64, Permissions::R)
            .unwrap();
        let mut registry = Registry::default();
        registry.use_hardware();
        let mut view = memory.hardware_view(&mut registry).unwrap();
        view.enable_hardware();
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        state.regs.rdi = DATA;
        state.fs_base = 0x1234_5000;
        state.gs_base = 0x3214_5000;
        state.trap = 3;
        state.error_code = 42;
        state.fault_address = 0xdead_beef;
        let mut e = Executor::new().unwrap();
        e.machine.register_traffic.clear();
        let outcome = e.run(&mut state, &mut view, Duration::from_secs(2));
        if real_fault {
            assert!(
                matches!(outcome, Outcome::Fault(Fault::Memory { pc, error: MemoryError::Permission { address: DATA, access: Access::Write } }) if pc == fault_pc),
                "{outcome:?}"
            );
            assert_eq!(state.regs.rip, fault_pc);
            assert_eq!(state.trap, 14);
        } else {
            assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
            assert_eq!(state.regs.rbx, 64);
            assert_eq!(
                (state.trap, state.error_code, state.fault_address),
                (3, 42, 0xdead_beef),
                "internal fault metadata leaked into the syscall"
            );
        }
        assert_eq!(&state.fp.0[160..164], &0x1234_5678u32.to_le_bytes());
        assert_ne!(state.fp.0[4], 0, "x87 stack must survive internal retries");
        assert_eq!((state.fs_base, state.gs_base), (0x1234_5000, 0x3214_5000));
        assert!(e.shadow_faults >= 16, "test must exercise many cold leaves");
        let traffic = &e.machine.register_traffic;
        assert!(
            traffic.get_registers.get() <= 40,
            "full capture repeated across {} faults: {} registers",
            e.shadow_faults,
            traffic.get_registers.get()
        );
        assert!(
            traffic.set_registers.get() <= e.shadow_faults as u64 * 2 + 40,
            "full restore repeated across {} faults: {} registers",
            e.shadow_faults,
            traffic.set_registers.get()
        );
    }
}

#[test]
fn conditional_tlb_none_and_single_invalidation_preserve_immediate_protection() {
    use super::super::TlbFlush;
    let mut machine = Machine::new().unwrap();
    machine
        .map_page(
            CODE,
            &[0x48, 0xff, 0x07, 0xb8, 39, 0, 0, 0, 0x0f, 0x05],
            super::super::Permissions::RX,
        )
        .unwrap();
    machine
        .map_page(DATA, &41u64.to_le_bytes(), super::super::Permissions::RW)
        .unwrap();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    machine.restore_user(&state).unwrap();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Syscall
    ));
    assert_eq!(
        machine.tlb_inflight,
        TlbFlush::None,
        "initial full flush acknowledged"
    );
    machine.restore_user(&state).unwrap();
    assert_eq!(
        machine.tlb_pending,
        TlbFlush::None,
        "ordinary syscall does not edit tables"
    );
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Syscall
    ));
    let gpa = machine.users[&DATA].0.storage.physical_address();
    machine.map(DATA, Some((gpa, false, false))).unwrap();
    assert_eq!(machine.tlb_pending, TlbFlush::Single(DATA));
    machine.restore_user(&state).unwrap();
    assert!(
        matches!(machine.run().unwrap(), super::super::Exit::Exception { vector: 14, address: DATA, error } if error & 7 == 7)
    );
    assert_eq!(machine.tlb_inflight, TlbFlush::None);
    let mut bytes = [0; 8];
    machine.read_user(DATA, &mut bytes).unwrap();
    assert_eq!(
        u64::from_le_bytes(bytes),
        43,
        "downgraded access must not retire a write"
    );
}

#[test]
fn cancelled_full_flush_retains_detached_tables_until_monitor_acknowledges() {
    use super::super::TlbFlush;
    let mut machine = Machine::new().unwrap();
    machine
        .map_page(CODE, &[0x0f, 0x05], super::super::Permissions::RX)
        .unwrap();
    machine
        .map_page(DATA, &[7], super::super::Permissions::RW)
        .unwrap();
    let state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    machine.restore_user(&state).unwrap();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Syscall
    ));
    machine.map(DATA, None).unwrap();
    let retired = machine.tables.retired_pages();
    assert!(retired > 0);
    assert_eq!(machine.tlb_pending, TlbFlush::Full);
    machine.restore_user(&state).unwrap();
    machine.cancellation().cancel().unwrap();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Canceled
    ));
    assert_eq!(
        machine
            .cpu
            .ram
            .word(super::super::MAILBOX + trames_x86_64::monitor::TLB_MODE_OFFSET as usize),
        2
    );
    machine.after_flush();
    assert_eq!(
        machine.tables.retired_pages(),
        retired,
        "an entry/cancel is no flush proof"
    );
    assert_eq!(machine.location().unwrap(), Some(Location::Restoring));
    machine.capture(Location::Restoring).unwrap();
    machine.restore_user(&state).unwrap();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Syscall
    ));
    assert_eq!(machine.tlb_inflight, TlbFlush::None);
    assert_eq!(
        machine.tables.retired_pages(),
        0,
        "real full flush permits retirement"
    );
}

#[test]
fn cancelled_large_replacement_keeps_detached_pt_until_actual_full_ack() {
    use super::super::{Exit, TlbFlush};
    let mut machine = Machine::new().unwrap();
    machine
        .map_page(CODE, LOAD, super::super::Permissions::RX)
        .unwrap();
    let backing = machine.partition.range().unwrap();
    machine
        .map_range(DATA, Some(backing.physical_address()), RANGE)
        .unwrap();
    assert!(machine.tables.is_user_2m(DATA));
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    machine.restore_user(&state).unwrap();
    assert!(matches!(machine.run().unwrap(), Exit::Syscall));
    machine
        .map(
            DATA + PAGE as u64,
            Some((backing.physical_address() + PAGE as u64, true, false)),
        )
        .unwrap();
    assert!(!machine.tables.is_user_2m(DATA));
    assert_eq!(machine.tlb_pending, TlbFlush::Full);
    machine
        .map_range(DATA, Some(backing.physical_address()), RANGE)
        .unwrap();
    assert!(machine.tables.is_user_2m(DATA));
    let retired = machine.tables.retired_pages();
    assert_eq!(retired, 1, "the replaced PT remains a retained walk owner");
    machine.restore_user(&state).unwrap();
    machine.cancellation().cancel().unwrap();
    assert!(matches!(machine.run().unwrap(), Exit::Canceled));
    machine.after_flush();
    assert_eq!(machine.tables.retired_pages(), retired);
    assert_eq!(machine.location().unwrap(), Some(Location::Restoring));
    machine.capture(Location::Restoring).unwrap();
    machine.restore_user(&state).unwrap();
    assert!(matches!(machine.run().unwrap(), Exit::Syscall));
    assert_eq!(machine.tables.retired_pages(), 0);
    assert_eq!(machine.tlb_inflight, TlbFlush::None);
}

#[test]
fn legacy_monitor_protocol_keeps_unconditional_cr3_invalidation() {
    use super::super::TlbFlush;
    let mut machine = Machine::new().unwrap();
    machine.cpu.ram.put(
        super::super::MAILBOX + trames_x86_64::monitor::TLB_PROTOCOL_OFFSET as usize,
        &0u64.to_le_bytes(),
    );
    machine
        .map_page(
            CODE,
            &[0x48, 0xff, 0x07, 0x0f, 0x05],
            super::super::Permissions::RX,
        )
        .unwrap();
    machine
        .map_page(DATA, &41u64.to_le_bytes(), super::super::Permissions::RW)
        .unwrap();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    machine.restore_user(&state).unwrap();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Syscall
    ));
    let gpa = machine.users[&DATA].0.storage.physical_address();
    // Model old transports: stopped PTE edit, no conditional protocol request.
    unsafe {
        machine
            .tables
            .map_user(DATA, gpa, false, false, || super::super::page(&machine.cpu))
    }
    .unwrap();
    assert_eq!(machine.tlb_pending, TlbFlush::None);
    machine.restore_user(&state).unwrap();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Exception {
            vector: 14,
            address: DATA,
            ..
        }
    ));
}

#[test]
fn stopped_context_cache_tracks_task_changes_and_explicit_register_writes() {
    use super::super::{
        WHvX64RegisterFs, WHV_REGISTER_VALUE, WHV_X64_SEGMENT_REGISTER, WHV_X64_SEGMENT_REGISTER_0,
    };
    let mut machine = Machine::new().unwrap();
    // mov rbx,fs:[0]; getpid
    machine
        .map_page(
            CODE,
            &[
                0x64, 0x48, 0x8b, 0x1c, 0x25, 0, 0, 0, 0, 0xb8, 39, 0, 0, 0, 0x0f, 0x05,
            ],
            super::super::Permissions::RX,
        )
        .unwrap();
    machine
        .map_page(DATA, &11u64.to_le_bytes(), super::super::Permissions::RW)
        .unwrap();
    machine
        .map_page(
            DATA + PAGE as u64,
            &22u64.to_le_bytes(),
            super::super::Permissions::RW,
        )
        .unwrap();
    let mut a = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    a.fs_base = DATA;
    a.fp.0[176..192].fill(0x11);
    let mut b = a.clone();
    b.fs_base += PAGE as u64;
    b.fp.0[176..192].fill(0x22);
    for state in [&a, &b, &a, &a, &b] {
        machine.restore_user(state).unwrap();
        assert!(matches!(
            machine.run().unwrap(),
            super::super::Exit::Syscall
        ));
        let actual = machine.checkpoint_user().unwrap();
        assert_eq!(actual.regs.rbx, if state.fs_base == DATA { 11 } else { 22 });
        assert_eq!(&actual.fp.0[176..192], &state.fp.0[176..192]);
    }
    machine.register_traffic.clear();
    machine.restore_user(&b).unwrap();
    assert_eq!(machine.register_traffic.sets.get(), 1);
    assert_eq!(machine.register_traffic.set_registers.get(), 1);
    machine
        .set(
            &[WHvX64RegisterFs],
            &[WHV_REGISTER_VALUE {
                Segment: WHV_X64_SEGMENT_REGISTER {
                    Base: DATA,
                    Limit: u32::MAX,
                    Selector: 0,
                    Anonymous: WHV_X64_SEGMENT_REGISTER_0 { Attributes: 0xc0f3 },
                },
            }],
        )
        .unwrap();
    assert!(machine.loaded_context.borrow().is_none());
    assert_eq!(machine.checkpoint_user().unwrap().fs_base, DATA);
    machine.restore_user(&b).unwrap();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Syscall
    ));
    assert_eq!(
        machine.checkpoint_user().unwrap().regs.rbx,
        22,
        "explicit hardware writes invalidate the cache"
    );
}

#[test]
fn closed_event_proof_rejects_unknown_exit_bits_and_explicit_nmi_state() {
    use super::super::{closed_out_event_state, WHvRegisterInterruptState, WHV_REGISTER_VALUE};
    assert!(closed_out_event_state(0x14, 2));
    assert!(closed_out_event_state(0x1c, 2));
    for bit in [0, 1, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15] {
        assert!(!closed_out_event_state(0x14 | 1 << bit, 2));
    }
    for flags in [0x102, 0x402] {
        assert!(!closed_out_event_state(0x14, flags));
    }
    let mut machine = Machine::new().unwrap();
    machine
        .map_page(
            CODE,
            &[0xb8, 39, 0, 0, 0, 0x0f, 0x05],
            super::super::Permissions::RX,
        )
        .unwrap();
    let state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    machine.restore_user(&state).unwrap();
    machine.run().unwrap();
    assert!(machine.settled_event_proof.get());
    let actual = machine.events().unwrap();
    assert!(!actual.pending && !actual.unsupported);
    machine
        .set(
            &[WHvRegisterInterruptState],
            &[WHV_REGISTER_VALUE { Reg64: 2 }],
        )
        .unwrap();
    assert!(!machine.closed_event_sources.get());
    assert!(!machine.settled_event_proof.get());
    assert!(
        machine.restore_user(&state).is_err(),
        "NmiMasked must prevent restoration"
    );
    machine
        .set(
            &[WHvRegisterInterruptState],
            &[WHV_REGISTER_VALUE { Reg64: 0 }],
        )
        .unwrap();
    machine.restore_user(&state).unwrap();
    assert!(machine.closed_event_sources.get());
}

#[test]
fn mailbox_syscalls_return_complete_state_before_migration() {
    // fld1; mov eax,0x12345678; movd xmm0,eax; getpid
    let mut memory = memory(&[
        0xd9, 0xe8, 0xb8, 0x78, 0x56, 0x34, 0x12, 0x66, 0x0f, 0x6e, 0xc0, 0xb8, 39, 0, 0, 0, 0x0f,
        0x05,
    ]);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.fs_base = DATA;
    let mut e = Executor::new().unwrap();
    e.begin_assignment().unwrap();
    assert!(matches!(
        e.run_with_media(
            &mut state,
            &mut view,
            Duration::from_secs(1),
            Default::default()
        ),
        Outcome::Syscall { .. }
    ));
    e.machine.register_traffic.clear();
    let began = Instant::now();
    for _ in 0..1000 {
        state.regs.rip = CODE + 2;
        assert!(matches!(
            e.run_with_media(
                &mut state,
                &mut view,
                Duration::from_secs(1),
                Default::default()
            ),
            Outcome::Syscall { .. }
        ));
    }
    let t = &e.machine.register_traffic;
    eprintln!(
        "WHPX_MAILBOX_REGISTER_TRAFFIC {{\"iterations\":1000,\"gets\":{},\"sets\":{},\"set_registers\":{},\"total_ns\":{}}}",
        t.gets.get(),
        t.sets.get(),
        t.set_registers.get(),
        began.elapsed().as_nanos()
    );
    assert_eq!(
        t.gets.get(),
        0,
        "complete syscall mailboxes need no FP/event get"
    );
    assert_eq!(
        t.set_registers.get(),
        1000,
        "same live context resumes with RIP only"
    );
    state.regs.rax = 77; // a completed Runtime syscall result must survive.
    assert_eq!(state.regs.rax, 77);
    assert_eq!(&state.fp.0[160..164], &0x1234_5678u32.to_le_bytes());
    assert_ne!(state.fp.0[4], 0, "x87 register stack is actual guest state");
    assert_eq!(state.fs_base, DATA);
    e.finish_assignment();
    let saved = state.fp.clone();
    state.regs.rip = CODE + 2;
    let mut other = Executor::new().unwrap();
    assert!(matches!(
        other.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(
        state.fp, saved,
        "complete mailbox state survives a different vCPU"
    );
}

#[test]
fn mailbox_preserves_explicit_host_fp_and_tls_edits() {
    // movd xmm0,esi; mov rbx,fs:[0]; syscall
    let mut memory = memory(&[
        0x66, 0x0f, 0x6e, 0xc6, 0x64, 0x48, 0x8b, 0x1c, 0x25, 0, 0, 0, 0, 0x0f, 0x05,
    ]);
    memory.write_array(DATA, 11u64.to_le_bytes()).unwrap();
    memory
        .map(DATA + PAGE as u64, PAGE as u64, Permissions::RW)
        .unwrap();
    memory
        .write_array(DATA + PAGE as u64, 22u64.to_le_bytes())
        .unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.fs_base = DATA;
    state.regs.rax = 39;
    state.regs.rsi = 0x11223344;
    let mut e = Executor::new().unwrap();
    e.begin_assignment().unwrap();
    assert!(matches!(
        e.run_with_media(
            &mut state,
            &mut view,
            Duration::from_secs(1),
            Default::default()
        ),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.regs.rbx, 11);
    state.fs_base = DATA + PAGE as u64;
    state.regs.rip = CODE + 4; // skip MOVD: TLS edits must preserve live XMM0.
    state.regs.rax = 39;
    assert!(matches!(
        e.run_with_media(
            &mut state,
            &mut view,
            Duration::from_secs(1),
            Default::default()
        ),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.regs.rbx, 22);
    assert_eq!(&state.fp.0[160..164], &0x11223344u32.to_le_bytes());
    // Partial and whole-bank host edits apply to the complete returned state.
    state.regs.rip = CODE + 4;
    state.regs.rax = 39;
    assert!(matches!(
        e.run_with_media(
            &mut state,
            &mut view,
            Duration::from_secs(1),
            Default::default()
        ),
        Outcome::Syscall { .. }
    ));
    state.fp = trames_execution::X86_64FpState::default();
    state.fp.0[160..164].copy_from_slice(&0x55667788u32.to_le_bytes());
    state.fp.0[176..192].fill(0x55);
    state.regs.rip = CODE + 4;
    state.regs.rax = 39;
    assert!(matches!(
        e.run_with_media(
            &mut state,
            &mut view,
            Duration::from_secs(1),
            Default::default()
        ),
        Outcome::Syscall { .. }
    ));
    e.finish_assignment();
    assert_eq!(&state.fp.0[160..164], &0x55667788u32.to_le_bytes());
    assert_eq!(&state.fp.0[176..192], &[0x55; 16]);
    assert_eq!(state.fs_base, DATA + PAGE as u64);
}

#[test]
fn deadline_interrupt_and_real_fault_return_complete_state() {
    for stop in 0..3 {
        // movd xmm0,esi; getpid; UD2
        let mut memory = memory(&[
            0x66, 0x0f, 0x6e, 0xc6, 0xb8, 39, 0, 0, 0, 0x0f, 0x05, 0x0f, 0x0b,
        ]);
        let mut registry = Registry::default();
        registry.use_hardware();
        let mut view = memory.hardware_view(&mut registry).unwrap();
        view.enable_hardware();
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        state.regs.rsi = 0x55667788;
        let mut e = Executor::new().unwrap();
        e.begin_assignment().unwrap();
        assert!(matches!(
            e.run_with_media(
                &mut state,
                &mut view,
                Duration::from_secs(1),
                Default::default()
            ),
            Outcome::Syscall { .. }
        ));
        state.regs.rax = 99;
        if stop == 1 {
            e.interrupt.request_exit();
        }
        let duration = if stop == 0 {
            Duration::ZERO
        } else {
            Duration::from_secs(1)
        };
        let result = e.run_with_media(&mut state, &mut view, duration, Default::default());
        if stop == 2 {
            assert!(
                matches!(
                    result,
                    Outcome::Fault(Fault::Exception(X86_64Exception { vector: 6, .. }))
                ),
                "{result:?}"
            );
        } else {
            assert!(matches!(result, Outcome::Yield { .. }), "{result:?}");
            assert_eq!(state.regs.rax, 99);
        }
        assert_eq!(&state.fp.0[160..164], &0x55667788u32.to_le_bytes());
        e.finish_assignment();
    }
}

#[test]
fn mailbox_observes_guest_tls_selector_and_base() {
    // Load the known DPL3 data descriptor into FS; movd xmm0,esi; arch_prctl.
    let mut memory = memory(&[
        0xb8, 0x2b, 0, 0, 0, 0x8e, 0xe0, 0x66, 0x0f, 0x6e, 0xc6, 0xb8, 158, 0, 0, 0, 0x0f, 0x05,
    ]);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.fs_base = DATA;
    state.regs.rsi = 0x99aabbcc;
    let mut e = Executor::new().unwrap();
    e.begin_assignment().unwrap();
    assert!(matches!(
        e.run_with_media(
            &mut state,
            &mut view,
            Duration::from_secs(1),
            Default::default()
        ),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.fs_selector, 0x2b);
    assert_eq!(
        state.fs_base, 0,
        "guest segment loads are observed, not guessed from the prior task snapshot"
    );
    assert_eq!(&state.fp.0[160..164], &0x99aabbccu32.to_le_bytes());
    e.finish_assignment();
}

#[test]
fn retained_old_view_excludes_its_physical_slot_from_warm_reuse() {
    let mut m = memory(LOAD);
    m.write_array(DATA, 11u64.to_le_bytes()).unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut old = m.hardware_view(&mut registry).unwrap();
    old.enable_hardware();
    let mut e = Executor::new().unwrap();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    assert!(matches!(
        e.run(&mut state, &mut old, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    let owner = e.pages()[&DATA].owner.clone();
    let original_gpa = owner.upgrade().unwrap().physical_address();
    // The owning Memory can disappear while this frozen View still owns its
    // frames. No mapping mutation or concurrent hardware entry is performed.
    drop(m);
    let replacement = allocate_leaf(&e.vm, old.hardware_ranges_enabled(), None).unwrap();
    assert!(
        owner.upgrade().is_some(),
        "the actual frozen View retains the old hardware owner"
    );
    assert_ne!(
        replacement.physical_address(),
        original_gpa,
        "an old View's bytes cannot become a warm free slot"
    );
    assert_eq!(old.read_array::<8>(DATA).unwrap(), 11u64.to_le_bytes());
    drop(old);
    assert!(
        owner.upgrade().is_some(),
        "a still-installed root retains its physical mappings"
    );
    drop(e);
    assert!(owner.upgrade().is_none());
}

#[test]
fn recycled_gpa_cannot_leak_through_an_inactive_root_or_expired_journal() {
    for updates in [0, 40] {
        let mut a = memory(LOAD);
        a.write_array(DATA, 11u64.to_le_bytes()).unwrap();
        let mut b = memory(LOAD);
        b.write_array(DATA, 22u64.to_le_bytes()).unwrap();
        let mut registry = Registry::default();
        registry.use_hardware();
        let mut e = Executor::new().unwrap();
        load(&mut e, &mut a, &mut registry, 11);
        let old = e.pages()[&DATA].owner.clone();
        let gpa = old.upgrade().unwrap().physical_address();
        load(&mut e, &mut b, &mut registry, 22); // A's old shadow root is now inactive.
        a.unmap(DATA, PAGE as u64).unwrap();
        let view = a.hardware_view(&mut registry).unwrap();
        let ranges = view.hardware_ranges_enabled();
        drop(view);
        a.commit_parallel().unwrap();
        assert!(old.upgrade().is_none());
        // Use the same allocator as the original leaf. Hold earlier free
        // slots until we own that exact address, independent of free order.
        let mut pressure = Vec::new();
        let replacement = loop {
            let page = allocate_leaf(&e.vm, ranges, None).unwrap();
            if page.physical_address() == gpa {
                break page;
            }
            pressure.push(page);
            assert!(
                pressure.len() < 2 * RANGE as usize / PAGE,
                "original leaf was not recycled within two warm arenas"
            );
        };
        assert_eq!(
            replacement.physical_address(),
            gpa,
            "test must reuse the exact old GPA while its shadow root exists"
        );
        unsafe {
            replacement.pointer().cast::<u64>().write(77);
        }
        for _ in 0..updates {
            a.protect(CODE, PAGE as u64, Permissions::R).unwrap();
            let view = a.hardware_view(&mut registry).unwrap();
            drop(view);
            a.commit_parallel().unwrap();
            a.protect(CODE, PAGE as u64, Permissions::RX).unwrap();
            let view = a.hardware_view(&mut registry).unwrap();
            drop(view);
            a.commit_parallel().unwrap();
        }
        let (outcome, state) = execute(&mut e, &mut a, &mut registry, CODE);
        assert!(
            matches!(outcome, Outcome::Fault(Fault::Memory { .. })),
            "old root read another owner's bytes: {outcome:?}"
        );
        assert_eq!(state.regs.rip, CODE);
        load(&mut e, &mut b, &mut registry, 22);
    }
}

#[test]
fn complete_avx_task_bank_migrates_between_twenty_distinct_vcpus_and_owner_threads() {
    if super::super::features::profile().unwrap().structured & (1 << 5) == 0 {
        return;
    }
    use std::sync::mpsc;
    let mut initial = X86_64UserState::for_exec(CODE, 0x701000);
    initial.avx = Some(trames_execution::X86_64AvxState::default());
    for reg in 0..16 {
        for lane in 0..4 {
            let value = (reg as u64 * 100 + lane as u64 + 1).to_le_bytes();
            if lane < 2 {
                initial.fp.0[160 + reg * 16 + lane * 8..168 + reg * 16 + lane * 8]
                    .copy_from_slice(&value);
            } else {
                initial.avx.as_mut().unwrap().0
                    [reg * 16 + (lane - 2) * 8..reg * 16 + (lane - 1) * 8]
                    .copy_from_slice(&value);
            }
        }
    }
    let mut expected = initial.clone();
    expected.fp.0[160..168].copy_from_slice(&21u64.to_le_bytes());
    expected.fp.0[168..176].copy_from_slice(&22u64.to_le_bytes());
    expected.avx.as_mut().unwrap().0[..8].copy_from_slice(&23u64.to_le_bytes());
    expected.avx.as_mut().unwrap().0[8..16].copy_from_slice(&24u64.to_le_bytes());
    let mut senders = Vec::new();
    let mut receivers = Vec::new();
    for _ in 0..21 {
        let (send, receive) = mpsc::channel();
        senders.push(send);
        receivers.push(Some(receive));
    }
    let (ready_send, ready_receive) = mpsc::channel();
    let mut releases = Vec::new();
    let mut workers = Vec::new();
    for slot in 0..20 {
        let receive = receivers[slot].take().unwrap();
        let send = senders[slot + 1].clone();
        let ready = ready_send.clone();
        let (release, released) = mpsc::channel();
        releases.push(release);
        workers.push(std::thread::spawn(move || {
            let mut machine = Machine::new().unwrap();
            machine.set_topology(slot as u32, 20).unwrap();
            // vpaddq [rdi],ymm0,ymm0; getpid. No compiler-generated VZEROUPPER.
            machine
                .map_page(
                    CODE,
                    &[0xc5, 0xfd, 0xd4, 0x07, 0xb8, 39, 0, 0, 0, 0x0f, 0x05],
                    super::super::Permissions::RX,
                )
                .unwrap();
            let one: Vec<u8> = [1u64; 4].into_iter().flat_map(u64::to_le_bytes).collect();
            machine
                .map_page(DATA, &one, super::super::Permissions::READ)
                .unwrap();
            machine
                .map_page(0x700000, &[], super::super::Permissions::RW)
                .unwrap();
            ready.send(machine.cpu.id).unwrap();
            let mut state: X86_64UserState = receive.recv().unwrap();
            state.regs.rip = CODE;
            state.regs.rdi = DATA;
            machine.restore_user(&state).unwrap();
            assert!(matches!(
                machine.run().unwrap(),
                super::super::Exit::Syscall
            ));
            send.send(machine.checkpoint_user().unwrap()).unwrap();
            // Keep all twenty vCPUs alive, preventing slot reuse from turning
            // a migration check into repeated allocation of one virtual CPU.
            let _ = released.recv();
        }));
    }
    let cpus: std::collections::BTreeSet<_> = (0..20)
        .map(|_| ready_receive.recv_timeout(Duration::from_secs(30)).unwrap())
        .collect();
    assert_eq!(cpus.len(), 20);
    senders[0].send(initial).unwrap();
    let actual = receivers[20]
        .take()
        .unwrap()
        .recv_timeout(Duration::from_secs(30))
        .unwrap();
    for release in releases {
        let _ = release.send(());
    }
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(actual.fp, expected.fp);
    assert_eq!(actual.avx, expected.avx);
    eprintln!("WHPX_AVX_MIGRATION vcpus=20 owner_threads=20 all_ymm_lanes=passed");
}

#[test]
fn mailbox_avx_syscalls_skip_fp_apis_and_observe_an_explicit_upper_bank_replacement() {
    if super::super::features::profile().unwrap().structured & (1 << 5) == 0 {
        return;
    }
    let mut m = memory(&[0xc5, 0xfd, 0xd4, 0x07, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
    let one: Vec<u8> = [1u64; 4].into_iter().flat_map(u64::to_le_bytes).collect();
    m.write(DATA, &one).unwrap();
    m.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = m.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut e = Executor::new().unwrap();
    e.begin_assignment().unwrap();
    let mut state = X86_64UserState::for_exec(CODE, 0x701000);
    state.avx = Some(trames_execution::X86_64AvxState::default());
    state.regs.rdi = DATA;
    let run = |e: &mut Executor, state: &mut X86_64UserState, view: &mut View| {
        state.regs.rip = CODE;
        let outcome = e.run_with_media(state, view, Duration::from_secs(10), Default::default());
        assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    };
    run(&mut e, &mut state, &mut view);
    e.machine.register_traffic.clear();
    let get = super::super::profile::test_calls("get_xsave");
    let set = super::super::profile::test_calls("set_xsave");
    for _ in 0..1000 {
        run(&mut e, &mut state, &mut view);
    }
    assert_eq!(e.machine.register_traffic.gets.get(), 0);
    assert_eq!(super::super::profile::test_calls("get_xsave"), get);
    assert_eq!(super::super::profile::test_calls("set_xsave"), set);
    // Explicit replacement of the complete returned upper bank.
    state.avx = Some(trames_execution::X86_64AvxState([0xa5; 256]));
    run(&mut e, &mut state, &mut view);
    e.finish_assignment();
    assert_eq!(
        u64::from_le_bytes(state.fp.0[160..168].try_into().unwrap()),
        1002
    );
    let mut expected = trames_execution::X86_64AvxState([0xa5; 256]);
    for lane in 0..2 {
        expected.0[lane * 8..lane * 8 + 8].copy_from_slice(&0xa5a5_a5a5_a5a5_a5a6u64.to_le_bytes());
    }
    assert_eq!(state.avx, Some(expected));
}

#[test]
fn cancelled_address_space_switch_preserves_pending_mailbox_context() {
    let mut machine = Machine::new().unwrap();
    machine
        .map_page(CODE, &[0x0f, 0x05], super::super::Permissions::RX)
        .unwrap();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.fs_base = DATA;
    state.fp.0[160..176].fill(0x11);
    machine.restore_user(&state).unwrap();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Syscall
    ));
    state = machine.checkpoint_user().unwrap();
    state.fs_base = DATA + PAGE as u64;
    state.fp.0[160..176].fill(0x22);
    machine.restore_user(&state).unwrap();
    let next = machine.new_address_space().unwrap();
    let previous = machine.switch_address_space(next).unwrap();
    machine.cancellation().cancel().unwrap();
    assert!(matches!(
        machine.run().unwrap(),
        super::super::Exit::Canceled
    ));
    assert_eq!(machine.location().unwrap(), Some(Location::Restoring));
    let actual = machine.capture(Location::Restoring).unwrap();
    assert_eq!(
        actual.fs_base, state.fs_base,
        "CR3 does not change the pending TLS restore"
    );
    assert_eq!(
        actual.fp, state.fp,
        "capture must retain FP that has not reached hardware yet"
    );
    machine.retire_address_space(previous);
}

#[test]
fn memory_request_at_mailbox_pauses_without_cancel_or_xsave_and_revokes_pte() {
    struct Pause<'a> {
        memory: &'a mut Memory,
        registry: &'a mut Registry,
        calls: usize,
    }
    impl trames_engine::MemoryPause for Pause<'_> {
        fn pause(&mut self, view: &mut Option<Box<View>>) -> bool {
            self.calls += 1;
            drop(view.take());
            self.memory.unmap(DATA, 4096).unwrap();
            self.memory.map(DATA, 4096, Permissions::RW).unwrap();
            self.memory.write_array(DATA, 99u64.to_le_bytes()).unwrap();
            self.memory.commit_parallel().unwrap();
            let mut next = self.memory.hardware_view(self.registry).unwrap();
            next.enable_hardware();
            *view = Some(Box::new(next));
            true
        }
    }
    for interrupted_monitor in [false, true] {
        // Replace a hot PTE while retaining its old RAM so stale translation
        // cannot accidentally read the new value from a recycled physical page.
        let mut memory = memory(&[0x48, 0x8b, 0x1f, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
        memory.write_array(DATA, 17u64.to_le_bytes()).unwrap();
        let mut registry = Registry::default();
        registry.use_hardware();
        let mut view = memory.hardware_view(&mut registry).unwrap();
        view.enable_hardware();
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        state.regs.rdi = DATA;
        let mut e = Executor::new().unwrap();
        assert!(matches!(
            e.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        assert_eq!(state.regs.rbx, 17);
        let original = e.pages()[&DATA].owner.upgrade().unwrap();
        state.regs.rip = CODE;
        state.fs_base = DATA + 0x100;
        state.gs_base = DATA + 0x200;
        state.fp.0[160..176].fill(0x5a);
        if let Some(avx) = &mut state.avx {
            avx.0.fill(0x7b);
        }
        let expected_fp = state.fp.clone();
        let expected_avx = state.avx.clone();
        let mut view = Some(Box::new(view));
        let mut pause = Pause {
            memory: &mut memory,
            registry: &mut registry,
            calls: 0,
        };
        let before_monitor = super::super::profile::test_calls("mm_resume_monitor");
        if interrupted_monitor {
            e.machine.cancellation().cancel().unwrap();
            e.machine.memory_interrupt_after_native_return = true;
        } else {
            e.memory_interrupt_on_entry = true;
        }
        let before_cancel = super::super::profile::test_calls("cancel");
        let before_xsave = super::super::profile::test_calls("get_xsave");
        let outcome = e.run_with_memory_pause(
            &mut state,
            &mut view,
            Duration::from_secs(1),
            Default::default(),
            &mut pause,
        );
        assert_eq!(pause.calls, 1);
        assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
        assert_eq!(state.regs.rbx, 99, "the hot PTE must use replacement RAM");
        assert_ne!(
            e.pages()[&DATA].owner.upgrade().unwrap().physical_address(),
            original.physical_address()
        );
        assert_eq!(super::super::profile::test_calls("cancel"), before_cancel);
        // The ordinary final syscall handoff may capture FP. The in-place pause
        // itself, including synchronization, must have issued neither native API.
        assert_eq!(e.memory_resume_traffic, Some((before_cancel, before_xsave)));
        assert_eq!(
            super::super::profile::test_calls("mm_resume_monitor"),
            before_monitor + u64::from(interrupted_monitor)
        );
        assert_eq!(state.fs_base, DATA + 0x100);
        assert_eq!(state.gs_base, DATA + 0x200);
        assert_eq!(state.fp, expected_fp);
        assert_eq!(state.avx, expected_avx);
    }
}

#[test]
fn native_return_closes_run_admission_before_control_and_measurement_tail() {
    for cpuid in [false, true] {
        let mut machine = super::super::Machine::new().unwrap();
        let code: &[u8] = if cpuid {
            &[0x0f, 0xa2, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]
        } else {
            &[0xb8, 39, 0, 0, 0, 0x0f, 0x05]
        };
        machine
            .map_page(CODE, code, super::super::Permissions::RX)
            .unwrap();
        machine
            .restore_user(&X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000))
            .unwrap();
        let interrupt = Interrupt::new(machine.cancellation());
        machine.memory_interrupt_after_native_return = true;
        let before = super::super::profile::test_calls("cancel");
        let runs = super::super::profile::test_calls("run");
        let exit = machine.run_interruptible(Some(&interrupt)).unwrap();
        if cpuid {
            assert!(matches!(exit, super::super::Exit::Canceled));
            assert!(machine.clean_user_stop());
            assert_eq!(machine.capture(Location::User).unwrap().regs.rip, CODE + 2);
        } else {
            assert!(matches!(exit, super::super::Exit::Syscall));
            assert!(machine.clean_mapping_stop());
        }
        assert_eq!(interrupt.take_requests(), Interrupt::MEMORY);
        assert_eq!(super::super::profile::test_calls("cancel"), before);
        assert_eq!(super::super::profile::test_calls("run"), runs + 1);
    }
}

#[test]
fn aborted_monitor_mapping_pause_returns_without_touching_relinquished_view() {
    use trames_x86_64::monitor;
    struct Abort;
    impl trames_engine::MemoryPause for Abort {
        fn pause(&mut self, view: &mut Option<Box<View>>) -> bool {
            drop(view.take());
            false
        }
    }
    let mut memory = memory(&[0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    let mut e = Executor::new().unwrap();
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    state.regs.rip = CODE;
    state.fs_base = DATA;
    let expected = state.clone();
    e.machine.cancellation().cancel().unwrap();
    e.machine.memory_interrupt_after_native_return = true;
    let mut view = Some(Box::new(view));
    let before = super::super::profile::test_calls("mm_abort");
    let outcome = e.run_with_memory_pause(
        &mut state,
        &mut view,
        Duration::from_secs(1),
        Default::default(),
        &mut Abort,
    );
    assert!(matches!(outcome, Outcome::Yield { .. }), "{outcome:?}");
    assert!(view.is_none());
    assert!(memory.parallel_views_quiescent());
    assert_eq!(super::super::profile::test_calls("mm_abort"), before + 1);
    assert_eq!(state, expected);
    assert!(
        e.machine.mutable_checkpoint().is_ok(),
        "the cold return completed its checkpoint"
    );
    // A completed syscall/fault may require View-dependent dispatch. Its save
    // must reach the ordinary event boundary before relinquishing that View.
    let mut exit = super::super::WHV_RUN_VP_EXIT_CONTEXT::default();
    exit.VpContext.Cs.Selector = checkpoint::KERNEL_CS;
    for offset in [
        monitor::SYSCALL_OFFSET,
        0x700,
        monitor::CONTEXT_SAVE_OFFSET,
        monitor::EXCEPTION_OFFSET,
    ] {
        exit.VpContext.Rip = monitor::VIRTUAL_BASE + offset;
        assert!(!matches!(
            e.machine.stopped_location(&exit),
            super::super::Stop::Monitor
        ));
    }
}

#[test]
#[ignore = "native 2ms timer/16ms residency acceptance; run on an idle host"]
fn uncontended_user_deadlines_renew_until_bounded_residency_then_capture_once() {
    struct Continue;
    impl trames_engine::MemoryPause for Continue {
        fn pause(&mut self, _: &mut Option<Box<View>>) -> bool {
            false
        }
        fn can_extend_slice(&self) -> bool {
            true
        }
    }
    // inc rax; jmp back. This never reaches a syscall or changes mappings.
    let mut memory = memory(&[0x48, 0xff, 0xc0, 0xeb, 0xfb, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut view = Some(Box::new(view));
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    let mut e = Executor::new().unwrap();
    state.regs.rip = CODE + 5;
    assert!(matches!(
        e.run(
            &mut state,
            view.as_deref_mut().unwrap(),
            Duration::from_secs(1)
        ),
        Outcome::Syscall { .. }
    ));
    state.regs.rip = CODE;
    state.regs.rax = 0;
    let before_xsave = super::super::profile::test_calls("get_xsave");
    let before_renew = super::super::profile::test_calls("slice_renew");
    let outcome = e.run_with_memory_pause(
        &mut state,
        &mut view,
        Duration::from_millis(2),
        Default::default(),
        &mut Continue,
    );
    assert!(matches!(outcome, Outcome::Yield { .. }), "{outcome:?}");
    assert!(state.regs.rax > 0);
    assert!(super::super::profile::test_calls("slice_renew") > before_renew);
    assert_eq!(
        super::super::profile::test_calls("get_xsave") - before_xsave,
        1,
        "only the final cold handoff captures state"
    );
}

#[test]
fn competing_slice_obligation_keeps_the_first_deadline_as_a_cold_handoff() {
    struct Competitor;
    impl trames_engine::MemoryPause for Competitor {
        fn pause(&mut self, _: &mut Option<Box<View>>) -> bool {
            false
        }
        fn can_extend_slice(&self) -> bool {
            false
        }
    }
    let mut memory = memory(&[0x48, 0xff, 0xc0, 0xeb, 0xfb]);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut view = Some(Box::new(view));
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    let mut e = Executor::new().unwrap();
    let before = super::super::profile::test_calls("slice_renew");
    let outcome = e.run_with_memory_pause(
        &mut state,
        &mut view,
        Duration::from_millis(2),
        Default::default(),
        &mut Competitor,
    );
    assert!(matches!(outcome, Outcome::Yield { .. }), "{outcome:?}");
    assert_eq!(super::super::profile::test_calls("slice_renew"), before);
}

#[test]
#[ignore = "Stage4A native host/WHP DefaultResult and VEX instruction prerequisite probe"]
fn avx_vnni_prerequisite_probe_records_default_cpuid_and_executes_dot_product() {
    let mut memory = memory(&[
        0xb8, 7, 0, 0, 0, 0xb9, 1, 0, 0, 0, 0x0f, 0xa2, 0xb8, 39, 0, 0, 0, 0x0f, 0x05,
    ]);
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    let mut e = Executor::new().unwrap();
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    let default = e
        .machine
        .vnni_default
        .get()
        .expect("WHP CPUID 7:1 DefaultResult observed");
    let host = std::arch::x86_64::__cpuid_count(7, 1);
    let mut xsave_capability = 0u64;
    let mut written = 0;
    let status = unsafe {
        e.machine.partition.api.capability(
            super::super::WHvCapabilityCodeProcessorXsaveFeatures,
            (&raw mut xsave_capability).cast(),
            8,
            &mut written,
        )
    };
    eprintln!(
        "VNNI prerequisite host_eax={:#x} whp_default={default:?} xsave_capability={xsave_capability:#x} status={status:#x} bytes={written}",
        host.eax
    );
    if host.eax & 16 == 0 || default[0] & 16 == 0 {
        eprintln!("VNNI SKIP: host or WHP does not advertise AVX-VNNI; guest policy unchanged");
        return;
    }
    drop(view);
    memory.protect(CODE, 4096, Permissions::RW).unwrap();
    // vmovd/vpbroadcastd of byte 1 and signed byte 2, zero accumulator,
    // VEX vpdpbusd ymm2,ymm0,ymm1; vmovdqu [rdi],ymm2; getpid.
    memory
        .write(
            CODE,
            &[
                0xb8, 0x01, 0x01, 0x01, 0x01, 0xc5, 0xf9, 0x6e, 0xc0, 0xc4, 0xe2, 0x7d, 0x58, 0xc0,
                0xb8, 0x02, 0x02, 0x02, 0x02, 0xc5, 0xf9, 0x6e, 0xc8, 0xc4, 0xe2, 0x7d, 0x58, 0xc9,
                0xc5, 0xed, 0xef, 0xd2, 0xc4, 0xe2, 0x7d, 0x50, 0xd1, 0xc5, 0xfe, 0x7f, 0x17, 0xb8,
                0x27, 0x00, 0x00, 0x00, 0x0f, 0x05,
            ],
        )
        .unwrap();
    memory.protect(CODE, 4096, Permissions::RX).unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    state.regs.rip = CODE;
    state.regs.rdi = DATA;
    let outcome = e.run(&mut state, &mut view, Duration::from_secs(1));
    assert!(matches!(outcome, Outcome::Syscall { .. }), "{outcome:?}");
    let expected = [8u32.to_le_bytes(); 8].concat();
    assert_eq!(view.read_array::<32>(DATA).unwrap().as_slice(), expected);
    eprintln!(
        "VNNI numeric PASS: eight lanes = 8; signal/migration acceptance and CPUID exposure still pending"
    );
}

// The loop and warmup stub share code, but DATA is a distant mapping so code
// prefill cannot hide the repaired data fault in the deadline regression.
const RENEW_CODE: &[u8] = &[
    0x48, 0x8b, 0x1f, 0x48, 0xff, 0xc0, 0xeb, 0xfb, 0x48, 0x8b, 0x1f, 0xb8, 39, 0, 0, 0, 0x0f, 0x05,
];
struct SliceContinuation(bool);
impl trames_engine::MemoryPause for SliceContinuation {
    fn pause(&mut self, _: &mut Option<Box<View>>) -> bool {
        false
    }
    fn can_extend_slice(&self) -> bool {
        self.0
    }
}
#[test]
#[ignore = "native repaired-fault 2ms/16ms deadline acceptance; run on an idle host"]
fn repaired_fault_renews_expired_quantum_before_any_cold_capture() {
    let mut memory = memory(RENEW_CODE);
    memory.write_array(DATA, 17u64.to_le_bytes()).unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE + 11, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    let mut e = Executor::new().unwrap();
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert!(!e.pages().contains_key(&DATA));
    state.regs.rip = CODE;
    state.regs.rax = 0;
    e.repair_delay = Some(Duration::from_millis(3));
    let mut view = Some(Box::new(view));
    let xsave = super::super::profile::test_calls("get_xsave");
    let renew = super::super::profile::test_calls("slice_renew");
    let result = e.run_with_memory_pause(
        &mut state,
        &mut view,
        Duration::from_millis(2),
        Default::default(),
        &mut SliceContinuation(true),
    );
    assert!(matches!(result, Outcome::Yield { .. }), "{result:?}");
    assert!(
        state.regs.rax > 0,
        "the repaired fault must resume guest instructions"
    );
    assert_eq!(state.regs.rbx, 17);
    assert!(e.repair_delay.is_none());
    assert!(super::super::profile::test_calls("slice_renew") > renew);
    assert_eq!(
        super::super::profile::test_calls("get_xsave") - xsave,
        1,
        "only the final bounded-residency handoff captures FP"
    );
}
#[test]
#[ignore = "native mapping-pause 2ms expiry, contention and repeated request acceptance"]
fn expired_mapping_pause_renews_without_capture_and_preserves_pending_requests() {
    struct Pause<'a> {
        memory: &'a mut Memory,
        registry: &'a mut Registry,
        interrupt: Arc<Interrupt>,
        extend: bool,
        repeat: bool,
        calls: usize,
    }
    impl trames_engine::MemoryPause for Pause<'_> {
        fn pause(&mut self, view: &mut Option<Box<View>>) -> bool {
            self.calls += 1;
            drop(view.take());
            self.memory.unmap(DATA, 4096).unwrap();
            self.memory.map(DATA, 4096, Permissions::RW).unwrap();
            self.memory.write_array(DATA, 99u64.to_le_bytes()).unwrap();
            self.memory.commit_parallel().unwrap();
            std::thread::sleep(Duration::from_millis(3));
            let mut next = self.memory.hardware_view(self.registry).unwrap();
            next.enable_hardware();
            *view = Some(Box::new(next));
            if self.repeat && self.calls == 1 {
                self.interrupt.request_memory_exit();
            }
            true
        }
        fn can_extend_slice(&self) -> bool {
            self.extend
        }
    }
    for (extend, repeat) in [(true, false), (true, true), (false, false)] {
        let mut memory = memory(RENEW_CODE);
        memory.write_array(DATA, 17u64.to_le_bytes()).unwrap();
        let mut registry = Registry::default();
        registry.use_hardware();
        let mut view = memory.hardware_view(&mut registry).unwrap();
        view.enable_hardware();
        let mut state = X86_64UserState::for_exec(CODE + 8, 0x7fff_ffff_e000);
        state.regs.rdi = DATA;
        let mut e = Executor::new().unwrap();
        assert!(matches!(
            e.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        let _old = e.pages()[&DATA].owner.upgrade().unwrap();
        state.regs.rip = CODE;
        state.regs.rax = 0;
        state.regs.rcx = 0x303;
        state.regs.rdx = 0x404;
        state.regs.rsi = 0x505;
        state.regs.rbp = 0x606;
        state.regs.r8 = 0x808;
        state.regs.r9 = 0x909;
        state.regs.r10 = 0xa0a;
        state.regs.r11 = 0xb0b;
        state.regs.r12 = 0xc0c;
        state.regs.r13 = 0xd0d;
        state.regs.r14 = 0xe0e;
        state.regs.r15 = 0xf0f;
        state.fs_base = DATA + 0x100;
        state.gs_base = DATA + 0x200;
        for reg in 0..16 {
            state.fp.0[160 + reg * 16..176 + reg * 16].fill(reg as u8 + 1);
        }
        state.avx = Some(trames_execution::X86_64AvxState::default());
        for reg in 0..16 {
            state.avx.as_mut().unwrap().0[reg * 16..reg * 16 + 16].fill(reg as u8 + 17);
        }
        let mut expected = state.clone();
        let mut view = Some(Box::new(view));
        let mut pause = Pause {
            memory: &mut memory,
            registry: &mut registry,
            interrupt: e.interrupt.clone(),
            extend,
            repeat,
            calls: 0,
        };
        e.memory_interrupt_on_entry = true;
        let before = super::super::profile::test_calls("get_xsave");
        let deadline_fallback = super::super::profile::test_calls("mm_fallback_deadline");
        let renew = super::super::profile::test_calls("slice_renew");
        let result = e.run_with_memory_pause(
            &mut state,
            &mut view,
            Duration::from_millis(2),
            Default::default(),
            &mut pause,
        );
        assert!(matches!(result, Outcome::Yield { .. }), "{result:?}");
        assert_eq!(pause.calls, if repeat { 2 } else { 1 });
        assert_eq!(
            super::super::profile::test_calls("mm_fallback_deadline"),
            deadline_fallback
        );
        if extend {
            assert!(state.regs.rax > 0);
            assert_eq!(state.regs.rbx, 99);
            assert!(super::super::profile::test_calls("slice_renew") > renew);
            assert_eq!(super::super::profile::test_calls("get_xsave") - before, 1);
            expected.regs.rax = state.regs.rax;
            expected.regs.rbx = 99;
            expected.regs.rip = state.regs.rip;
            expected.regs.rflags = state.regs.rflags;
        } else {
            assert_eq!(super::super::profile::test_calls("slice_renew"), renew);
            assert!(super::super::profile::test_calls("get_xsave") - before <= 1);
        }
        assert_eq!(state.regs, expected.regs);
        assert_eq!(state.fp, expected.fp);
        assert_eq!(state.avx, expected.avx);
        assert_eq!(state.fs_base, expected.fs_base);
        assert_eq!(state.gs_base, expected.gs_base);
    }
}
#[test]
#[ignore = "native retained syscall 2ms renewal and original residency/absolute deadline acceptance"]
fn short_syscall_reentry_renews_only_inside_original_assignment_limits() {
    for absolute in [false, true] {
        let mut memory = memory(&[0x0f, 0x05, 0xeb, 0xfc]);
        let mut registry = Registry::default();
        registry.use_hardware();
        let mut view = memory.hardware_view(&mut registry).unwrap();
        view.enable_hardware();
        let mut view = Some(Box::new(view));
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        let mut e = Executor::new().unwrap();
        e.begin_assignment().unwrap();
        let limit = absolute.then(|| Instant::now() + Duration::from_millis(10));
        e.set_deadline(limit);
        let mut calls = 0;
        let mut residency = None;
        let before = super::super::profile::test_calls("slice_renew");
        loop {
            let result = e.run_with_memory_pause(
                &mut state,
                &mut view,
                Duration::from_millis(2),
                Default::default(),
                &mut SliceContinuation(true),
            );
            match result {
                Outcome::Syscall { .. } => {
                    calls += 1;
                    assert!(calls < 16);
                    let current = e.residency_end.unwrap();
                    assert_eq!(*residency.get_or_insert(current), current);
                    if let Some(limit) = limit {
                        assert!(e.budget.as_ref().unwrap().0 <= limit);
                    }
                    std::thread::sleep(Duration::from_millis(3));
                }
                Outcome::Yield { .. } => break,
                other => panic!("{other:?}"),
            }
        }
        assert!(
            calls >= 2,
            "a short syscall cannot end the assignment at its old2ms boundary"
        );
        assert!(super::super::profile::test_calls("slice_renew") > before);
        assert_eq!(e.residency_end, residency);
        assert!(e.budget.is_none());
        assert!(Instant::now() >= limit.unwrap_or(residency.unwrap()));
        e.finish_assignment();
    }
}

#[test]
fn additive_protection_exports_live_reservation_as_two_mib_and_reclaims_after_unmap() {
    let mut memory = Memory::new(trames_memory::ADDRESS_LIMIT as usize);
    memory.map(CODE, 4096, Permissions::RW).unwrap();
    memory.write(CODE, LOAD).unwrap();
    memory.protect(CODE, 4096, Permissions::RX).unwrap();
    memory.reserve(DATA, RANGE, false).unwrap();
    memory.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    assert!(matches!(
        view.read_array::<1>(DATA),
        Err(trames_memory::MemoryError::Permission { .. })
    ));
    assert!(memory
        .protect_additive(DATA, RANGE, Permissions::RW)
        .unwrap());
    let mut executor = Executor::new().unwrap();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    assert!(matches!(
        executor.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.regs.rbx, 0);
    assert!(executor.is_user_2m(DATA));
    assert!(executor.ranges().contains_key(&DATA));
    let owner = executor.ranges()[&DATA].owner.clone();
    drop(view);
    memory.commit_parallel().unwrap();
    memory.unmap(DATA, RANGE).unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    state.regs.rip = CODE;
    assert!(matches!(
        executor.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Fault(_)
    ));
    assert!(!executor.is_user_2m(DATA));
    assert!(!executor.ranges().contains_key(&DATA));
    assert!(
        owner.upgrade().is_none(),
        "unmap releases the original extent"
    );
    assert_eq!(memory.virtual_bytes(), 4096);
}

#[test]
fn expired_journal_batches_partial_chunk_holes_without_leaf_queries() {
    const COLD: u64 = DATA + 3 * RANGE;
    let mut memory = memory(LOAD);
    memory
        .map(DATA + PAGE as u64, RANGE - PAGE as u64, Permissions::RW)
        .unwrap();
    memory.map(COLD, PAGE as u64, Permissions::RW).unwrap();
    for index in 0..512u64 {
        memory
            .write_array(DATA + index * PAGE as u64, 713u64.to_le_bytes())
            .unwrap();
    }
    // Readonly frames use the sparse leaves, never the uniform RW block path.
    memory.protect(DATA, RANGE, Permissions::R).unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut executor = Executor::new().unwrap();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    for index in 0..512u64 {
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        state.regs.rdi = DATA + index * PAGE as u64;
        assert!(matches!(
            executor.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        assert_eq!(state.regs.rbx, 713);
    }
    assert_eq!(executor.pages().range(DATA..DATA + RANGE).count(), 512);
    drop(view);
    memory.commit_parallel().unwrap();
    memory
        .unmap(DATA + 16 * PAGE as u64, 480 * PAGE as u64)
        .unwrap();
    for index in 0..2056 {
        memory
            .protect(
                COLD,
                PAGE as u64,
                if index % 2 == 0 {
                    Permissions::R
                } else {
                    Permissions::RW
                },
            )
            .unwrap();
        drop(memory.parallel_view(&mut registry).unwrap());
        memory.commit_parallel().unwrap();
    }
    let before = executor.space().inspections[0].load(std::sync::atomic::Ordering::Relaxed);
    load(&mut executor, &mut memory, &mut registry, 713);
    assert_eq!(
        executor.space().inspections[0].load(std::sync::atomic::Ordering::Relaxed) - before,
        32,
        "the 480-page hole needs no per-page Runtime query"
    );
    assert_eq!(executor.pages().range(DATA..DATA + RANGE).count(), 32);
    assert!(!executor.pages().contains_key(&(DATA + 16 * PAGE as u64)));
    assert_eq!(executor.space().tables.chunk_pages(DATA), 32);
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA + 16 * PAGE as u64;
    assert!(
        matches!(
            executor.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Fault(_)
        ),
        "hole access must still fault"
    );
}

#[test]
fn fallback_hole_batches_stop_at_the_amd64_abi_address_limit() {
    const TOP: u64 = <X86_64Abi as GuestAbi>::ADDRESS_LIMIT;
    const COLD: u64 = DATA + 3 * RANGE;
    fn expire(memory: &mut Memory, registry: &mut Registry) {
        for index in 0..2056 {
            memory
                .protect(
                    COLD,
                    PAGE as u64,
                    if index % 2 == 0 {
                        Permissions::R
                    } else {
                        Permissions::RW
                    },
                )
                .unwrap();
            drop(memory.hardware_view(registry).unwrap());
            memory.commit_parallel().unwrap();
        }
    }
    fn access(executor: &mut Executor, memory: &mut Memory, registry: &mut Registry) -> Outcome {
        let mut view = memory.hardware_view(registry).unwrap();
        view.enable_hardware();
        let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
        state.regs.rdi = TOP - 2 * PAGE as u64;
        let outcome = executor.run(&mut state, &mut view, Duration::from_secs(1));
        drop(view);
        memory.commit_parallel().unwrap();
        outcome
    }
    let mut memory = memory(LOAD);
    memory
        .map(TOP - 2 * PAGE as u64, 2 * PAGE as u64, Permissions::RW)
        .unwrap();
    memory.map(COLD, PAGE as u64, Permissions::RW).unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut executor = Executor::new().unwrap();
    assert!(matches!(
        access(&mut executor, &mut memory, &mut registry),
        Outcome::Syscall { .. }
    ));
    memory.unmap(TOP - PAGE as u64, PAGE as u64).unwrap();
    expire(&mut memory, &mut registry);
    assert!(
        matches!(
            access(&mut executor, &mut memory, &mut registry),
            Outcome::Syscall { .. }
        ),
        "partial top chunk preserves its valid last user page"
    );
    memory.unmap(TOP - 2 * PAGE as u64, PAGE as u64).unwrap();
    expire(&mut memory, &mut registry);
    assert!(
        matches!(
            access(&mut executor, &mut memory, &mut registry),
            Outcome::Fault(_)
        ),
        "fully absent top chunk is reclaimed within the same ABI boundary"
    );
}

#[test]
fn twenty_native_cpus_share_one_mm_and_deduplicate_atomic_counter_faults() {
    let mut memory = memory(&[0xf0, 0xff, 0x07, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
    let mut registry = Registry::default();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let space = view.mm().execution_state::<SharedSpace>().unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(20));
    std::thread::scope(|scope| {
        let mut threads = Vec::new();
        for _ in 0..20 {
            let mut view = view.clone();
            let barrier = barrier.clone();
            threads.push(scope.spawn(move || {
                let mut executor = Executor::new().unwrap();
                let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
                state.regs.rdi = DATA;
                barrier.wait();
                let result = executor.run(&mut state, &mut view, Duration::from_secs(2));
                assert!(matches!(result, Outcome::Syscall { .. }), "{result:?}");
                executor.space().clone()
            }));
        }
        for thread in threads {
            assert!(Arc::ptr_eq(&space, &thread.join().unwrap()));
        }
    });
    assert_eq!(view.read_array::<4>(DATA).unwrap(), 20u32.to_le_bytes());
    assert_eq!(
        space.tables.mapped_pages(),
        2,
        "code and data each have exactly one shared mapping"
    );
    assert_eq!(space.tables.retired_count(), 0);
}

#[test]
fn live_anonymous_edits_without_present_ptes_do_not_cancel_native_cpus() {
    use trames_memory::parallel::AnonymousEdit;
    const LIVE: u64 = 0x2_0000_0000;
    let mut memory = memory(&[0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
    memory.map(LIVE, RANGE, Permissions::RW).unwrap();
    let mut registry = Registry::default();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let space = view.mm().execution_state::<SharedSpace>().unwrap();
    view.write_array(LIVE, 17u64.to_le_bytes()).unwrap();
    let generation = space.tables.tlb_generation();
    let cancels = super::super::profile::test_calls("cancel");
    memory
        .edit_anonymous_live(LIVE, PAGE as u64, AnonymousEdit::Discard)
        .unwrap()
        .unwrap();
    view.refresh_mappings();
    assert_eq!(view.read_array::<8>(LIVE).unwrap(), [0; 8]);
    memory
        .edit_anonymous_live(LIVE, PAGE as u64, AnonymousEdit::Unmap)
        .unwrap()
        .unwrap();
    view.refresh_mappings();
    assert_eq!(view.read_array::<8>(LIVE), Err(MemoryError::Unmapped(LIVE)));
    assert_eq!(space.tables.tlb_generation(), generation);
    assert_eq!(super::super::profile::test_calls("cancel"), cancels);
    assert_eq!(registry.metrics.full_rebuilds, 1);
}

#[test]
fn live_discard_splits_large_ptes_and_inactive_cpus_flush_before_reentry() {
    use trames_memory::parallel::AnonymousEdit;
    const LIVE: u64 = 0x2_0000_0000;
    // Load into RBX and return the original getpid syscall.
    let mut memory = Memory::new(trames_memory::ADDRESS_LIMIT as usize);
    memory.map(CODE, PAGE as u64, Permissions::RW).unwrap();
    memory
        .write(CODE, &[0x48, 0x8b, 0x1f, 0xb8, 39, 0, 0, 0, 0x0f, 0x05])
        .unwrap();
    memory.protect(CODE, PAGE as u64, Permissions::RX).unwrap();
    memory.map(LIVE, RANGE, Permissions::RW).unwrap();
    memory.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut executor = Executor::new().unwrap();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = LIVE;
    assert!(matches!(
        executor.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert!(executor.is_user_2m(LIVE));
    let cancels = super::super::profile::test_calls("cancel");
    for round in 1..=32u64 {
        view.write_array(LIVE, round.to_le_bytes()).unwrap();
        state.regs.rip = CODE;
        assert!(matches!(
            executor.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        assert_eq!(state.regs.rbx, round);
        // Alternate the Firefox 4 KiB and 64 KiB anonymous discard sizes.
        let len = if round & 1 == 0 {
            64 * 1024
        } else {
            PAGE as u64
        };
        memory
            .edit_anonymous_live(LIVE, len, AnonymousEdit::Discard)
            .unwrap()
            .unwrap();
        state.regs.rip = CODE;
        assert!(matches!(
            executor.run(&mut state, &mut view, Duration::from_secs(1)),
            Outcome::Syscall { .. }
        ));
        assert_eq!(state.regs.rbx, 0);
    }
    assert_eq!(
        super::super::profile::test_calls("cancel"),
        cancels,
        "inactive VP only latches a reentry flush"
    );
    assert_eq!(registry.metrics.full_rebuilds, 1);
    assert_eq!(executor.space().tables.retired_count(), 0);
}

#[test]
fn twenty_native_readers_fault_after_completed_unmap_and_atomic_notification() {
    use trames_memory::{parallel::AnonymousEdit, AtomicOp};
    const LIVE: u64 = 0x2_0000_0000;
    // Cache the old translation, publish readiness, wait for the host's atomic
    // flag, then load the revoked VA. The final load must never reach getpid.
    let mut memory = memory(&[
        0x48, 0x8b, 0x1f, 0xf0, 0xff, 0x46, 8, 0x83, 0x3e, 0, 0x74, 0xfb, 0x48, 0x8b, 0x1f, 0xb8,
        39, 0, 0, 0, 0x0f, 0x05,
    ]);
    memory.map(LIVE, RANGE, Permissions::RW).unwrap();
    let mut registry = Registry::default();
    let mut view = memory.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let space = view.mm().execution_state::<SharedSpace>().unwrap();
    // Allocate the controller's private monitor before freeing the old data
    // slot, so subsequent pressure exercises data reuse while all readers live.
    let mut controller = Executor::new().unwrap();
    controller.synchronize(&view).unwrap();
    std::thread::scope(|scope| {
        let mut readers = Vec::new();
        for _ in 0..20 {
            let mut view = view.clone();
            readers.push(scope.spawn(move || {
                let mut executor = Executor::new().unwrap();
                let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
                state.regs.rdi = LIVE;
                state.regs.rsi = DATA;
                let deadline = Instant::now() + Duration::from_secs(15);
                loop {
                    assert!(Instant::now() < deadline, "native reader did not finish");
                    match executor.run(&mut state, &mut view, Duration::from_secs(1)) {
                        Outcome::Yield { .. } => {}
                        outcome => {
                            assert!(
                                matches!(
                                    outcome,
                                    Outcome::Fault(Fault::Memory {
                                        error: MemoryError::Unmapped(LIVE),
                                        ..
                                    })
                                ),
                                "{outcome:?}"
                            );
                            assert_eq!(state.regs.rip, CODE + 12);
                            break;
                        }
                    }
                }
            }));
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while view.atomic_op(DATA + 8, 4, AtomicOp::Add(0)).unwrap() != 20 {
            assert!(
                Instant::now() < deadline,
                "twenty readers did not cache the old mapping"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        controller.synchronize(&view).unwrap();
        let (old_gpa, old_owner) = {
            let binding = space.tables.binding(LIVE).unwrap();
            (
                binding.owner.physical_address(),
                Arc::downgrade(&binding.owner),
            )
        };
        memory
            .edit_anonymous_live(LIVE, RANGE, AnonymousEdit::Unmap)
            .unwrap()
            .unwrap();
        // Program order after successful munmap is the tested Linux guarantee.
        view.refresh_mappings();
        let deadline = Instant::now() + Duration::from_secs(2);
        while old_owner.upgrade().is_some() {
            assert!(
                Instant::now() < deadline,
                "old software scopes did not release the withdrawn page"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        // Keep all twenty guest readers spinning while the freed GPA becomes
        // a different VA containing the opposite magic. Warm arenas may have
        // earlier unused slots, so bounded pressure searches at most two arenas.
        const OTHER: u64 = LIVE + RANGE;
        const MAGIC: u64 = 0xa5a5_a5a5_5a5a_5a5a;
        memory
            .map_anonymous_live(OTHER, 1024 * PAGE as u64)
            .unwrap();
        let mut reused = None;
        for i in 0..1024u64 {
            let at = OTHER + i * PAGE as u64;
            view.write_array(at, MAGIC.to_le_bytes()).unwrap();
            controller
                .map_page(&mut view, at, Access::Write, CODE)
                .unwrap();
            if space.tables.binding(at).unwrap().owner.physical_address() == old_gpa {
                reused = Some(at);
                break;
            }
        }
        let reused = reused.expect("warm data pool did not reuse the old GPA within two arenas");
        assert_eq!(view.read_array::<8>(reused).unwrap(), MAGIC.to_le_bytes());
        view.atomic_op(DATA, 4, AtomicOp::Swap(1)).unwrap();
        for reader in readers {
            reader.join().unwrap();
        }
        assert_eq!(view.read_array::<8>(reused).unwrap(), MAGIC.to_le_bytes());
    });
    assert!(space.tables.binding(LIVE).is_none());
    assert_eq!(space.tables.retired_count(), 0);
}

#[test]
fn shared_window_neighbor_runs_during_a_single_page_host_borrow() {
    let mut m = memory(&[0x48, 0x8b, 0x1f, 0xb8, 39, 0, 0, 0, 0x0f, 0x05]);
    let file = trames_shared::SharedFile::anonymous().unwrap();
    file.set_len(65536).unwrap();
    let base =
        unsafe { trames_memory::SharedMapping::from_shared_file(file.map(0, 65536).unwrap()) };
    unsafe {
        base.pointer().cast::<u64>().write(7);
        base.pointer().add(PAGE).cast::<u64>().write(11);
    }
    let next = DATA + PAGE as u64;
    m.map(next, PAGE as u64, Permissions::RW).unwrap();
    m.import_mapping(DATA, (2 * PAGE) as u64, base).unwrap();
    m.prepare_hardware().unwrap();
    let mut registry = Registry::default();
    registry.use_hardware();
    let mut view = m.hardware_view(&mut registry).unwrap();
    view.enable_hardware();
    let mut e = Executor::new().unwrap();
    let mut state = X86_64UserState::for_exec(CODE, 0x7fff_ffff_e000);
    state.regs.rdi = DATA;
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.regs.rbx, 7);
    let first = e.pages()[&DATA].owner.upgrade().unwrap();
    first.begin_host_access();
    state.regs.rip = CODE;
    state.regs.rdi = next;
    let result = e.run(&mut state, &mut view, Duration::from_secs(1));
    first.end_host_access();
    assert!(matches!(result, Outcome::Syscall { .. }), "{result:?}");
    assert_eq!(state.regs.rbx, 11);
    let second = e.pages()[&next].owner.upgrade().unwrap();
    assert_eq!(
        second.physical_address(),
        first.physical_address() + PAGE as u64
    );
    assert!(!e.pages().contains_key(&(next + PAGE as u64)));
    state.regs.rip = CODE;
    state.regs.rdi = DATA;
    assert!(matches!(
        e.run(&mut state, &mut view, Duration::from_secs(1)),
        Outcome::Syscall { .. }
    ));
    assert_eq!(state.regs.rbx, 7);
}
