//! Wakes the title's job workers when its main thread waits on a task graph.
//!
//! When the main thread enters a task-graph join (`TaskGraph_WaitAndReset`,
//! `title+0x5098940`) whose graph is not done, work may sit queued in the job
//! pools while their workers sleep, until Windows schedules a worker that was
//! signalled earlier. Here, at the join's entry, the workers of pools 0 and 1
//! are woken for the work queued in them (as many as are needed, never more
//! than the pool has), and pool 0's excess goes to the pool it is linked to,
//! through the title's own `Job_PoolWakeWorkers`. Joins made by job workers
//! are not touched: the main thread is learned at its world join
//! (`World_JoinGraphUpdate`, return `title+0x67b779`).
//!
//! Every function whose layout is relied on is compared byte for byte before
//! the hook is placed. Ported from LarpCeption (larpalpatin/LarpCeption,
//! `crates/larp-hle/src/joinwake.rs`, itself from the Gimzzy fork).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};

use larp_loader::callhook::{self, Regs};

const KNOWN_BLAKE3: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

const WAIT_RESET: usize = 0x0509_8940;
const WAIT_RESET_PROLOGUE: [u8; 5] = [0x56, 0x48, 0x83, 0xec, 0x20];


const CREATE_POOL: usize = 0x0582_cab0;
const CREATE_POOL_BYTES: [u8; 21] =
    [0x89, 0xc8, 0x49, 0x89, 0xd0, 0x89, 0xca, 0x48, 0x8d, 0x0d, 0x42, 0x32, 0x99, 0x01, 0x48, 0xc1, 0xe0, 0x06, 0x48, 0x01, 0xc1];
const POOL_POP: usize = 0x04d9_d9f0;
const POOL_POP_BYTES: [u8; 33] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x63, 0x79, 0x18, 0x48, 0x85, 0xff, 0x78, 0x44, 0x48, 0x69, 0xdf, 0x08, 0x60, 0x00,
    0x00, 0x48, 0x89, 0xce, 0x48, 0xff, 0xc7, 0x48, 0x8b, 0x4e, 0x08,
];
const QUEUE_EMPTY: usize = 0x04d9_da50;
const QUEUE_EMPTY_BYTES: [u8; 11] = [0x8b, 0x01, 0x8b, 0x49, 0x04, 0x39, 0xc8, 0x0f, 0x94, 0xc0, 0xc3];
const QUEUE_POP: usize = 0x04d9_da60;
const QUEUE_POP_BYTES: [u8; 15] = [0x8b, 0x41, 0x04, 0x41, 0x89, 0xc0, 0x89, 0xc2, 0x41, 0x81, 0xe0, 0xff, 0x07, 0x00, 0x00];
const SIGNAL_PENDING: usize = 0x04da_4200;
const SIGNAL_BYTES: [u8; 60] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x89, 0xd6, 0x48, 0x89, 0xcf, 0x83, 0xc6, 0x0f, 0xc1, 0xee,
    0x04, 0x89, 0xf2, 0xe8, 0x28, 0x00, 0x00, 0x00, 0x2b, 0x77, 0x14, 0x85, 0xf6, 0x7e, 0x09, 0x48,
    0x8b, 0x4f, 0x28, 0x48, 0x85, 0xc9, 0x75, 0x07, 0x48, 0x83, 0xc4, 0x28, 0x5f, 0x5e, 0xc3, 0x89,
    0xf2, 0x48, 0x83, 0xc4, 0x28, 0x5f, 0x5e, 0xe9, 0x04, 0x00, 0x00, 0x00,
];
const WAKE_WORKERS: usize = 0x04da_4240;
const WAKE_BYTES: [u8; 150] = [
    0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x20, 0x8b, 0x71, 0x14, 0x48, 0x85, 0xf6,
    0x74, 0x79, 0x48, 0x8b, 0x01, 0x39, 0xf2, 0x49, 0x89, 0xf0, 0x0f, 0x4d, 0xd6, 0x49, 0xc1, 0xe0,
    0x06, 0x45, 0x31, 0xc9, 0x66, 0x66, 0x66, 0x2e, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x46, 0x8b, 0x54, 0x08, 0x10, 0x49, 0x83, 0xc1, 0x40, 0x44, 0x29, 0xd2, 0x4d, 0x39, 0xc8, 0x75,
    0xef, 0x85, 0xd2, 0x7e, 0x46, 0xbf, 0x01, 0x00, 0x00, 0x00, 0xbb, 0x10, 0x00, 0x00, 0x00, 0x48,
    0x8b, 0x01, 0x44, 0x8b, 0x04, 0x18, 0x45, 0x85, 0xc0, 0x75, 0x20, 0xc7, 0x04, 0x18, 0x01, 0x00,
    0x00, 0x00, 0xff, 0xca, 0x49, 0x89, 0xce, 0x48, 0x8b, 0x44, 0x18, 0x08, 0x89, 0xd5, 0x48, 0x89,
    0xc1, 0xe8, 0x7a, 0x16, 0x26, 0xfb, 0x4c, 0x89, 0xf1, 0x89, 0xea, 0x48, 0x39, 0xf7, 0x73, 0x0b,
    0x48, 0xff, 0xc7, 0x48, 0x83, 0xc3, 0x40, 0x85, 0xd2, 0x7f, 0xc4, 0x48, 0x83, 0xc4, 0x20, 0x5b,
    0x5d, 0x5f, 0x5e, 0x41, 0x5e, 0xc3,
];

/// The four pool objects (0x40 each).
const POOLS: usize = 0x071b_fd00;
const POOL_STRIDE: usize = 0x40;
/// The world join's return address: the main thread's.
const MAIN_JOIN_RET: u64 = 0x0067_b779;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static BASE: AtomicUsize = AtomicUsize::new(0);
static MAIN_TID: AtomicU32 = AtomicU32::new(0);

/// A pool's workers, how many of them are busy and how many jobs are queued.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct PoolState {
    n: u32,
    busy: u32,
    queued: u32,
}

fn pool_addr(i: usize) -> usize {
    BASE.load(Relaxed) + POOLS + i * POOL_STRIDE
}

/// Jobs queued over a pool's levels, from each queue's push and pop cursor
/// (a difference past the queue's size is a torn read and counts nothing).
fn queued_from(cursors: &[(u32, u32)]) -> u32 {
    cursors.iter().map(|&(push, pop)| push.wrapping_sub(pop)).filter(|&d| d <= 2048).sum()
}

fn state(i: usize) -> Option<PoolState> {
    if i > 3 {
        return None;
    }
    let p = pool_addr(i);
    // SAFETY: the pool objects are in the image's data (their users were
    // compared at install); their arrays are made at process start, and a
    // pool not made yet fails the checks below.
    unsafe {
        let workers = (p as *const usize).read_volatile();
        let queues = ((p + 8) as *const usize).read_volatile();
        let index = ((p + 0x10) as *const u32).read_volatile();
        let n = ((p + 0x14) as *const u32).read_volatile();
        let levels = ((p + 0x18) as *const i32).read_volatile();
        if workers == 0 || queues == 0 || index as usize != i || !(1..=64).contains(&n) || !(0..16).contains(&levels) {
            return None;
        }
        let busy = (0..n as usize).map(|k| ((workers + k * 0x40 + 0x10) as *const u32).read_volatile().min(1)).sum();
        let mut cursors = [(0u32, 0u32); 16];
        for (l, c) in cursors.iter_mut().enumerate().take(levels as usize + 1) {
            let q = queues + l * 0x6008;
            *c = ((q as *const u32).read_volatile(), ((q + 4) as *const u32).read_volatile());
        }
        Some(PoolState { n, busy, queued: queued_from(&cursors[..levels as usize + 1]) })
    }
}

/// The count of workers to ask a pool for: those busy plus one per queued
/// job, at most the pool's; `None` when that wakes nobody.
fn ask(p: PoolState) -> Option<u32> {
    let ask = (p.busy + p.queued).min(p.n);
    (ask > p.busy).then_some(ask)
}

/// The ask of the pool pool 0 spills to, for what pool 0 has queued beyond
/// its workers; `None` when that wakes nobody.
fn spill(p0: PoolState, to: PoolState) -> Option<u32> {
    let excess = (p0.busy + p0.queued).saturating_sub(p0.n);
    if excess == 0 {
        return None;
    }
    let ask = (to.busy + excess).min(to.n);
    (ask > to.busy).then_some(ask)
}

fn title_wake(pool: usize, ask: u32) {
    // SAFETY: `Job_PoolWakeWorkers`, compared at install; `pool` passed `state`.
    unsafe {
        let f: unsafe extern "C" fn(u64, u32) = std::mem::transmute(BASE.load(Relaxed) + WAKE_WORKERS);
        f(pool as u64, ask);
    }
}

unsafe extern "C" fn wait_entered(regs: *mut Regs) {
    if !ACTIVE.load(Relaxed) {
        return;
    }
    // SAFETY: `callhook`'s saved registers.
    let (graph, ret) = unsafe { ((*regs).rcx, (*regs).ret) };
    if graph == 0 {
        return;
    }
    // SAFETY: no preconditions.
    let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let main = MAIN_TID.load(Relaxed);
    if main == 0 {
        if ret.wrapping_sub(BASE.load(Relaxed) as u64) != MAIN_JOIN_RET {
            return;
        }
        MAIN_TID.store(tid, Relaxed);
    } else if main != tid {
        return;
    }
    // SAFETY: the title's task graph: its count and node count.
    let (count, nodes) = unsafe { (((graph + 0x48) as *const u32).read_unaligned(), ((graph + 0xb0) as *const u32).read_unaligned()) };
    if count == 0 || nodes == 0 {
        return;
    }
    let mut plan = [(0usize, 0u32); 3];
    let s = [state(0), state(1)];
    for (i, p) in s.iter().enumerate() {
        if let Some(a) = p.and_then(ask) {
            plan[i] = (pool_addr(i), a);
        }
    }
    if let Some(p0) = s[0] {
        // SAFETY: pool 0 passed `state`; its link word.
        let link = unsafe { ((pool_addr(0) + 0x28) as *const usize).read_volatile() };
        if let Some(k) = (1..4).find(|&k| link != 0 && pool_addr(k) == link)
            && let Some(a) = state(k).and_then(|q| spill(p0, q))
        {
            if k == 1 && plan[1].0 != 0 {
                plan[1].1 = plan[1].1.max(a);
            } else {
                plan[2] = (link, a);
            }
        }
    }
    for &(pool, a) in plan.iter().filter(|p| p.0 != 0) {
        title_wake(pool, a);
    }
}

/// Places the hook on the known build before the title runs.
///
/// # Safety
/// `base` is the mapped title image and no title code runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if !blake3_hex.eq_ignore_ascii_case(KNOWN_BLAKE3) {
        return;
    }
    let checks: [(&str, usize, &[u8]); 7] = [
        ("TaskGraph_WaitAndReset", WAIT_RESET, &WAIT_RESET_PROLOGUE),
        ("Job_CreatePoolN", CREATE_POOL, &CREATE_POOL_BYTES),
        ("Job_PoolPop", POOL_POP, &POOL_POP_BYTES),
        ("the queue-empty test", QUEUE_EMPTY, &QUEUE_EMPTY_BYTES),
        ("Job_QueuePop", QUEUE_POP, &QUEUE_POP_BYTES),
        ("Job_PoolSignalPending", SIGNAL_PENDING, &SIGNAL_BYTES),
        ("Job_PoolWakeWorkers", WAKE_WORKERS, &WAKE_BYTES),
    ];
    for (what, at, want) in checks {
        // SAFETY: inside the mapped image.
        let found = unsafe { std::slice::from_raw_parts((base + at) as *const u8, want.len()) };
        if found != want {
            tracing::warn!("join wake: {what} at title+{at:#x} is not as expected; nothing placed");
            return;
        }
    }
    BASE.store(base, Relaxed);
    // SAFETY: the prologue was compared above; no title thread runs yet.
    if let Err(e) = unsafe { callhook::hook_entry(base + WAIT_RESET, &WAIT_RESET_PROLOGUE, wait_entered) } {
        tracing::warn!("join wake: TaskGraph_WaitAndReset not hooked ({e}); nothing placed");
        return;
    }
    ACTIVE.store(true, Relaxed);
    tracing::info!("join wake: the main thread's task-graph joins wake the queued work's workers");
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn pool(n: u32, busy: u32, queued: u32) -> PoolState {
        PoolState { n, busy, queued }
    }

    #[test]
    fn asks_one_worker_per_queued_job_up_to_the_pool() {
        assert_eq!(ask(pool(8, 2, 3)), Some(5));
        assert_eq!(ask(pool(8, 2, 30)), Some(8));
        assert_eq!(ask(pool(8, 2, 0)), None);
        assert_eq!(ask(pool(8, 8, 4)), None);
    }

    #[test]
    fn spills_only_the_excess() {
        assert_eq!(spill(pool(4, 3, 1), pool(4, 0, 0)), None);
        assert_eq!(spill(pool(4, 3, 3), pool(4, 1, 0)), Some(3));
        assert_eq!(spill(pool(4, 4, 9), pool(4, 1, 0)), Some(4));
        assert_eq!(spill(pool(4, 4, 9), pool(4, 4, 0)), None);
    }

    #[test]
    fn torn_cursors_count_nothing() {
        assert_eq!(queued_from(&[(10, 7), (5, 5), (1, u32::MAX)]), 5);
        assert_eq!(queued_from(&[(0, 4000)]), 0);
    }
}
