//! The look bench (`LARP_DRIVE_BENCH=look`): the drive bench's start, then,
//! in place of the fly, a few fixed views at noon and at night, each saved
//! as a screenshot, so that two builds' pictures can be compared (a visual
//! regression check; `tools/visual/Compare-Shots.ps1` compares two folders).
//!
//! After the drive bench's warp to the route's start and its settle, for
//! each time of [`TIMES`]: the clock set and frozen there
//! ([`super::clock`]), then for each of the route's first [`VIEWS`] points:
//! the player warped there facing along the route's leg from it, [`HOLD`]
//! for streaming, the upscaler's history and the lights to settle, and the
//! picture on the screen inside the game's window saved as
//! `look-<time>-<n>.bmp` in the bench's folder (`LARP_DRIVE_DIR`). Then the
//! run ends as a drive bench does (`LARP_EXIT_WHEN`).
//!
//! (Turning the player in place does not turn the game's camera, which
//! keeps its own heading: the views are places, not headings.)
//!
//! The picture is what the desktop shows of the window's client area (a
//! GDI copy of the screen, composed by the window manager): the presented
//! frame, as a player sees it. The window must be in front and not covered,
//! as it is for the drive bench.

use std::path::Path;
use std::time::Duration;

use super::{ROUTE, TpLog, WARP_UP, clock, sleep, warp};

/// The times of day looked at: a name for the files, and the hour.
pub(super) const TIMES: [(&str, i32); 2] = [("noon", 12), ("night", 0)];
/// The route's points looked from, per time.
pub(super) const VIEWS: usize = 4;
/// The wait after each warp before the picture (streaming after a move of
/// some hundred metres, the upscaler's history).
const HOLD: Duration = Duration::from_secs(10);
/// The extra wait after the clock is set, for the lights and sky.
const AFTER_CLOCK: Duration = Duration::from_secs(4);

/// View `n`: the route's point `n`, raised as the drive bench's warp is,
/// facing along the route's leg from it (degrees, as the drive bench's
/// first heading is reckoned).
pub(super) fn view(n: usize) -> ([f32; 3], f32) {
    let (a, b) = (ROUTE[n], ROUTE[(n + 1) % ROUTE.len()]);
    let heading = (-(b[0] - a[0])).atan2(b[1] - a[1]).to_degrees();
    ([a[0], a[1], a[2] + WARP_UP], heading)
}

/// The file of view `n` at the time named `time`.
pub(super) fn shot_name(time: &str, n: usize) -> String {
    format!("look-{time}-{n}.bmp")
}

/// The views, with the pictures saved in `dir`. A picture that cannot be
/// taken is said and the rest go on; a warp that cannot be made stops the
/// run.
pub(super) fn look_around(dir: &Path, log: &TpLog) -> Result<String, String> {
    let (mut taken, mut failed) = (0u32, 0u32);
    for (time, hour) in TIMES {
        match clock(hour, 0) {
            Ok(line) => log.say(&format!("look: clock {hour} 0 freeze -> {line}")),
            Err(line) => {
                log.say(&format!("look: clock {hour} 0 freeze -> ERROR {line}"));
                return Err(format!("STOP: the clock could not be set to {hour}:00"));
            }
        }
        sleep(AFTER_CLOCK);
        for n in 0..VIEWS {
            let (at, h) = view(n);
            match warp(at, h) {
                Ok(line) => log.say(&format!("look: {time} view {n}, {} heading {h:.1} -> {line}", super::xyz(at))),
                Err(line) => {
                    log.say(&format!("look: {time} view {n}, {} heading {h:.1} -> ERROR {line}", super::xyz(at)));
                    return Err("STOP: a warp of the look bench failed".into());
                }
            }
            sleep(HOLD);
            let file = dir.join(shot_name(time, n));
            match screen::save(&file) {
                Ok(size) => {
                    taken += 1;
                    log.say(&format!("look: shot {} ({size})", file.display()));
                }
                Err(why) => {
                    failed += 1;
                    log.say(&format!("look: shot {} -> ERROR {why}", file.display()));
                }
            }
        }
    }
    Ok(format!("look benchmark done: {taken} pictures, {failed} failed"))
}

/// A 32-bit BMP of `width` x `height` pixels, `rows` top row first, 4 bytes
/// a pixel (blue, green, red, unused): headers, then the rows top first (a
/// negative height).
pub(super) fn bmp(width: u32, height: u32, rows: &[u8]) -> Vec<u8> {
    let pixels = (width as usize) * (height as usize) * 4;
    debug_assert_eq!(rows.len(), pixels);
    let mut out = Vec::with_capacity(54 + pixels);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + pixels) as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(-(height as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // BI_RGB
    out.extend_from_slice(&(pixels as u32).to_le_bytes());
    out.extend_from_slice(&[0; 16]);
    out.extend_from_slice(&rows[..pixels]);
    out
}

#[cfg(windows)]
mod screen {
    use std::path::Path;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows_sys::Win32::Storage::Xps::{PW_CLIENTONLY, PrintWindow};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible,
    };

    /// `PrintWindow`'s flag for a window's content as composed, DirectX
    /// swap chains included (Windows 8.1 and later; not in `windows-sys`).
    const PW_RENDERFULLCONTENT: u32 = 2;

    /// The game's window: the foreground window if it is ours, else our
    /// largest visible top-level window.
    unsafe fn window() -> Option<HWND> {
        unsafe extern "system" fn each(hwnd: HWND, best: LPARAM) -> i32 {
            // SAFETY: `best` is the `(HWND, i64)` `window` passes; plain queries.
            unsafe {
                let best = &mut *(best as *mut (HWND, i64));
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, &mut pid);
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                if pid == GetCurrentProcessId() && IsWindowVisible(hwnd) != 0 && GetClientRect(hwnd, &mut r) != 0 {
                    let area = i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
                    if area > best.1 {
                        *best = (hwnd, area);
                    }
                }
                1
            }
        }
        // SAFETY: plain queries; the callback gets a pointer to `best`,
        // which outlives the enumeration.
        unsafe {
            let front = GetForegroundWindow();
            let mut pid = 0u32;
            GetWindowThreadProcessId(front, &mut pid);
            if !front.is_null() && pid == GetCurrentProcessId() {
                return Some(front);
            }
            let mut best: (HWND, i64) = (std::ptr::null_mut(), 0);
            EnumWindows(Some(each), &raw mut best as LPARAM);
            (!best.0.is_null()).then_some(best.0)
        }
    }

    /// Saves the picture of the game window's client area, as composed for
    /// the screen (`PrintWindow`, so the window may be behind another; else
    /// a copy of the screen, if the window is in front). Its size, as
    /// `<w>x<h>`.
    pub(super) fn save(file: &Path) -> Result<String, String> {
        // SAFETY: plain GDI calls on handles made and released here; the
        // window handle is only queried and printed; the buffer holds every
        // row asked.
        let (w, h, rows, how) = unsafe {
            let hwnd = window().ok_or("the game has no visible window")?;
            let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            let mut at = POINT { x: 0, y: 0 };
            if GetClientRect(hwnd, &mut rect) == 0 || ClientToScreen(hwnd, &mut at) == 0 {
                return Err("the window's client area is not known".into());
            }
            let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
            if w <= 0 || h <= 0 {
                return Err(format!("the window's client area is {w}x{h}"));
            }
            let screen = GetDC(std::ptr::null_mut());
            if screen.is_null() {
                return Err("the screen cannot be read".into());
            }
            let memory = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(memory, bitmap);
            let mut how = "printed";
            let mut copied = PrintWindow(hwnd, memory, PW_CLIENTONLY | PW_RENDERFULLCONTENT) != 0;
            if !copied && GetForegroundWindow() == hwnd {
                how = "copied from the screen";
                copied = BitBlt(memory, 0, 0, w, h, screen, at.x, at.y, SRCCOPY | CAPTUREBLT) != 0;
            }
            SelectObject(memory, old);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut rows = vec![0u8; w as usize * h as usize * 4];
            let lines = if copied {
                GetDIBits(memory, bitmap, 0, h as u32, rows.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS)
            } else {
                0
            };
            DeleteObject(bitmap);
            DeleteDC(memory);
            ReleaseDC(std::ptr::null_mut(), screen);
            if !copied {
                return Err("the window could not be printed or copied".into());
            }
            if lines != h {
                return Err(format!("{lines} of {h} rows were read"));
            }
            (w as u32, h as u32, rows, how)
        };
        std::fs::write(file, super::bmp(w, h, &rows)).map_err(|e| format!("the file cannot be written: {e}"))?;
        Ok(format!("{w}x{h}, {how}"))
    }
}

#[cfg(not(windows))]
mod screen {
    pub(super) fn save(_: &std::path::Path) -> Result<String, String> {
        Err("no screen to read here".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_views_are_the_routes_first_points_facing_along_its_legs() {
        let (at, h) = view(0);
        assert_eq!(at, [ROUTE[0][0], ROUTE[0][1], ROUTE[0][2] + WARP_UP]);
        assert!((h - 3.164).abs() < 0.01, "{h}");
        // From (-747, 1199) east to (-150, 1200): a quarter turn the other way.
        assert!((view(2).1 + 89.9).abs() < 0.1, "{}", view(2).1);
        assert!(VIEWS <= ROUTE.len());
    }

    #[test]
    fn files_are_named_by_time_and_view() {
        assert_eq!(shot_name("noon", 0), "look-noon-0.bmp");
        assert_eq!(shot_name(TIMES[1].0, VIEWS - 1), "look-night-3.bmp");
    }

    #[test]
    fn a_bmp_holds_its_headers_and_rows_top_first() {
        let rows = [1, 2, 3, 0, 4, 5, 6, 0];
        let b = bmp(2, 1, &rows);
        assert_eq!(&b[..2], b"BM");
        assert_eq!(u32::from_le_bytes(b[2..6].try_into().unwrap()), 62);
        assert_eq!(u32::from_le_bytes(b[10..14].try_into().unwrap()), 54);
        assert_eq!(i32::from_le_bytes(b[18..22].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(b[22..26].try_into().unwrap()), -1);
        assert_eq!(u16::from_le_bytes(b[28..30].try_into().unwrap()), 32);
        assert_eq!(&b[54..], &rows);
    }
}
