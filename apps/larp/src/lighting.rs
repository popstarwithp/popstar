//! The lighting phase recorded by three recording threads at once.
//!
//! The lighting phase (`phase 1`, `title+0x15b4aa0` -> body `0x15b4ab0`) is
//! the longest of a frame's render phases (~22 ms of recording in the open
//! world) and the frame's critical path. Its body is a run of passes, each
//! begun by a marker call (`title+0x369a50`, ids `0x3e..0x53`). It is cut at
//! two places where no render target is held and no branch crosses:
//!
//! - Part A, `0x3e..0x48`: the title's own phase; at marker `0x49` it jumps
//!   to the body's epilog.
//! - Part B, `0x49..0x4b`: a phase of ours queued right after the lighting
//!   phase, so the title gives it the next command list and its lists are
//!   submitted after Part A's. It runs the prolog, binds the per-thread
//!   lighting globals that Part A would have bound (no draws), and enters at
//!   marker `0x49`. Before `49b` (which reads the history Part A writes) it
//!   waits for Part A to pass marker `0x47`; at `0x15b63b4` it jumps to the
//!   epilog.
//! - Part C, `0x4e..0x53`: a second phase of ours, queued after Part B; it
//!   enters at `0x15b63ab` (`LockRT(1)`, then markers `0x4e..0x53`).
//!
//! Each part records into its own list and the lists are submitted in the
//! title's order (A, B, C), so the GPU runs the passes in their order; the
//! title's own texture tracking resolves the barriers between the lists.
//! The parts run at `THREAD_PRIORITY_TIME_CRITICAL` while they record.
//!
//! Byte-verified call sites of build b99f876b. Ported from LarpCeption
//! (larpalpatin/LarpCeption), REA work in `apps/larp/src/subrender.rs`,
//! with its fix of the stochastic reflections' per-thread state (fd510ef).

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

use crate::phases::{ARG, DEP_SEM, FN, ID, LIGHTING, Phase, THIS, field};

/// The body of the lighting phase.
const BODY: usize = 0x015B_4AB0;
/// The body's epilog.
const EPILOG: usize = 0x015B_6D84;
/// Marker `0x49`, where Part B enters.
const ENTER_B: usize = 0x015B_5C3C;
/// `LockRT(1)` before marker `0x4e`, where Part C enters.
const ENTER_C: usize = 0x015B_63AB;
/// The marker call.
const MARKER: usize = 0x0036_9A50;
/// `LockRT(1)`'s callee at `0x15b63b4`.
const LOCK_RT: usize = 0x052D_22E0;
/// The callee of `49b`.
const AT_49B_CALLEE: usize = 0x0329_8510;
/// `subrender_exec_task`, called from the recording threads' loop.
const EXEC_TASK: usize = 0x43C_4370;
/// The title's return of a phase object to its pool, and its end.
const FREE_PHASE: (usize, usize) = (0x04EA_5B20, 0x04EA_5B74);

/// `(site, the call there)` of every call replaced.
const AT_3F: (usize, [u8; 5]) = (0x015B_4B71, [0xE8, 0xDA, 0x4E, 0xDB, 0xFE]);
const AT_47: (usize, [u8; 5]) = (0x015B_58AE, [0xE8, 0x9D, 0x41, 0xDB, 0xFE]);

const AT_49: (usize, [u8; 5]) = (0x015B_5C66, [0xE8, 0xE5, 0x3D, 0xDB, 0xFE]);
const AT_49B: (usize, [u8; 5]) = (0x015B_6207, [0xE8, 0x04, 0x23, 0xCE, 0x01]);
const AT_4E: (usize, [u8; 5]) = (0x015B_644A, [0xE8, 0x01, 0x36, 0xDB, 0xFE]);
const AT_63B4: (usize, [u8; 5]) = (0x015B_63B4, [0xE8, 0x27, 0xBF, 0xD1, 0x03]);
const EXEC_SITE: (usize, [u8; 5]) = (0x43C_430F, [0xE8, 0x5C, 0x00, 0x00, 0x00]);

/// The weights of the three parts for the order of `crate::phases`.
const WEIGHT_A: u16 = 125;
const WEIGHT_B: u16 = 115;
const WEIGHT_C: u16 = 75;

static INSTALLED: AtomicBool = AtomicBool::new(false);
static ACTIVE_THIS_FRAME: AtomicBool = AtomicBool::new(false);
static TLS_INDEX: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static LARP_LIGHT_MARKER: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static LARP_LIGHT_LOCK_RT: AtomicUsize = AtomicUsize::new(0);

static mut PART_B: Phase = Phase { dep_sem: 0, fn_ptr: 0, this_ptr: 0, arg_u32: 0, phase_id: 1, _pad: [0; 4] };
static mut PART_C: Phase = Phase { dep_sem: 0, fn_ptr: 0, this_ptr: 0, arg_u32: 0, phase_id: 1, _pad: [0; 4] };

fn part_b() -> usize {
    (&raw const PART_B) as usize
}
fn part_c() -> usize {
    (&raw const PART_C) as usize
}

/// What a recording thread is doing of the lighting phase.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    None,
    A,
    B,
    C,
    /// The lighting phase whole (a frame it was not split in).
    Whole,
}

thread_local! {
    static ROLE: Cell<Role> = const { Cell::new(Role::None) };
    static EPOCH: Cell<u64> = const { Cell::new(0) };
}

/// What Part A has passed this frame, for Part B's waits.
struct Sync {
    epoch: u64,
    reached_47: bool,
    a_done: bool,
}
static SYNC: (Mutex<Sync>, Condvar) = (Mutex::new(Sync { epoch: 0, reached_47: true, a_done: true }), Condvar::new());
static SYNC_EPOCH: AtomicU64 = AtomicU64::new(0);
static REACHED_47_FAST: AtomicBool = AtomicBool::new(true);
static A_DONE_FAST: AtomicBool = AtomicBool::new(true);

fn sync_reset() {
    let mut g = SYNC.0.lock().unwrap_or_else(|e| e.into_inner());
    g.epoch = g.epoch.wrapping_add(1);
    g.reached_47 = false;
    g.a_done = false;
    SYNC_EPOCH.store(g.epoch, Ordering::Release);
    REACHED_47_FAST.store(false, Ordering::Release);
    A_DONE_FAST.store(false, Ordering::Release);
}

fn signal(a_done: bool) {
    let had_47 = REACHED_47_FAST.swap(true, Ordering::AcqRel);
    let had_done = !a_done || A_DONE_FAST.swap(true, Ordering::AcqRel);
    if had_47 && had_done {
        return;
    }
    let mut g = SYNC.0.lock().unwrap_or_else(|e| e.into_inner());
    g.reached_47 = true;
    g.a_done |= a_done;
    SYNC.1.notify_all();
}

/// Waits for Part A to pass marker `0x47` (`a_done` false) or to end; a
/// wait of an older frame's epoch never blocks.
fn wait(a_done: bool) {
    let fast = if a_done { &A_DONE_FAST } else { &REACHED_47_FAST };
    if fast.load(Ordering::Acquire) {
        return;
    }
    let mine = EPOCH.with(Cell::get);
    let mut g = SYNC.0.lock().unwrap_or_else(|e| e.into_inner());
    while g.epoch == mine && !(if a_done { g.a_done } else { g.reached_47 }) {
        g = SYNC.1.wait(g).unwrap_or_else(|e| e.into_inner());
    }
}

fn base() -> usize {
    crate::phases::BASE.load(Ordering::Relaxed)
}

/// The weight of a queued phase that is one of the parts, for the order.
pub(crate) fn weight_of(phase: usize, fn_ptr: usize, base: usize) -> Option<u16> {
    if !ACTIVE_THIS_FRAME.load(Ordering::Acquire) {
        return None;
    }
    if phase == part_b() {
        Some(WEIGHT_B)
    } else if phase == part_c() {
        Some(WEIGHT_C)
    } else if fn_ptr.wrapping_sub(base) == LIGHTING {
        Some(WEIGHT_A)
    } else {
        None
    }
}

/// How many of the heaviest phases go first: the three parts take two
/// more places.
pub(crate) fn top() -> usize {
    if INSTALLED.load(Ordering::Acquire) { crate::phases::TOP + 2 } else { crate::phases::TOP }
}

/// Where in a ring of `len` the phases after the one at queue position `at`
/// go when `add` are put after it: `(from, to)` slots, the last first, for
/// `count` queued from `read + 1`.
fn shifts(read: usize, count: usize, at: usize, add: usize, len: usize) -> Vec<(usize, usize)> {
    (at + 1..count).rev().map(|j| ((read + 1 + j) % len, (read + 1 + j + add) % len)).collect()
}

/// Before `frame_run_render_phases(list)` runs: puts Part B and C right
/// after the lighting phase in its ring.
pub(crate) fn before_frame(list: usize) {
    let base = base();
    let split = INSTALLED.load(Ordering::Acquire) && list != 0 && base != 0 && unsafe { inject(list, base) };
    ACTIVE_THIS_FRAME.store(split, Ordering::Release);
}

pub(crate) fn after_frame() {
    ACTIVE_THIS_FRAME.store(false, Ordering::Release);
}

/// # Safety
/// `list` is the title's phase list, on its render thread, before any of
/// it is popped.
unsafe fn inject(list: usize, base: usize) -> bool {
    const LEN: usize = 128;
    const ADD: usize = 2;
    // SAFETY: the list's ring, indices, count and flags as the build lays
    // them out; nothing of it is popped yet.
    unsafe {
        let entries = (list + 0x50) as *mut usize;
        let write_ptr = (list + 0x450) as *mut u32;
        let read = *((list + 0x454) as *const u32) as usize;
        let count_ptr = (list + 0x458) as *mut u32;
        let write = write_ptr.read() as usize;
        let count = count_ptr.read() as usize;
        if count < 4 || count + ADD > 121 || (read + count) % LEN != write % LEN {
            return false;
        }
        let flags = *((list + 0x530) as *const usize);
        if flags == 0 || *((flags + 4) as *const u32) == 0x8000_0000 {
            return false;
        }
        let at = (0..count).find(|&j| {
            let phase = entries.add((read + 1 + j) % LEN).read();
            if phase == 0 || phase == part_b() || phase == part_c() {
                return false;
            }
            field::<usize>(phase, DEP_SEM) == 0 && field::<usize>(phase, FN) == base + LIGHTING && field::<u32>(phase, ID) == 1
        });
        let Some(at) = at else { return false };
        let source = entries.add((read + 1 + at) % LEN).read();
        let (this, arg) = (field::<usize>(source, THIS), field::<u32>(source, ARG));
        for (part, entry) in [(&raw mut PART_B, part_b_entry as *const () as usize), (&raw mut PART_C, part_c_entry as *const () as usize)] {
            (*part).dep_sem = 0;
            (*part).fn_ptr = entry;
            (*part).this_ptr = this;
            (*part).arg_u32 = arg;
            (*part).phase_id = 1;
        }
        for (from, to) in shifts(read, count, at, ADD, LEN) {
            entries.add(to).write(entries.add(from).read());
        }
        entries.add((read + 1 + at + 1) % LEN).write(part_b());
        entries.add((read + 1 + at + 2) % LEN).write(part_c());
        write_ptr.write(((write + ADD) % LEN) as u32);
        count_ptr.write((count + ADD) as u32);
    }
    sync_reset();
    true
}

/// Part B's and C's phase functions: the body itself, so the prolog runs
/// on their thread; at `0x3f` the role sends each to its entry. Two
/// functions (with distinct counters, so the linker does not fold them).
#[inline(never)]
extern "system" fn part_b_entry(this: usize, arg: u32) -> u64 {
    static CALLS: AtomicU64 = AtomicU64::new(0);
    CALLS.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the lighting phase's body of the known build.
    let body: extern "system" fn(usize, u32) -> u64 = unsafe { std::mem::transmute(base() + BODY) };
    body(this, arg)
}
#[inline(never)]
extern "system" fn part_c_entry(this: usize, arg: u32) -> u64 {
    static CALLS: AtomicU64 = AtomicU64::new(0);
    CALLS.fetch_add(2, Ordering::Relaxed);
    // SAFETY: as in `part_b_entry`.
    let body: extern "system" fn(usize, u32) -> u64 = unsafe { std::mem::transmute(base() + BODY) };
    body(this, arg)
}

static ORIGINAL_FREE: AtomicUsize = AtomicUsize::new(0);

/// The title's return of a finished phase to its pool: the parts are ours
/// and never enter it (the thread's current-phase word is still cleared).
extern "system" fn free_phase(manager: usize, phase: usize) -> u64 {
    if phase == part_b() || phase == part_c() {
        // SAFETY: what the original does first (`mov [tls + 0x10e8], 0`).
        unsafe { *((tls_block() + 0x10E8) as *mut usize) = 0 };
        return 0;
    }
    // SAFETY: the function's moved start the detour stored.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { std::mem::transmute(ORIGINAL_FREE.load(Ordering::Acquire)) };
    original(manager, phase)
}

/// The title's TLS block of this thread.
fn tls_block() -> usize {
    let index = TLS_INDEX.load(Ordering::Relaxed);
    let table: *const usize;
    // SAFETY: the TEB's TLS slot table (`gs:[0x58]`); the title's index is set.
    unsafe {
        std::arch::asm!("mov {}, gs:[0x58]", out(reg) table, options(nostack, readonly, preserves_flags));
        *table.add(index)
    }
}

/// Binds a static constant buffer of the build at `cbv` under the global
/// id at `id`, in `gctx`, as `0x3574440` does.
///
/// # Safety
/// `gctx` is this thread's graphics context.
unsafe fn bind_static_cbv(base: usize, gctx: usize, id: usize, cbv: usize) {
    // SAFETY: by the contract and the build's layout of `gctx`.
    unsafe {
        let id = *((base + id) as *const u16) as u32;
        if id == 0 {
            return;
        }
        let slot = (id >> 2) as usize;
        let cbv = (base + cbv) as u64;
        let cell = (gctx + 0x5540 + slot * 8) as *mut u64;
        if cell.read() != cbv {
            cell.write(cbv);
            let dirty = (gctx + 0x20) as *mut u64;
            dirty.write(dirty.read() | (0x1000u64 << (id & 3)));
            let notify: extern "system" fn(usize, u32, u32) = std::mem::transmute(base + 0x04DA_8E20);
            notify(gctx, id, 0);
            *((gctx + 0x70C0 + slot * 2) as *mut u16) = 0;
        }
    }
}

/// At marker `0x3f` (`0x15b4b71`): Part B or C binds what Part A would have
/// bound for it, per thread and without draws, and is sent to its entry.
extern "C" fn on_3f() -> usize {
    let role = ROLE.with(Cell::get);
    if role != Role::B && role != Role::C {
        return 0;
    }
    let base = base();
    // SAFETY: a recording thread past the body's prolog: its TLS and
    // graphics context are set; the binders are per-thread and draw nothing.
    unsafe {
        let tls = tls_block();
        let gctx = *((tls + 0x12A8) as *const usize);
        // The depth copy is Part A's, on the GPU before B and C.
        *((tls + 0x973) as *mut u8) = 1;
        *((tls + 0x974) as *mut u32) = 0;
        // The stochastic reflections' state Part A sets and B and C read.
        *((tls + 0x9A0) as *mut u32) = 0;
        *((tls + 0x9A4) as *mut u8) = 1;
        *((tls + 0x9A5) as *mut u8) = 0;
        let bind_gbuffers: extern "system" fn(usize) = std::mem::transmute(base + 0x050D_0D10);
        let bind_depth: extern "system" fn() = std::mem::transmute(base + 0x050C_CB70);
        let bind_cbv_1: extern "system" fn() = std::mem::transmute(base + 0x001D_9C50);
        let bind_cbv_2: extern "system" fn() = std::mem::transmute(base + 0x001D_9CF0);
        let bind_gi: extern "system" fn() = std::mem::transmute(base + 0x0357_4440);
        if gctx != 0 {
            bind_gbuffers(gctx);
            bind_static_cbv(base, gctx, 0x0876_A790, 0x0876_A750);
            bind_static_cbv(base, gctx, 0x0876_F2E0, 0x0876_F2A0);
        }
        bind_depth();
        bind_cbv_1();
        bind_cbv_2();
        bind_gi();
    }
    base + if role == Role::C { ENTER_C } else { ENTER_B }
}

/// At marker `0x49` (`0x15b5c66`): Part A is done and goes to the epilog.
extern "C" fn on_49() -> usize {
    if ROLE.with(Cell::get) != Role::A {
        return 0;
    }
    signal(true);
    base() + EPILOG
}

/// At `0x15b63b4`, before `LockRT(1)`: Part B is done and goes to the epilog.
extern "C" fn on_63b4() -> usize {
    if ROLE.with(Cell::get) != Role::B {
        return 0;
    }
    base() + EPILOG
}

fn marker() -> extern "system" fn(usize, u32) -> u64 {
    // SAFETY: the marker call of the known build.
    unsafe { std::mem::transmute(LARP_LIGHT_MARKER.load(Ordering::Relaxed)) }
}

/// Marker `0x47`: Part A is done with `0x46`, which writes the history
/// Part B reads at `49b`.
extern "system" fn at_47(ctx: usize, id: u32) -> u64 {
    if ROLE.with(Cell::get) == Role::A {
        signal(false);
    }
    marker()(ctx, id)
}

/// `49b`: Part B waits for Part A to reach `0x47` before the history it reads.
extern "system" fn at_49b(a: usize, b: usize, c: usize, d: usize) -> u64 {
    if ROLE.with(Cell::get) == Role::B {
        wait(false);
    }
    // SAFETY: the original callee of the known build.
    let f: extern "system" fn(usize, usize, usize, usize) -> u64 = unsafe { std::mem::transmute(base() + AT_49B_CALLEE) };
    f(a, b, c, d)
}

/// Marker `0x4e`: reached by Part C (Part B leaves at `0x15b63b4`).
extern "system" fn at_4e(ctx: usize, id: u32) -> u64 {
    marker()(ctx, id)
}

unsafe extern "C" {
    fn larp_light_at_3f();
    fn larp_light_at_49();
    fn larp_light_at_63b4();
}

// Each replaces a `call`: the decision is asked with the call's arguments
// kept; 0 makes the call as it was, anything else drops the call's return
// address and jumps there (for `0x3f` with `rdi = rbx`, as the body has it
// at marker `0x49`).
std::arch::global_asm!(
    "
    .globl larp_light_at_3f
larp_light_at_3f:
    push rcx
    push rdx
    sub rsp, 0x28
    call {on_3f}
    add rsp, 0x28
    pop rdx
    pop rcx
    test rax, rax
    jnz 1f
    mov rax, [rip + {marker}]
    jmp rax
1:
    add rsp, 8
    mov rdi, rbx
    jmp rax

    .globl larp_light_at_49
larp_light_at_49:
    push rcx
    push rdx
    sub rsp, 0x28
    call {on_49}
    add rsp, 0x28
    pop rdx
    pop rcx
    test rax, rax
    jnz 1f
    mov rax, [rip + {marker}]
    jmp rax
1:
    add rsp, 8
    jmp rax

    .globl larp_light_at_63b4
larp_light_at_63b4:
    push rcx
    push rdx
    sub rsp, 0x28
    call {on_63b4}
    add rsp, 0x28
    pop rdx
    pop rcx
    test rax, rax
    jnz 1f
    mov rax, [rip + {lock_rt}]
    jmp rax
1:
    add rsp, 8
    jmp rax
    ",
    on_3f = sym on_3f,
    on_49 = sym on_49,
    on_63b4 = sym on_63b4,
    marker = sym LARP_LIGHT_MARKER,
    lock_rt = sym LARP_LIGHT_LOCK_RT,
);

/// In place of the recording loop's `subrender_exec_task(task, ...)`: a
/// lighting part runs with its role set and at time-critical priority; Part
/// A always signals its end, so Part B never waits past it.
extern "system" fn exec_task(task: usize, gctx: usize, async_ctx: usize) -> u64 {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
    let base = base();
    let role = if task == 0 {
        Role::None
    } else {
        // SAFETY: a live task record; `[task]` is its phase object.
        let phase = unsafe { (task as *const usize).read() };
        if phase == 0 {
            Role::None
        } else if phase == part_b() {
            Role::B
        } else if phase == part_c() {
            Role::C
        } else if unsafe { field::<usize>(phase, FN) }.wrapping_sub(base) == LIGHTING {
            if ACTIVE_THIS_FRAME.load(Ordering::Acquire) { Role::A } else { Role::Whole }
        } else {
            Role::None
        }
    };
    // SAFETY: `subrender_exec_task` of the known build.
    let exec: extern "system" fn(usize, usize, usize) -> u64 = unsafe { std::mem::transmute(base + EXEC_TASK) };
    if role == Role::None {
        return exec(task, gctx, async_ctx);
    }
    // SAFETY: this thread's pseudo-handle. Part C, off the critical path,
    // keeps its priority.
    let restore = (role != Role::C).then(|| unsafe {
        let me = GetCurrentThread();
        let old = GetThreadPriority(me);
        (old != i32::MAX && old != THREAD_PRIORITY_TIME_CRITICAL && SetThreadPriority(me, THREAD_PRIORITY_TIME_CRITICAL) != 0).then_some(old)
    })
    .flatten();
    ROLE.with(|r| r.set(role));
    EPOCH.with(|e| e.set(SYNC_EPOCH.load(Ordering::Acquire)));
    let res = exec(task, gctx, async_ctx);
    if role == Role::A {
        signal(true);
    }
    ROLE.with(|r| r.set(Role::None));
    if let Some(old) = restore {
        // SAFETY: as above.
        unsafe { SetThreadPriority(GetCurrentThread(), old) };
    }
    res
}

/// Places the split's hooks (after `crate::phases::install`); with any of
/// them refused the lighting phase stays whole.
pub(crate) fn install(base: usize) {
    if base == 0 || crate::phases::BASE.load(Ordering::Acquire) != base {
        return;
    }
    let Some(index) = larp_loader::title_tls_index() else {
        tracing::warn!("lighting split: the title's TLS index is not known; the phase stays whole");
        return;
    };
    TLS_INDEX.store(index as usize, Ordering::Release);
    LARP_LIGHT_MARKER.store(base + MARKER, Ordering::Release);
    LARP_LIGHT_LOCK_RT.store(base + LOCK_RT, Ordering::Release);
    let site = |(rva, old): (usize, [u8; 5]), hook: usize| -> Result<(), String> {
        // SAFETY: an exact `call rel32` of the known build, compared first;
        // no title thread runs yet.
        unsafe { larp_loader::call_site(base + rva, &old, hook) }.map_err(|e| format!("title+{rva:#x}: {e}"))
    };
    let placed = (|| -> Result<(), String> {
        // SAFETY: the function's start and end in the known build; no title thread runs yet.
        unsafe { larp_loader::detour_found(base + FREE_PHASE.0, base + FREE_PHASE.1, free_phase as *const () as usize, &ORIGINAL_FREE) }
            .map_err(|e| format!("the phase pool's return: {e}"))?;
        site(EXEC_SITE, exec_task as *const () as usize)?;
        site(AT_3F, larp_light_at_3f as *const () as usize)?;
        site(AT_47, at_47 as *const () as usize)?;

        site(AT_49, larp_light_at_49 as *const () as usize)?;
        site(AT_49B, at_49b as *const () as usize)?;
        site(AT_4E, at_4e as *const () as usize)?;
        site(AT_63B4, larp_light_at_63b4 as *const () as usize)
    })();
    match placed {
        Ok(()) => {
            INSTALLED.store(true, Ordering::Release);
            tracing::info!("lighting split: on, three parts (0x3e..0x48, 0x49..0x4b, 0x4e..0x53)");
        }
        // The hooks placed before the refusal pass through: no role is set
        // while nothing is split.
        Err(e) => tracing::warn!("lighting split: {e}; the phase stays whole"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifts_move_the_tail_back_to_front() {
        // Ring of 8, read at 2: queue positions 0..4 are slots 3..7.
        assert_eq!(shifts(2, 5, 1, 2, 8), vec![(7, 1), (6, 0), (5, 7)]);
    }

    #[test]
    fn shifts_after_the_last_is_nothing() {
        assert!(shifts(0, 4, 3, 2, 128).is_empty());
    }

    #[test]
    fn shifting_then_placing_keeps_every_phase() {
        let (len, read, count, at, add) = (8usize, 5usize, 5usize, 2usize, 2usize);
        let mut ring: Vec<usize> = vec![0; len];
        for j in 0..count {
            ring[(read + 1 + j) % len] = 10 + j;
        }
        for (from, to) in shifts(read, count, at, add, len) {
            ring[to] = ring[from];
        }
        ring[(read + 1 + at + 1) % len] = 98;
        ring[(read + 1 + at + 2) % len] = 99;
        let queued: Vec<usize> = (0..count + add).map(|j| ring[(read + 1 + j) % len]).collect();
        assert_eq!(queued, vec![10, 11, 12, 98, 99, 13, 14]);
    }

    #[test]
    fn parts_go_first_in_their_order() {
        // A whole frame's weights with the three parts among them.
        let w = [5, WEIGHT_A, WEIGHT_B, WEIGHT_C, 135, 120, 100, 70, 0];
        let o = crate::phases::order(&w, crate::phases::TOP + 2);
        let pos = |i| o.iter().position(|&x| x == i).unwrap();
        assert!(pos(1) < pos(2) && pos(2) < pos(3));
    }
}
