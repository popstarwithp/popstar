//! The console's audio DSP (`chad.dll`): streams that convolve blocks of
//! float samples with an impulse response (reverb), or run other block
//! transforms, on a coprocessor.
//!
//! A title connects once with a memory block for the DSP, activates
//! streams, and submits one command per block (gains, an input and an
//! output buffer). Activation hands back a status block whose second word is
//! the ticket of the last completed command and whose fourth is its result;
//! the title checks it one block later and treats a late command as an
//! overrun.
//!
//! Mono 1024-sample convolution streams are computed on the CPU using
//! partitioned frequency-domain convolution ([`convolution`]) with a 1024-point
//! real-to-complex and complex-to-real FFT ([`fft`]). Unsupported stream kinds,
//! channel counts, or block sizes output silence.
//!
//! A convolution is computed by a thread of ours ([`worker`]), as on the
//! console a coprocessor does it: the submission copies the input block and
//! hands it over, and the ticket is completed when the output is written.
//! Computed where it was submitted, on the title's audio thread, the four
//! streams took 5.4 of that thread's 38.5 ms a 49 ms frame (nerr-fork
//! eb8337b, sampled, with the thread at 78 % of a processor and late when
//! many sounds played). Every other command completes where it is
//! submitted; so does a convolution while the reverb is off
//! (`LARP_DSP_REVERB=0`).
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

mod convolution;
mod fft;

use convolution::ConvolutionState;

use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;

const CONVOLUTION: u32 = 1;
/// Option bits that need a stereo stream, and one convolution refuses.
const STEREO_OPTIONS: u32 = 2 | 8;
const NOT_FOR_CONVOLUTION: u32 = 4;

const BLOCK_SIZE: usize = 1024;

/// Whether the CPU convolution reverb is enabled. Read once so the audio
/// command path does not query the process environment for every block.
fn reverb_enabled_value(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

fn reverb_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        let enabled = reverb_enabled_value(std::env::var("LARP_DSP_REVERB").ok().as_deref());
        if !enabled {
            tracing::info!("audio DSP: CPU convolution reverb disabled; passing dry input through");
        }
        enabled
    })
}

/// Dry bypass for a convolution stream, preserving the DSP command's gain ramp.
fn dry_passthrough(input: &[f32], output: &mut [f32], gains: [f32; 2]) {
    let gain_step = (gains[1] - gains[0]) / (BLOCK_SIZE as f32);
    for i in 0..BLOCK_SIZE {
        output[i] = input[i] * (gains[0] + gain_step * i as f32);
    }
}

pub struct Dsp {
    max_streams: u32,
    active: Mutex<u32>,
}

/// What activation describes.
#[repr(C, packed)]
pub struct StreamDesc {
    kind: u32,
    options: u32,
    frames: u32,
    channels: u32,
    ir_floats: u32,
    ir: *const f32,
}

/// The status block a stream's owner polls.
/// Written by this layer while other threads read it: atomics, in the
/// console's layout.
#[repr(C)]
pub struct Status {
    submitted: AtomicU32,
    completed: AtomicU32,
    reserved: u32,
    result: AtomicI32,
}

pub struct Stream {
    dsp: *mut Dsp,
    frames: u32,
    channels: u32,
    status: Box<Status>,
    /// The last ticket handed out. Submissions of one stream from several
    /// threads take turns: tickets go up one by one.
    submit: Mutex<u32>,
    /// A mono 1024-sample convolution, computed by [`worker`], which alone
    /// locks it after the activation; `None` for every other stream.
    convolution: Mutex<Option<ConvolutionState>>,
    /// Whether there is one (as activated).
    convolves: bool,
    /// Its commands handed to [`worker`] and not yet completed.
    pending: AtomicU32,
}

/// A convolution stream's command on its way to [`worker`].
struct Job {
    stream: *const Stream,
    ticket: u32,
    gains: [f32; 2],
    /// A copy of the title's input block; `None` when it gave none (silence).
    input: Option<Box<[f32; BLOCK_SIZE]>>,
    output: *mut f32,
    at: Instant,
}

// SAFETY: the stream lives until `XDspDeactivate`, which waits for its
// jobs; the output is the title's buffer for this command, written once.
unsafe impl Send for Job {}

struct Queue {
    jobs: VecDeque<Job>,
    /// Input blocks to copy into, so a submission does not allocate.
    blocks: Vec<Box<[f32; BLOCK_SIZE]>>,
    started: bool,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue { jobs: VecDeque::new(), blocks: Vec::new(), started: false });
/// A job was queued.
static WORK: Condvar = Condvar::new();
/// A job was completed.
static IDLE: Condvar = Condvar::new();

fn queue() -> MutexGuard<'static, Queue> {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Convolutions computed, the time from their submission to their
/// completion summed and the longest, and the longest computation, in
/// microseconds ([`take_line`], logged by [`worker`] about once a minute).
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// [`COUNTS`] as text, reset; `None` when nothing was computed.
fn take_line() -> Option<String> {
    let [n, sum, longest, compute] = COUNTS.each_ref().map(|c| c.swap(0, Ordering::Relaxed));
    (n > 0).then(|| {
        format!(
            "{n} convolutions computed by the DSP thread; from submission to completion {} us on average, longest \
             {longest} us (a block lasts 21333 us); the longest computation {compute} us",
            sum / n
        )
    })
}

/// Completes `ticket` of `stream`: its output and result are seen before
/// the ticket is.
fn complete(stream: &Stream, ticket: u32) {
    stream.status.result.store(S_OK, Ordering::Relaxed);
    stream.status.completed.store(ticket, Ordering::Release);
}

/// The DSP's thread: computes the convolutions in the order submitted.
/// Above normal priority, as the XMA decoder's (`LARP_XMA_PRIORITY`'s
/// default): its output is due one block after its submission.
fn worker() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority};
        // SAFETY: this thread's own priority.
        unsafe { SetThreadPriority(GetCurrentThread(), 1) };
    }
    tracing::info!("audio DSP: convolution thread started");
    let mut said = Instant::now();
    let mut queue = queue();
    loop {
        let Some(job) = queue.jobs.pop_front() else {
            queue = WORK.wait(queue).unwrap_or_else(|e| e.into_inner());
            continue;
        };
        drop(queue);
        // SAFETY: the stream outlives its pending jobs (`XDspDeactivate`).
        let stream = unsafe { &*job.stream };
        let began = Instant::now();
        {
            // SAFETY: the title's output buffer holds one block of the
            // stream (1024 mono samples), apart from its input.
            let output = unsafe { std::slice::from_raw_parts_mut(job.output, BLOCK_SIZE) };
            let mut convolution = stream.convolution.lock().unwrap_or_else(|e| e.into_inner());
            match (convolution.as_mut(), &job.input) {
                (Some(c), Some(input)) => c.process(&input[..], output, job.gains),
                _ => output.fill(0.0),
            }
        }
        complete(stream, job.ticket);
        COUNTS[0].fetch_add(1, Ordering::Relaxed);
        let whole = job.at.elapsed().as_micros() as u64;
        COUNTS[1].fetch_add(whole, Ordering::Relaxed);
        COUNTS[2].fetch_max(whole, Ordering::Relaxed);
        COUNTS[3].fetch_max(began.elapsed().as_micros() as u64, Ordering::Relaxed);
        if said.elapsed().as_secs() >= 60 {
            said = Instant::now();
            if let Some(line) = take_line() {
                tracing::info!("audio DSP: {line}");
            }
        }
        queue = self::queue();
        if let Some(block) = job.input {
            queue.blocks.push(block);
        }
        // (Under the queue's lock: a deactivation waiting for it does not miss it.)
        stream.pending.fetch_sub(1, Ordering::Release);
        IDLE.notify_all();
    }
}

/// One block of work.
#[repr(C)]
pub struct Command {
    gains: [f32; 2],
    input: *const f32,
    output: *mut f32,
    reserved: u64,
}

pub extern "system" fn XDspConnectWithMaximumStreamLimit(
    base: *mut c_void,
    base_length: u32,
    ir_seconds: u32,
    max_streams: u32,
    max_channels: u32,
    out: *mut *mut Dsp,
) -> HRESULT {
    if base.is_null()
        || !(0x1_0000..=0x1F40_0000).contains(&base_length)
        || ir_seconds > 0x80
        || max_streams > 0x100
        || max_channels > 2
    {
        return E_INVALIDARG;
    }
    if out.is_null() {
        return E_POINTER;
    }
    tracing::debug!(
        base_length,
        ir_seconds,
        max_streams,
        max_channels,
        "audio DSP: connected"
    );
    let dsp = Box::new(Dsp {
        max_streams,
        active: Mutex::new(0),
    });
    // SAFETY: checked non-null.
    unsafe { out.write(Box::into_raw(dsp)) };
    S_OK
}

pub extern "system" fn XDspDisconnect(dsp: *mut Dsp) -> HRESULT {
    if dsp.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XDspConnectWithMaximumStreamLimit`; disconnected
    // once, after its streams.
    drop(unsafe { Box::from_raw(dsp) });
    S_OK
}

fn valid(desc: &StreamDesc) -> bool {
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    let shape = if kind == CONVOLUTION {
        (1..=2).contains(&channels)
            && matches!(frames, 0x200 | 0x400)
            && options & NOT_FOR_CONVOLUTION == 0
    } else {
        channels == 1 && matches!(frames, 0x200 | 0x400 | 0x800)
    };
    shape && (options & STEREO_OPTIONS == 0 || channels == 2)
}

pub extern "system" fn XDspActivate(
    dsp: *mut Dsp,
    desc: *const StreamDesc,
    status: *mut *const Status,
    stream: *mut *mut Stream,
) -> HRESULT {
    if status.is_null() || stream.is_null() {
        return E_POINTER;
    }
    if dsp.is_null() || desc.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes its description.
    let desc = unsafe { &*desc };
    if !valid(desc) {
        return E_INVALIDARG;
    }
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    tracing::trace!(
        kind,
        options,
        frames,
        channels,
        "audio DSP stream: activated"
    );
    {
        // SAFETY: a connection from `XDspConnectWithMaximumStreamLimit`.
        let dsp = unsafe { &*dsp };
        let mut active = dsp.active.lock().unwrap_or_else(|e| e.into_inner());
        if *active >= dsp.max_streams {
            return E_OUTOFMEMORY;
        }
        *active += 1;
    }
    let convolution = ConvolutionState::from_desc(desc);
    let new = Box::new(Stream {
        dsp,
        frames: desc.frames,
        channels: desc.channels,
        status: Box::new(Status {
            submitted: AtomicU32::new(0),
            completed: AtomicU32::new(0),
            reserved: 0,
            result: AtomicI32::new(S_OK),
        }),
        submit: Mutex::new(0),
        convolves: convolution.is_some(),
        convolution: Mutex::new(convolution),
        pending: AtomicU32::new(0),
    });
    // SAFETY: checked non-null.
    unsafe {
        status.write(&*new.status);
        stream.write(Box::into_raw(new));
    }
    S_OK
}

pub extern "system" fn XDspDeactivate(stream: *mut Stream) -> HRESULT {
    if stream.is_null() {
        return E_INVALIDARG;
    }
    {
        // Its convolutions on their way are computed first: they write the
        // title's buffers and the status, which go with the stream.
        // SAFETY: a stream from `XDspActivate`, not yet deactivated.
        let pending = unsafe { &(*stream).pending };
        let mut queue = queue();
        while pending.load(Ordering::Acquire) != 0 {
            queue = IDLE.wait(queue).unwrap_or_else(|e| e.into_inner());
        }
    }
    // SAFETY: made by `XDspActivate`; deactivated once.
    let stream = unsafe { Box::from_raw(stream) };
    // SAFETY: the connection outlives its streams.
    let dsp = unsafe { &*stream.dsp };
    *dsp.active.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    S_OK
}

/// A mono 1024-sample convolution's command is handed to the DSP's thread,
/// which completes its ticket when the output is written ([`worker`]);
/// with the reverb off its dry input is passed through here, and any other
/// stream's output is silence, completed at once.
pub extern "system" fn XDspSubmitCommand(
    stream: *mut Stream,
    command: *const Command,
    ticket: *mut u32,
) -> HRESULT {
    if stream.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a stream from `XDspActivate`, the title's command; shared, as
    // the DSP's thread and threads polling its status use it too.
    let (stream, command) = unsafe { (&*stream, &*command) };
    let mut last = stream.submit.lock().unwrap_or_else(|e| e.into_inner());
    let next = last.wrapping_add(1);
    *last = next;
    stream.status.submitted.store(next, Ordering::Release);
    let mut done = false;
    if stream.convolves && !command.output.is_null() {
        if reverb_enabled() {
            let mut queue = queue();
            if !queue.started {
                match std::thread::Builder::new().name("larp audio DSP".into()).spawn(worker) {
                    Ok(_) => queue.started = true,
                    Err(e) => tracing::error!("audio DSP: the convolution thread could not start ({e}): silence for this block"),
                }
            }
            if queue.started {
                // SAFETY: the title's input buffer holds one block of the
                // stream (1024 mono samples); copied, so it is the title's
                // again at once.
                let input = (!command.input.is_null()).then(|| {
                    let mut block = queue.blocks.pop().unwrap_or_else(|| Box::new([0.0; BLOCK_SIZE]));
                    block.copy_from_slice(unsafe { std::slice::from_raw_parts(command.input, BLOCK_SIZE) });
                    block
                });
                stream.pending.fetch_add(1, Ordering::Release);
                queue.jobs.push_back(Job {
                    stream,
                    ticket: next,
                    gains: command.gains,
                    input,
                    output: command.output,
                    at: Instant::now(),
                });
                done = true;
            }
            drop(queue);
            WORK.notify_one();
        } else if !command.input.is_null() {
            // SAFETY: mono 1024-sample convolution stream; the title gives
            // one `BLOCK_SIZE` input block and one `BLOCK_SIZE` output block.
            let (input, output) = unsafe {
                (
                    std::slice::from_raw_parts(command.input, BLOCK_SIZE),
                    std::slice::from_raw_parts_mut(command.output, BLOCK_SIZE),
                )
            };
            dry_passthrough(input, output, command.gains);
            complete(stream, next);
            done = true;
        }
    }
    if !done {
        if !command.output.is_null() {
            let samples = (stream.frames * stream.channels) as usize;
            // SAFETY: the title's output buffer holds one block of the stream.
            unsafe { std::ptr::write_bytes(command.output, 0, samples) };
        }
        complete(stream, next);
    }
    drop(last);
    if !ticket.is_null() {
        // SAFETY: optional out parameter.
        unsafe { ticket.write(next) };
    }
    S_OK
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dsp",
        dlls: &["chad.dll"],
        exports: vec![
            hle_export!(XDspConnectWithMaximumStreamLimit),
            hle_export!(XDspDisconnect),
            hle_export!(XDspActivate),
            hle_export!(XDspDeactivate),
            hle_export!(XDspSubmitCommand),
        ],
    }
}

#[cfg(test)]
pub(super) fn test_desc(kind: u32, frames: u32, channels: u32, ir: &[f32]) -> StreamDesc {
    StreamDesc {
        kind,
        options: 0,
        frames,
        channels,
        ir_floats: ir.len() as u32,
        ir: if ir.is_empty() {
            std::ptr::null()
        } else {
            ir.as_ptr()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::fft::{FFT_SIZE, IFFT_SCALE};
    use super::*;

    #[test]
    fn reverb_switch_defaults_on_and_accepts_off_values() {
        assert!(reverb_enabled_value(None));
        assert!(reverb_enabled_value(Some("1")));
        assert!(reverb_enabled_value(Some("true")));
        assert!(!reverb_enabled_value(Some("0")));
        assert!(!reverb_enabled_value(Some("off")));
        assert!(!reverb_enabled_value(Some(" false ")));
    }

    #[test]
    fn dry_bypass_preserves_input_and_gain_ramp() {
        let input = vec![1.0f32; BLOCK_SIZE];
        let mut output = vec![0.0f32; BLOCK_SIZE];
        dry_passthrough(&input, &mut output, [0.25, 0.75]);
        assert!((output[0] - 0.25).abs() < 1e-6);
        assert!((output[BLOCK_SIZE - 1] - (0.25 + 0.5 * 1023.0 / 1024.0)).abs() < 1e-6);
    }

    #[test]
    fn unsupported_modes_output_silence_and_publish_completion() {
        let mut dsp_mem = vec![0u8; 0x1_0000];
        let mut dsp = std::ptr::null_mut();
        let hr = XDspConnectWithMaximumStreamLimit(
            dsp_mem.as_mut_ptr().cast(),
            dsp_mem.len() as u32,
            1,
            4,
            2,
            &mut dsp,
        );
        assert_eq!(hr, S_OK);
        assert!(!dsp.is_null());

        let dummy_ir = vec![1.0f32; FFT_SIZE];
        for (kind, frames, channels, ir) in [
            (CONVOLUTION, BLOCK_SIZE as u32, 2, &[][..]),
            (CONVOLUTION, 0x200, 1, dummy_ir.as_slice()),
            (2, BLOCK_SIZE as u32, 1, &[][..]),
        ] {
            let desc = test_desc(kind, frames, channels, ir);
            let mut status_ptr = std::ptr::null();
            let mut stream = std::ptr::null_mut();
            assert_eq!(XDspActivate(dsp, &desc, &mut status_ptr, &mut stream), S_OK);
            assert!(!status_ptr.is_null());
            assert!(!stream.is_null());

            let samples = (frames * channels) as usize;
            let input = vec![1.0f32; samples];
            let mut output = vec![1.0f32; samples + 16];
            let cmd = Command {
                gains: [1.0, 1.0],
                input: input.as_ptr(),
                output: output.as_mut_ptr(),
                reserved: 0,
            };
            let mut ticket = 0u32;
            assert_eq!(XDspSubmitCommand(stream, &cmd, &mut ticket), S_OK);
            assert_eq!(ticket, 1);
            assert!(output[..samples].iter().all(|&s| s == 0.0));
            assert!(output[samples..].iter().all(|&s| s == 1.0));

            // SAFETY: `status_ptr` points to the stream's live status block until deactivation.
            let status = unsafe { &*status_ptr };
            assert_eq!(status.submitted.load(Ordering::Acquire), 1);
            assert_eq!(status.completed.load(Ordering::Acquire), 1);
            assert_eq!(status.result.load(Ordering::Acquire), S_OK);

            assert_eq!(XDspDeactivate(stream), S_OK);
        }

        assert_eq!(XDspDisconnect(dsp), S_OK);
    }

    #[test]
    fn active_mono_convolution_runs_through_submit_command() {
        let mut dsp_mem = vec![0u8; 0x1_0000];
        let mut dsp = std::ptr::null_mut();
        assert_eq!(
            XDspConnectWithMaximumStreamLimit(
                dsp_mem.as_mut_ptr().cast(),
                dsp_mem.len() as u32,
                1,
                4,
                2,
                &mut dsp,
            ),
            S_OK
        );

        let mut ir = vec![0.0f32; FFT_SIZE];
        ir[2 * 4] = 1.0;
        let desc = test_desc(CONVOLUTION, BLOCK_SIZE as u32, 1, &ir);
        let mut status_ptr = std::ptr::null();
        let mut stream = std::ptr::null_mut();
        assert_eq!(XDspActivate(dsp, &desc, &mut status_ptr, &mut stream), S_OK);

        let mut input = vec![0.0f32; BLOCK_SIZE];
        input[0] = 1.0;
        let mut output = vec![0.0f32; BLOCK_SIZE];
        let cmd = Command {
            gains: [0.25, 0.75],
            input: input.as_ptr(),
            output: output.as_mut_ptr(),
            reserved: 0,
        };
        let mut ticket = 0u32;
        assert_eq!(XDspSubmitCommand(stream, &cmd, &mut ticket), S_OK);
        assert_eq!(ticket, 1);

        // The DSP's thread computes it: done when the status has its ticket.
        // SAFETY: `status_ptr` points to the stream's live status block until deactivation.
        let status = unsafe { &*status_ptr };
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while status.completed.load(Ordering::Acquire) != ticket {
            assert!(Instant::now() < deadline, "the convolution was not completed");
            std::thread::yield_now();
        }
        assert_eq!(
            (status.submitted.load(Ordering::Acquire), status.result.load(Ordering::Acquire)),
            (1, S_OK)
        );

        for (i, &sample) in output.iter().enumerate() {
            let n = (BLOCK_SIZE + i) as f32;
            let gain = 0.25 + 0.5 * (i as f32 / BLOCK_SIZE as f32);
            let expected = 2.0
                * (2.0 * std::f32::consts::PI * 4.0 * n / FFT_SIZE as f32).cos()
                * IFFT_SCALE
                * gain;
            assert!(
                (sample - expected).abs() < 1e-5,
                "sample {i}: {sample} vs {expected}"
            );
        }

        // A deactivation waits for a convolution on its way, which writes the title's buffer.
        output.fill(0.0);
        assert_eq!(XDspSubmitCommand(stream, &cmd, std::ptr::null_mut()), S_OK);
        assert_eq!(XDspDeactivate(stream), S_OK);
        assert!(output.iter().any(|&s| s != 0.0), "deactivated before its last block was written");
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }
}

/// Sizes and offsets matching GDK `xdspaudio.h`.
#[cfg(test)]
mod abi {
    use super::*;

    #[test]
    fn layouts_match_the_console() {
        assert_layout!(StreamDesc, 28, {
            kind: 0,
            options: 4,
            frames: 8,
            channels: 12,
            ir_floats: 16,
            ir: 20,
        });
        assert_layout!(Status, 16, {
            submitted: 0,
            completed: 4,
            reserved: 8,
            result: 12,
        });
        assert_layout!(Command, 32, {
            gains: 0,
            input: 8,
            output: 16,
            reserved: 24,
        });
    }
}
