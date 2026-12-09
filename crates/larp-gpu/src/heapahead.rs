//! The pass over the heap's buffer views ([`crate::draw::State::heap_buffers_pass`])
//! run ahead of the frame.
//!
//! The pass is once a frame, inside the first title list that binds the
//! heap's buffer views by index: on the title's recording thread, which
//! waited for it. Here a thread of ours runs it as the frame begins (asked
//! at each present), into a host list of its own, and that list is
//! submitted just ahead of the first submission whose lists asked for the
//! views; the lists themselves leave the pass out. A frame whose pass was
//! not asked ahead (a new heap, the first frame) runs it inline as before.
//!
//! The pass reads the slots as they are when it runs: what the title writes
//! into them later in the frame is seen a frame late, as the inline pass's
//! once-a-frame shortcut already does.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use crate::list::Detached;
use crate::object::This;

/// The key under which a host list notes that it asked for the heap's
/// buffer views (`crate::host::HostList::first_use`).
pub(crate) const ASKED: usize = usize::MAX - 0x5e;

struct State {
    /// The heap the title's lists bind (held by a reference of ours).
    heap: usize,
    /// The thread is asked for a pass, or making one.
    asked: bool,
    running: bool,
    /// This frame's pass is (or is being) made ahead: lists leave it out.
    covered: bool,
    /// The pass made, not yet submitted.
    ready: Option<Detached>,
}

// SAFETY: D3D12 objects are free-threaded; the list in `ready` is touched
// only by whoever takes it out.
unsafe impl Send for State {}

static STATE: Mutex<State> = Mutex::new(State { heap: 0, asked: false, running: false, covered: false, ready: None });
static WORK: Condvar = Condvar::new();
static MADE: Condvar = Condvar::new();

/// Since the last line: passes made and their microseconds, lists sent
/// ahead, lists dropped unsent, submissions that waited for the pass, their
/// microseconds and the longest, lists the pass ahead served, and lists
/// that ran it inline.
static STATS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
const PASSES: usize = 0;
const PASS_US: usize = 1;
const SENT: usize = 2;
const DROPPED: usize = 3;
const STOOD: usize = 4;
const STOOD_US: usize = 5;
const STOOD_MOST: usize = 6;
const SERVED: usize = 7;
const INLINE: usize = 8;

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether passes are made ahead: lists sent late (the pass's list goes
/// ahead of the title's without waiting for it), and the thread started.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::host::late() && started())
}

fn started() -> bool {
    let worker = || {
        crate::host::frame_thread();
        // Above normal: ahead of the title's ordinary workers, below its
        // recording threads (highest).
        // SAFETY: this thread's own priority.
        unsafe {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        }
        if std::panic::catch_unwind(serve).is_err() {
            crate::host::fail(format_args!("the heap's buffer views pass ahead: its thread panicked"));
        }
    };
    match std::thread::Builder::new().name("larp-heap-ahead".into()).spawn(worker) {
        Ok(_) => {
            tracing::info!("the heap's buffer views: their pass runs ahead of each frame on a thread of its own");
            true
        }
        Err(e) => {
            tracing::warn!(error = %e, "the heap's buffer views: no thread for the pass ahead; it stays inline");
            false
        }
    }
}

fn serve() {
    loop {
        let heap = {
            let mut st = state();
            while !st.asked {
                st = WORK.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            st.asked = false;
            st.running = true;
            st.heap
        };
        let began = Instant::now();
        let made = make(heap as This);
        STATS[PASSES].fetch_add(1, Relaxed);
        STATS[PASS_US].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        {
            let mut st = state();
            st.running = false;
            if made.is_none() {
                st.covered = false;
            }
            st.ready = made;
        }
        MADE.notify_all();
    }
}

/// The pass over `heap`'s buffer views, on a host list of its own, closed.
fn make(heap: This) -> Option<Detached> {
    if heap.is_null() {
        return None;
    }
    let heap = crate::descriptor::heap(heap);
    let host = heap.host()?;
    let list = crate::list::spare_list()?;
    list.reset();
    list.first_use(ASKED);
    if let Some(buffer) = host.strides_buffer() {
        list.keep(buffer);
    }
    crate::draw::State::heap_buffers_pass(&list, heap, host, crate::frame::current());
    list.close();
    Some(Detached::own(list))
}

/// A list first asks for `heap`'s buffer views this frame: whether the pass
/// ahead covers it (the list leaves it out). A heap not seen before is
/// taken for the next frames' passes, and this one runs inline.
pub(crate) fn serves(heap: usize) -> bool {
    if !on() {
        return false;
    }
    let mut st = state();
    if st.heap != heap {
        crate::object::add_ref(heap as This);
        let before = std::mem::replace(&mut st.heap, heap);
        st.covered = false;
        drop(st);
        if before != 0 {
            // SAFETY: a heap we held a reference of; its own Release
            // (slot 2 of its table) lets it go.
            unsafe {
                let table = (*(before as This)).table();
                let release: extern "system" fn(This) -> u32 = std::mem::transmute(*table.add(2));
                release(before as This);
            }
        }
        STATS[INLINE].fetch_add(1, Relaxed);
        return false;
    }
    let covered = st.covered;
    drop(st);
    STATS[if covered { SERVED } else { INLINE }].fetch_add(1, Relaxed);
    covered
}

/// A present: the next frame's pass is asked of the thread; a list of the
/// ending frame's not sent is given back.
pub(crate) fn kick() {
    if !on() {
        return;
    }
    let unsent = {
        let mut st = state();
        let unsent = st.ready.take();
        st.covered = st.heap != 0;
        if st.covered && !st.running {
            st.asked = true;
        }
        unsent
    };
    WORK.notify_one();
    if let Some(list) = unsent {
        STATS[DROPPED].fetch_add(1, Relaxed);
        crate::list::recycle(vec![list], &[]);
    }
}

/// `lists` are about to be submitted: if one of them asked for the heap's
/// buffer views and the frame's pass ahead is not yet sent, it is waited
/// for, and its list comes back to be submitted just ahead of them.
pub(crate) fn before(lists: &[This]) -> Option<Detached> {
    if !on() {
        return None;
    }
    {
        let st = state();
        if !st.covered || (st.ready.is_none() && !st.running && !st.asked) {
            return None;
        }
    }
    if !lists.iter().flat_map(|&l| crate::list::host_lists_of(l)).any(|h| h.used(ASKED)) {
        return None;
    }
    let mut st = state();
    if st.running || st.asked {
        let began = Instant::now();
        while st.running || st.asked {
            st = MADE.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        let us = began.elapsed().as_micros() as u64;
        STATS[STOOD].fetch_add(1, Relaxed);
        STATS[STOOD_US].fetch_add(us, Relaxed);
        STATS[STOOD_MOST].fetch_max(us, Relaxed);
    }
    let list = st.ready.take();
    if list.is_some() {
        STATS[SENT].fetch_add(1, Relaxed);
    }
    list
}

/// The frame-rate line's part (debug).
pub(crate) fn line(frames: f64) {
    let v: [f64; 9] = std::array::from_fn(|k| STATS[k].swap(0, Relaxed) as f64);
    if !on() || frames <= 0.0 || !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }
    tracing::debug!(
        "the heap's buffer views per frame: {:.2} passes ahead ({:.2} ms each), {:.2} sent, {:.2} dropped; \
         submissions waited {:.2} times ({:.2} ms, {:.1} ms at most); lists served {:.1}, inline {:.1}",
        v[PASSES] / frames,
        if v[PASSES] > 0.0 { v[PASS_US] / 1000.0 / v[PASSES] } else { 0.0 },
        v[SENT] / frames,
        v[DROPPED] / frames,
        v[STOOD] / frames,
        v[STOOD_US] / 1000.0 / frames,
        v[STOOD_MOST] / 1000.0,
        v[SERVED] / frames,
        v[INLINE] / frames,
    );
}
