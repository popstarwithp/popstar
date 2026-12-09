//! The title's job workers sleep on their awake flag instead of a kernel
//! event.
//!
//! A job pool's worker (`title+0x221c1f0`) clears its slot's awake flag
//! (`[slot+0x10]`), finds its queue empty, and waits on its slot's event
//! (`[slot+0x18]`, `WaitForSingleObject(event, INFINITE)` at
//! `title+0x221c3b9`). `Job_PoolWakeWorkers` (`title+0x4da4240`), the only
//! waker (`Job_PoolSignalPending` and the join wake, `crate::joinwake`,
//! call it), sets the flags of as many sleeping workers as are wanted and
//! sets their events: a system call each, and a kernel wait to leave.
//!
//! Here the waker sets the flag (compare-and-swap, so two wakers never wake
//! one worker twice) and wakes the address (`WakeByAddressSingle`, no
//! system call when nobody waits there), and the worker spins briefly on
//! the flag, then waits on its address (`WaitOnAddress`). A wake between the
//! worker's empty queue and its wait is never lost: the wait returns at
//! once when the flag is already set. The wait ends after 50 ms at most: the
//! worker then looks at its queue and the pool's running flag again, as
//! after any wake.
//!
//! On the known build only (its hash), with both places compared byte for
//! byte before anything is written. Placed after the join wake, which
//! checks `Job_PoolWakeWorkers`' own bytes. Ported from LarpCeption
//! (larpalpatin/LarpCeption, `apps/larp/src/hooks.rs`, `install_sysdep_futex`).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use windows_sys::Win32::System::Threading::{WaitOnAddress, WakeByAddressSingle};

const KNOWN_BLAKE3: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// `Job_PoolWakeWorkers(pool, count)` and its first whole instructions.
const WAKE_WORKERS: usize = 0x04da_4240;
const WAKE_ENTRY: [u8; 16] = [0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0x71, 0x14, 0x48, 0x85, 0xF6];
/// The worker's wait: `mov rcx, [rsi+0x18]; call WaitForSingleObject(rcx, INFINITE)`,
/// the slot in `rsi`.
const WORKER_WAIT: usize = 0x0221_c3b9;
const WORKER_WAIT_BYTES: [u8; 9] = [0x48, 0x8B, 0x4E, 0x18, 0xE8, 0x0E, 0xC1, 0xF5, 0xFD];

/// A pool: its slots' address, and how many (`u32` at 0x14).
const POOL_SLOTS: usize = 0x00;
const POOL_COUNT: usize = 0x14;
/// A slot, 0x40 bytes: its awake flag.
const SLOT_SIZE: usize = 0x40;
const SLOT_AWAKE: usize = 0x10;

/// The longest a worker sleeps before it looks again.
const WAIT_MOST_MS: u32 = 50;
/// Looks at the flag before sleeping.
const SPINS: u32 = 16;

static ORIGINAL_WAKE: AtomicUsize = AtomicUsize::new(0);
/// The workers' wait is placed: until then the wake is the title's own.
static WAIT_PLACED: AtomicBool = AtomicBool::new(false);

/// Places both on the known build.
///
/// # Safety
/// `base` is the mapped title image and no title code runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if !blake3_hex.eq_ignore_ascii_case(KNOWN_BLAKE3) {
        return;
    }
    // SAFETY: inside the mapped image.
    let found = unsafe { std::slice::from_raw_parts((base + WORKER_WAIT) as *const u8, WORKER_WAIT_BYTES.len()) };
    if found != WORKER_WAIT_BYTES {
        tracing::warn!("job workers: their wait at title+{WORKER_WAIT:#x} is not as expected; they keep their events");
        return;
    }
    // SAFETY: the known build's function, its entry bytes checked by the detour; no title code runs.
    if let Err(e) = unsafe { larp_loader::detour(base + WAKE_WORKERS, &WAKE_ENTRY, &[], wake_workers as *const () as usize, &ORIGINAL_WAKE) } {
        tracing::warn!("job workers: their wake at title+{WAKE_WORKERS:#x} not placed ({e}); they keep their events");
        return;
    }
    // `mov rcx, rsi; jmp [rip]` to `worker_wait`, which returns to the worker.
    let mut stub = vec![0x48, 0x89, 0xF1, 0xFF, 0x25, 0, 0, 0, 0];
    stub.extend((worker_wait as *const () as usize as u64).to_le_bytes());
    // SAFETY: the bytes were checked; whole instructions no branch enters but at the first.
    if let Err(e) = unsafe { larp_loader::call_stub(base + WORKER_WAIT, &WORKER_WAIT_BYTES, &stub) } {
        // The workers keep their events: the wake goes on to the title's.
        tracing::warn!("job workers: their wait not placed ({e}); they keep their events");
        return;
    }
    WAIT_PLACED.store(true, Ordering::Release);
    tracing::info!("job workers: they sleep on their awake flags, woken without system calls");
}

/// The awake flag of slot `i` of the slots at `slots`.
///
/// # Safety
/// `slots` holds more than `i` slots.
unsafe fn awake<'a>(slots: usize, i: usize) -> &'a AtomicU32 {
    // SAFETY: the caller's; the flag is a naturally aligned u32 the title
    // reads and writes with plain and locked instructions.
    unsafe { &*((slots + i * SLOT_SIZE + SLOT_AWAKE) as *const AtomicU32) }
}

/// In place of `Job_PoolWakeWorkers(pool, count)`: as the title's, `count`
/// (at most the pool's workers) less those awake, of the sleeping ones
/// woken in slot order.
extern "system" fn wake_workers(pool: usize, count: i32) {
    if !WAIT_PLACED.load(Ordering::Acquire) {
        // SAFETY: the detour's way to the function as it was.
        let original: extern "system" fn(usize, i32) = unsafe { std::mem::transmute(ORIGINAL_WAKE.load(Ordering::Acquire)) };
        return original(pool, count);
    }
    if pool == 0 {
        return;
    }
    // SAFETY: the title's pool object.
    unsafe {
        let n = ((pool + POOL_COUNT) as *const u32).read() as usize;
        let slots = ((pool + POOL_SLOTS) as *const usize).read();
        if n == 0 || slots == 0 {
            return;
        }
        wake(slots, n, count);
    }
}

/// [`wake_workers`] over `n` slots at `slots`: whether any was woken.
///
/// # Safety
/// `slots` holds `n` slots.
unsafe fn wake(slots: usize, n: usize, count: i32) -> bool {
    let mut count = count.min(n as i32);
    for i in 0..n {
        // SAFETY: the caller's.
        count -= unsafe { awake(slots, i) }.load(Ordering::Acquire) as i32;
    }
    let mut woke = false;
    for i in 0..n {
        if count <= 0 {
            break;
        }
        // SAFETY: the caller's.
        let flag = unsafe { awake(slots, i) };
        if flag.compare_exchange(0, 1, Ordering::SeqCst, Ordering::Relaxed).is_ok() {
            // SAFETY: the flag's address.
            unsafe { WakeByAddressSingle(std::ptr::from_ref(flag).cast()) };
            count -= 1;
            woke = true;
        }
    }
    woke
}

/// In place of the worker's wait on its event: until its flag is set (or
/// [`WAIT_MOST_MS`]).
extern "system" fn worker_wait(slot: usize) {
    // SAFETY: the worker's own slot.
    let flag = unsafe { &*((slot + SLOT_AWAKE) as *const AtomicU32) };
    wait(flag, WAIT_MOST_MS);
}

fn wait(flag: &AtomicU32, most_ms: u32) {
    for _ in 0..SPINS {
        if flag.load(Ordering::Acquire) != 0 {
            return;
        }
        std::hint::spin_loop();
    }
    let zero = 0u32;
    // SAFETY: the flag's address and a value of its size to compare with.
    unsafe { WaitOnAddress(std::ptr::from_ref(flag).cast(), std::ptr::from_ref(&zero).cast(), 4, most_ms) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots(n: usize) -> Vec<u8> {
        vec![0u8; n * SLOT_SIZE]
    }

    fn flags(s: &[u8], n: usize) -> Vec<u32> {
        // SAFETY: inside `s`.
        (0..n).map(|i| unsafe { awake(s.as_ptr() as usize, i) }.load(Ordering::Relaxed)).collect()
    }

    #[test]
    fn wakes_as_many_as_asked_less_those_awake() {
        let s = slots(4);
        let at = s.as_ptr() as usize;
        // SAFETY: four slots.
        unsafe {
            awake(at, 1).store(1, Ordering::Relaxed);
            assert!(wake(at, 4, 3));
        }
        // One was awake: two more woken, the first sleeping ones.
        assert_eq!(flags(&s, 4), [1, 1, 1, 0]);
        // SAFETY: four slots.
        unsafe {
            // Three awake cover three: nobody woken.
            assert!(!wake(at, 4, 3));
            // More than the workers: all.
            assert!(wake(at, 4, 10));
        }
        assert_eq!(flags(&s, 4), [1, 1, 1, 1]);
        // SAFETY: four slots.
        assert!(!unsafe { wake(at, 4, 0) });
    }

    #[test]
    fn a_waiting_worker_is_woken_and_a_set_flag_is_not_waited_for() {
        let s = std::sync::Arc::new(slots(1));
        let at = s.as_ptr() as usize;
        // Set before the wait: no wait.
        // SAFETY: one slot.
        unsafe { awake(at, 0).store(1, Ordering::Relaxed) };
        let began = std::time::Instant::now();
        // SAFETY: one slot.
        wait(unsafe { awake(at, 0) }, 10_000);
        assert!(began.elapsed() < std::time::Duration::from_secs(1));
        // SAFETY: one slot.
        unsafe { awake(at, 0).store(0, Ordering::Relaxed) };
        let kept = s.clone();
        let waiter = std::thread::spawn(move || {
            let at = kept.as_ptr() as usize;
            let began = std::time::Instant::now();
            // SAFETY: one slot, kept alive by `kept`.
            wait(unsafe { awake(at, 0) }, 10_000);
            began.elapsed()
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        // SAFETY: one slot.
        assert!(unsafe { wake(at, 1, 1) });
        let took = waiter.join().unwrap();
        assert!(took < std::time::Duration::from_secs(5), "woken, not timed out: {took:?}");
    }
}
