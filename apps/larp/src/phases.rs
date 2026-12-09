//! The order in which the recording threads take the title's render phases.
//!
//! `frame_run_render_phases` (`title+0x43c38a0`) queues a frame's parallel
//! phases in a ring of 128 and wakes a recording thread at the first one;
//! the threads then pop them in the order they were queued. Phases differ
//! by an order of magnitude (the lighting phase alone is ~20 ms of
//! recording, most are 1-3 ms), so a long phase queued late finishes late
//! and the frame waits for it.
//!
//! Here the waking of the threads is held back until the whole batch is
//! queued, and then, with the title's queue lock held and no thread woken
//! yet, the heaviest independent phases (no wait semaphore) are moved to the
//! front, the rest kept in their order (longest-processing-time-first,
//! limited to the first few). Only the order in which threads *take* the
//! phases changes: each phase still records into the command list the title
//! gave it, and lists are submitted in the title's order.
//!
//! The weights are the measured recording times of the phases in the open
//! world (units of ~0.1 ms). From the REA work in LarpCeption
//! (larpalpatin/LarpCeption, `apps/larp/src/subrender.rs`).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The build the sites below are for.
pub(crate) const KNOWN_BLAKE3: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// `frame_run_render_phases`, to recognise the table of that build.
const RUN_PHASES: usize = 0x43C_38A0;
/// The title's `SetEvent` wrapper.
const SET_EVENT: usize = 0x5930;
/// The queue mutex's lock.
const QUEUE_LOCK: usize = 0x4E9_B640;
/// The ring of queued tasks (128 pointers), its write and read index and count.
const RING: usize = 0x9C3_BA30;
const RING_WRITE: usize = 0x9C3_BE48;
const RING_READ: usize = 0x9C3_BE4C;
const RING_COUNT: usize = 0x9C3_BE50;
const RING_LEN: usize = 128;

/// `call SET_EVENT` that wakes a recording thread for the batch's first task.
const WAKE_SITE: usize = 0x43C_407A;
const WAKE_OLD: [u8; 5] = [0xE8, 0xB1, 0x18, 0xC4, 0xFB];
/// `call QUEUE_LOCK` at the start of the batch's flush.
const LOCK_SITE: usize = 0x43C_3B41;
const LOCK_OLD: [u8; 5] = [0xE8, 0xFA, 0x7A, 0xAD, 0x00];

/// How many of the heaviest phases are moved to the front: the rest keep
/// their order, so the first queued (which feed submission soonest) are
/// not pushed far back.
pub(crate) const TOP: usize = 4;

pub(crate) static BASE: AtomicUsize = AtomicUsize::new(0);
/// Set once both hooks are placed; until then a wake goes through at once.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Wakes held back while a batch is queued (render thread only).
static PENDING_LEN: AtomicUsize = AtomicUsize::new(0);
static mut PENDING: [usize; 16] = [0; 16];

/// A phase object as the title lays it out (every field is the title's).
#[allow(dead_code)]
#[repr(C, align(64))]
pub(crate) struct Phase {
    pub dep_sem: usize,
    pub fn_ptr: usize,
    pub this_ptr: usize,
    pub arg_u32: u32,
    pub phase_id: u32,
    pub _pad: [u64; 4],
}

/// Offsets of `Phase`'s fields, to read the title's phase objects (which
/// need not be as aligned as ours) without a reference.
pub(crate) const DEP_SEM: usize = 0x00;
pub(crate) const FN: usize = 0x08;
pub(crate) const THIS: usize = 0x10;
pub(crate) const ARG: usize = 0x18;
pub(crate) const ID: usize = 0x1C;

/// A field of a phase object.
///
/// # Safety
/// `phase` is a live phase object of the title (or one of ours).
pub(crate) unsafe fn field<T: Copy>(phase: usize, at: usize) -> T {
    // SAFETY: by the contract.
    unsafe { ((phase + at) as *const T).read_unaligned() }
}

/// The lighting phase's function.
pub(crate) const LIGHTING: usize = 0x015B_4AA0;

/// Measured weight of an independent phase, by its function (and id where
/// one function serves two phases); 0 for one not measured.
pub(crate) fn weight(pid: u32, fn_rva: usize) -> u16 {
    match fn_rva {
        LIGHTING => 230,   // pid 1 lighting (~21.9 ms)
        0x0093_CD10 => 135, // pid 78
        0x0135_3D40 => 120, // pid 65
        0x0125_8AD0 => 100, // pid 11 scene/water
        0x0047_DF60 => {
            if pid == 84 {
                70
            } else {
                25
            }
        }
        0x00D3_AC60 => 60, // pid 36
        0x00FD_2D80 => 55, // pid 67
        0x004A_DB60 => 51, // pid 15 post effects
        0x0111_C540 => {
            if pid == 25 {
                44
            } else {
                32
            }
        }
        0x00C0_2530 => 34, // pid 58
        0x0130_4DD0 => 28, // pid 14
        0x011C_E190 => 25, // pid 74
        0x0107_CBB0 => 24, // pid 18
        0x0115_44B0 => 22, // pid 13
        0x0122_D9C0 => 20, // pid 42
        0x00D0_1B10 => 19, // pid 81
        0x0065_7280 => 14, // pid 21 paraboloid shadows
        _ => 0,
    }
}

/// The new order of `weights.len()` queued tasks: the `top` heaviest
/// (weight > 0, the earlier first among equals) first, then the rest in
/// their order.
pub(crate) fn order(weights: &[u16], top: usize) -> Vec<usize> {
    let mut chosen = vec![false; weights.len()];
    let mut out = Vec::with_capacity(weights.len());
    for _ in 0..top.min(weights.len()) {
        let mut best: Option<usize> = None;
        for (j, &w) in weights.iter().enumerate() {
            if !chosen[j] && w > 0 && best.is_none_or(|b| w > weights[b]) {
                best = Some(j);
            }
        }
        let Some(b) = best else { break };
        chosen[b] = true;
        out.push(b);
    }
    out.extend((0..weights.len()).filter(|&j| !chosen[j]));
    out
}

/// The weight of a queued task, by its phase object; 0 for one with a wait
/// semaphore (it may not run before another).
///
/// # Safety
/// `task` is 0 or a live task record of the title's ring.
unsafe fn task_weight(task: usize, base: usize) -> u16 {
    if task == 0 {
        return 0;
    }
    // SAFETY: by the contract, `[task]` is the phase object.
    let phase = unsafe { (task as *const usize).read() };
    if phase == 0 {
        return 0;
    }
    // SAFETY: a phase object, laid out as `Phase`.
    let (dep_sem, fn_ptr, id) = unsafe { (field::<usize>(phase, DEP_SEM), field::<usize>(phase, FN), field::<u32>(phase, ID)) };
    if dep_sem != 0 {
        return 0;
    }
    crate::lighting::weight_of(phase, fn_ptr, base).unwrap_or_else(|| weight(id, fn_ptr.wrapping_sub(base)))
}

fn set_event(base: usize, event: usize) -> usize {
    // SAFETY: the title's `SetEvent` wrapper in the known build.
    let f: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + SET_EVENT) };
    f(event)
}

fn flush_wakes() {
    let n = PENDING_LEN.swap(0, Ordering::AcqRel);
    let base = BASE.load(Ordering::Acquire);
    if n == 0 || base == 0 {
        return;
    }
    for i in 0..n.min(16) {
        // SAFETY: written and read on the render thread only.
        let event = unsafe { PENDING[i] };
        if event != 0 {
            set_event(base, event);
        }
    }
}

/// After `frame_run_render_phases`: any wake still held is made.
pub(crate) fn after_frame() {
    flush_wakes();
}

/// In place of the wake at the batch's first task: held back until the
/// batch is queued.
extern "system" fn defer_wake(event: usize) -> usize {
    let base = BASE.load(Ordering::Relaxed);
    let at = PENDING_LEN.load(Ordering::Relaxed);
    if at >= 16 || !ACTIVE.load(Ordering::Acquire) {
        return set_event(base, event);
    }
    // SAFETY: the render thread only, inside `frame_run_render_phases`.
    unsafe { PENDING[at] = event };
    PENDING_LEN.store(at + 1, Ordering::Release);
    1
}

/// In place of the queue lock at the flush: with the lock held and no
/// thread woken, the batch is reordered, then the held wakes are made.
extern "system" fn lock_and_wake(mutex: usize) -> usize {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the title's queue lock.
    let lock: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + QUEUE_LOCK) };
    let res = lock(mutex);
    if PENDING_LEN.load(Ordering::Acquire) == 0 {
        return res;
    }
    // SAFETY: the queue's lock is held and its threads are not woken yet.
    unsafe {
        let ring = (base + RING) as *mut usize;
        let write = ((base + RING_WRITE) as *const u32).read_volatile() as usize;
        let read = ((base + RING_READ) as *const u32).read_volatile() as usize;
        let count = ((base + RING_COUNT) as *const u32).read_volatile() as usize;
        if count > 1 && count <= 120 && (read + count) % RING_LEN == write % RING_LEN {
            let slot = |j: usize| (read + 1 + j) % RING_LEN;
            let mut tasks = [0usize; RING_LEN];
            let mut weights = [0u16; RING_LEN];
            for j in 0..count {
                tasks[j] = ring.add(slot(j)).read();
                weights[j] = task_weight(tasks[j], base);
            }
            for (j, from) in order(&weights[..count], crate::lighting::top()).into_iter().enumerate() {
                ring.add(slot(j)).write(tasks[from]);
            }
        }
    }
    flush_wakes();
    res
}

/// Places the two hooks; with either refused the title's order stays.
pub(crate) fn install(blake3_hex: &str, base: usize, run_phases: usize) {
    if blake3_hex != KNOWN_BLAKE3 || run_phases != RUN_PHASES {
        return;
    }
    BASE.store(base, Ordering::Release);
    // SAFETY: exact `call rel32` sites of the known build, compared before
    // they are replaced; no title thread runs yet.
    unsafe {
        if let Err(e) = larp_loader::call_site(base + WAKE_SITE, &WAKE_OLD, defer_wake as *const () as usize) {
            tracing::warn!("render phase order: the wake not placed: {e}; the title's order stays");
            return;
        }
        if let Err(e) = larp_loader::call_site(base + LOCK_SITE, &LOCK_OLD, lock_and_wake as *const () as usize) {
            // The wake stays placed but, not active, sends each wake at once.
            tracing::warn!("render phase order: the lock not placed: {e}; the title's order stays");
            return;
        }
    }
    ACTIVE.store(true, Ordering::Release);
    tracing::info!("render phase order: the {TOP} heaviest independent phases first");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heaviest_first_rest_in_order() {
        assert_eq!(order(&[5, 0, 230, 14, 100, 0, 60], 4), vec![2, 4, 6, 3, 0, 1, 5]);
    }

    #[test]
    fn ties_keep_queue_order_and_zero_weights_stay() {
        assert_eq!(order(&[0, 7, 7, 0], 4), vec![1, 2, 0, 3]);
        assert_eq!(order(&[0, 0, 0], 4), vec![0, 1, 2]);
    }

    #[test]
    fn top_limits_the_moved() {
        assert_eq!(order(&[1, 2, 3, 4, 5], 2), vec![4, 3, 0, 1, 2]);
        assert_eq!(order(&[], 4), Vec::<usize>::new());
    }

    #[test]
    fn order_is_a_permutation() {
        let w = [3, 9, 0, 9, 1, 120, 0, 44];
        let mut o = order(&w, 6);
        o.sort_unstable();
        assert_eq!(o, (0..w.len()).collect::<Vec<_>>());
    }

    #[test]
    fn known_weights() {
        assert_eq!(weight(1, LIGHTING), 230);
        assert_eq!(weight(84, 0x0047_DF60), 70);
        assert_eq!(weight(83, 0x0047_DF60), 25);
        assert_eq!(weight(9, 0x1234), 0);
    }
}
