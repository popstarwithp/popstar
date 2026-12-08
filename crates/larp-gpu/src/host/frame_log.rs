//! Measurement for unattended runs (as cnf-extras has it, less the columns
//! of reports this tree does not have); every part off unless its variable
//! is set, and nothing done at a present when all are off.
//!
//! - `LARP_BENCH_CSV=<path>`: one row per present,
//!   `frame,elapsed_ms,frame_ms,draws`. The presenting thread only sends the
//!   numbers down a channel; a thread of ours writes them (buffered, flushed
//!   every 64 rows and when no row came for 250 ms), so a slow disk never
//!   holds a present. `elapsed_ms` counts from the `unix_ms` the log line
//!   names; the file must not exist yet.
//! - `LARP_EXIT_AFTER=<seconds>`: the program ends itself that long after
//!   the first presented frame. `LARP_EXIT_WHEN=<file>`: it ends itself once
//!   that file exists. Both end it as a close of the window does: a close
//!   command is posted to the window the picture is shown in; nothing is
//!   killed. The close is posted again every 5 s while the process lives.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// Rows between flushes.
const FLUSH_EVERY: u64 = 64;
/// A pause after which what is buffered is flushed.
const FLUSH_IDLE: Duration = Duration::from_millis(250);

/// A variable's value, if set and not empty.
fn var(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

struct Row {
    frame: u64,
    elapsed_ms: f64,
    frame_ms: f64,
    draws: u64,
}

/// `LARP_BENCH_CSV`'s file.
pub(super) struct FrameLog {
    tx: Option<Sender<Row>>,
    writer: Option<JoinHandle<()>>,
    start: Instant,
    last: Instant,
    drawn: u64,
    frame: u64,
}

impl FrameLog {
    /// The file `LARP_BENCH_CSV` names, made now; `None` if the variable is
    /// not set or the file cannot be made (said in the log).
    pub(super) fn open(now: Instant, drawn: u64) -> Option<Self> {
        let path = var("LARP_BENCH_CSV")?;
        let path = Path::new(&path);
        let unix_ms = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0);
        Self::create(path, now, drawn)
            .inspect(|_| {
                tracing::info!(
                    path = %path.display(),
                    unix_ms = format_args!("{unix_ms:.3}"),
                    "frame CSV (LARP_BENCH_CSV): one line per present from now, elapsed_ms counted from unix_ms"
                );
            })
            .inspect_err(|error| {
                tracing::warn!(path = %path.display(), %error, "frame CSV: cannot create it (it must not exist yet)");
            })
            .ok()
    }

    fn create(path: &Path, now: Instant, drawn: u64) -> io::Result<Self> {
        let mut file = BufWriter::with_capacity(64 << 10, File::create_new(path)?);
        writeln!(file, "frame,elapsed_ms,frame_ms,draws")?;
        let (tx, rx) = mpsc::channel::<Row>();
        let writer = std::thread::Builder::new().name("larp-frame-csv".into()).spawn(move || write_rows(file, &rx))?;
        Ok(Self { tx: Some(tx), writer: Some(writer), start: now, last: now, drawn, frame: 0 })
    }

    /// A present at `now` with `drawn` draws so far.
    pub(super) fn present(&mut self, now: Instant, drawn: u64) {
        self.frame += 1;
        let row = Row {
            frame: self.frame,
            elapsed_ms: now.duration_since(self.start).as_secs_f64() * 1000.0,
            frame_ms: now.duration_since(self.last).as_secs_f64() * 1000.0,
            draws: drawn.saturating_sub(self.drawn),
        };
        self.last = now;
        self.drawn = drawn;
        if let Some(tx) = &self.tx {
            if tx.send(row).is_err() {
                // The writer stopped (said in the log); no more rows.
                self.tx = None;
            } else {
                ROWS_SENT.fetch_add(1, Relaxed);
            }
        }
    }
}

impl Drop for FrameLog {
    /// Ends the channel and waits for the writer to write and flush the rest.
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

/// Rows sent to the writer, and rows it has flushed to the file (for the
/// end-of-run line, [`at_exit`]); whether the writer stopped.
static ROWS_SENT: AtomicU64 = AtomicU64::new(0);
static ROWS_FLUSHED: AtomicU64 = AtomicU64::new(0);
static WRITER_STOPPED: AtomicBool = AtomicBool::new(false);

/// The writer thread: until the channel ends or a write fails.
fn write_rows(mut file: BufWriter<File>, rx: &Receiver<Row>) {
    let mut unflushed = 0u64;
    let result = (|| -> io::Result<()> {
        loop {
            match rx.recv_timeout(FLUSH_IDLE) {
                Ok(r) => {
                    writeln!(file, "{},{:.3},{:.3},{}", r.frame, r.elapsed_ms, r.frame_ms, r.draws)?;
                    unflushed += 1;
                    if unflushed >= FLUSH_EVERY {
                        file.flush()?;
                        ROWS_FLUSHED.fetch_add(unflushed, Relaxed);
                        unflushed = 0;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if unflushed > 0 {
                        file.flush()?;
                        ROWS_FLUSHED.fetch_add(unflushed, Relaxed);
                        unflushed = 0;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    file.flush()?;
                    ROWS_FLUSHED.fetch_add(unflushed, Relaxed);
                    return Ok(());
                }
            }
        }
    })();
    if let Err(error) = result {
        tracing::warn!(%error, "frame CSV: stopped writing it");
    }
    WRITER_STOPPED.store(true, Relaxed);
}

/// The end-of-run line, said by the exit watch before it closes the window
/// (larp has no exit-summary hook): waits up to 1 s for the writer to flush
/// what was sent (the window-close end does not drop the log, so its last
/// rows would otherwise be lost), then says the counts.
fn at_exit() {
    let started = Instant::now();
    while ROWS_FLUSHED.load(Relaxed) < ROWS_SENT.load(Relaxed)
        && !WRITER_STOPPED.load(Relaxed)
        && started.elapsed() < Duration::from_secs(1)
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    let (sent, flushed) = (ROWS_SENT.load(Relaxed), ROWS_FLUSHED.load(Relaxed));
    tracing::info!(
        "frame CSV (LARP_BENCH_CSV): summary at exit: {sent} rows sent, {flushed} flushed to the file{}",
        if flushed < sent { " (the rest not written before the end)" } else { "" }
    );
}

/// The window the close is posted to (the newest presenter's).
static EXIT_WINDOW: AtomicUsize = AtomicUsize::new(0);

/// What `LARP_EXIT_AFTER` asks: seconds above 0, whole or not.
fn exit_after_seconds(text: &str) -> Option<Duration> {
    let seconds = text.trim().parse::<f64>().ok().filter(|s| s.is_finite() && *s > 0.0)?;
    Duration::try_from_secs_f64(seconds).ok()
}

/// At the first present of a presenter showing in `hwnd`: with
/// `LARP_EXIT_AFTER` or `LARP_EXIT_WHEN` set, starts (once) the thread that
/// ends the program by itself. Does nothing otherwise.
pub(super) fn arm_exit(hwnd: usize) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    EXIT_WINDOW.store(hwnd, Relaxed);
    ONCE.call_once(|| {
        let after = std::env::var("LARP_EXIT_AFTER").ok();
        let seconds = after.as_deref().and_then(exit_after_seconds);
        if after.is_some() && seconds.is_none() {
            tracing::warn!("LARP_EXIT_AFTER: not a number of seconds above 0; the program is not ended by it");
        }
        let file = var("LARP_EXIT_WHEN").map(PathBuf::from);
        if seconds.is_none() && file.is_none() {
            return;
        }
        tracing::info!(
            "the program ends by itself (LARP_EXIT_AFTER={:?} s after the first frame, LARP_EXIT_WHEN={:?})",
            seconds.map(|s| s.as_secs_f64()),
            file
        );
        let start = Instant::now();
        let spawned = std::thread::Builder::new().name("larp-exit-watch".into()).spawn(move || {
            let why = loop {
                std::thread::sleep(Duration::from_millis(250));
                if seconds.is_some_and(|s| start.elapsed() >= s) {
                    break "LARP_EXIT_AFTER elapsed";
                }
                if file.as_deref().is_some_and(Path::exists) {
                    break "LARP_EXIT_WHEN's file is there";
                }
            };
            tracing::info!(ran_s = format_args!("{:.1}", start.elapsed().as_secs_f64()), "the program ends by itself: {why}; closing its window");
            if ROWS_SENT.load(Relaxed) > 0 {
                at_exit();
            }
            loop {
                post_close(EXIT_WINDOW.load(Relaxed));
                std::thread::sleep(Duration::from_secs(5));
            }
        });
        if let Err(error) = spawned {
            tracing::warn!(%error, "the program cannot end by itself: no thread to watch for it");
        }
    });
}

/// Posts the close a user's close button sends to `hwnd`.
fn post_close(hwnd: usize) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_CLOSE, WM_SYSCOMMAND};
    if hwnd == 0 {
        return;
    }
    // SAFETY: posting a message takes any handle; a stale one fails.
    if let Err(error) = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0)) } {
        tracing::warn!(%error, "the program cannot end by itself: the close was not posted to its window");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_rows_are_intervals_and_draw_deltas() {
        let dir = std::env::temp_dir().join(format!("larp-frame-log-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("frames.csv");
        let _ = std::fs::remove_file(&path);
        let start = Instant::now();
        let mut log = FrameLog::create(&path, start, 10).unwrap();
        log.present(start + Duration::from_millis(12), 14);
        log.present(start + Duration::from_millis(27), 19);
        drop(log);
        assert!(FrameLog::create(&path, start, 10).is_err());
        let csv = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(csv, "frame,elapsed_ms,frame_ms,draws\n1,12.000,12.000,4\n2,27.000,15.000,5\n");
    }

    #[test]
    fn exit_after_takes_positive_seconds() {
        assert_eq!(exit_after_seconds("90"), Some(Duration::from_secs(90)));
        assert_eq!(exit_after_seconds(" 1.5 "), Some(Duration::from_millis(1500)));
        assert_eq!(exit_after_seconds("0"), None);
        assert_eq!(exit_after_seconds("x"), None);
    }
}
