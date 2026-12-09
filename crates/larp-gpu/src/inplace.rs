//! Copies of the fed graphics heap read in place: the copy queue reads the
//! title's bytes straight from its physical pages, with no CPU copy into
//! upload memory.
//!
//! The title's physical pages are sections (`larp_hle` xmem,
//! `XMemAllocatePhysicalPages`), shown at title addresses by views
//! ([`crate::titleviews`]). A section committed whole is opened once as a
//! heap of the card's (`ID3D12Device3::OpenExistingHeapFromFileMapping`)
//! and covered by buffers placed over it, [`WINDOW`] bytes each. A cache
//! write-back or transient release of the fed heap (`crate::heapfeed`)
//! whose bytes all lie in such sections is queued as copies from those
//! buffers; anything else (a view of a section not committed whole, a
//! refusal of the driver's) goes through upload memory as before.
//!
//! The copy reads the bytes when the copy queue runs it, not at the
//! announcement: never older than the write announced, as the console's
//! card reads that memory itself.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// Bytes of a section one placed buffer covers (they do not overlap).
pub(crate) const WINDOW: u64 = 256 << 20;

/// A section the runtime made: its bytes, whether committed whole, and once
/// asked, its heap and placed buffers (`None` where the driver refused).
struct Section {
    size: u64,
    whole: bool,
    heap: Option<Option<ID3D12Heap>>,
    windows: HashMap<u64, Option<ID3D12Resource>>,
}

/// By section handle.
static SECTIONS: Mutex<BTreeMap<usize, Section>> = Mutex::new(BTreeMap::new());

fn sections() -> std::sync::MutexGuard<'static, BTreeMap<usize, Section>> {
    SECTIONS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The runtime made section `handle` of `size` bytes, committed whole or
/// not (`larp_hle` xmem).
pub fn section_made(handle: usize, size: u64, whole: bool) {
    let old = sections().insert(handle, Section { size, whole, heap: None, windows: HashMap::new() });
    if let Some(old) = old {
        let_go(old);
    }
}

/// Section `handle` is about to be closed: its heap and placed buffers go
/// once the submissions that may read them have finished.
pub fn section_gone(handle: usize) {
    let gone = sections().remove(&handle);
    if let Some(gone) = gone {
        let_go(gone);
    }
}

fn let_go(section: Section) {
    let buffers: Vec<ID3D12Resource> = section.windows.into_values().flatten().collect();
    let heap = section.heap.flatten();
    if heap.is_some() || !buffers.is_empty() {
        crate::host::retire((buffers, heap));
    }
}

/// Section `handle` as a heap of the card's.
fn open(device: &ID3D12Device, handle: usize) -> windows::core::Result<ID3D12Heap> {
    // SAFETY: `handle` is a live section of this process: it is in
    // `SECTIONS`, whose lock the caller holds, until closed.
    unsafe { device.cast::<ID3D12Device3>()?.OpenExistingHeapFromFileMapping(HANDLE(handle as *mut std::ffi::c_void)) }
}

/// A buffer of `size` bytes placed at `offset` of `heap`.
fn place(device: &ID3D12Device, heap: &ID3D12Heap, offset: u64, size: u64) -> windows::core::Result<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER,
        ..Default::default()
    };
    let mut placed: Option<ID3D12Resource> = None;
    // SAFETY: a buffer's description and a live heap.
    unsafe { device.CreatePlacedResource(heap, offset, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut placed)? };
    placed.ok_or_else(windows::core::Error::empty)
}

/// `[offset, offset + len)` of a section of `size` bytes cut at [`WINDOW`]
/// bounds: `(window, offset in it, bytes, the window's size)`.
fn windows_of(offset: u64, len: u64, size: u64) -> impl Iterator<Item = (u64, u64, u64, u64)> {
    let end = (offset + len).min(size);
    let mut at = offset;
    std::iter::from_fn(move || {
        if at >= end {
            return None;
        }
        let w = at / WINDOW;
        let from = w * WINDOW;
        let stop = end.min(from + WINDOW);
        let piece = (w, at - from, stop - at, size.min(from + WINDOW) - from);
        at = stop;
        Some(piece)
    })
}

/// A piece of a range read in place: `len` bytes of title memory at `at`,
/// at `offset` of placed buffer `buffer`.
pub(crate) struct Source {
    pub(crate) at: usize,
    pub(crate) len: u64,
    pub(crate) buffer: ID3D12Resource,
    pub(crate) offset: u64,
}

/// Since the last line: ranges and bytes read in place, and those that
/// went through upload memory.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn not_in_place(len: usize) -> bool {
    COUNTS[2].fetch_add(1, Ordering::Relaxed);
    COUNTS[3].fetch_add(len as u64, Ordering::Relaxed);
    false
}

/// `len` bytes were queued read in place.
pub(crate) fn counted(len: u64) {
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    COUNTS[1].fetch_add(len, Ordering::Relaxed);
}

/// Title memory `[at, at + len)` as pieces of placed buffers, in address
/// order, into `out`: true if every byte is, false (and `out` empty) if
/// not. Makes heaps and buffers as first needed: not to be called with the
/// feed's lock held.
pub(crate) fn sources(at: usize, len: usize, out: &mut Vec<Source>) -> bool {
    out.clear();
    thread_local!(static RUNS: std::cell::RefCell<Vec<(usize, u64, usize, usize)>> = const { std::cell::RefCell::new(Vec::new()) });
    RUNS.with_borrow_mut(|runs| {
        if !crate::titleviews::runs(at, len, runs) {
            return not_in_place(len);
        }
        let Some(host) = crate::host::host() else {
            return not_in_place(len);
        };
        let mut sections = sections();
        for &(handle, offset, a, n) in runs.iter() {
            let Some(section) = sections.get_mut(&handle).filter(|s| s.whole) else {
                out.clear();
                return not_in_place(len);
            };
            let heap = section.heap.get_or_insert_with(|| match open(&host.device, handle) {
                Ok(heap) => {
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| tracing::info!("the fed graphics heap: copies read in place from the title's physical pages"));
                    Some(heap)
                }
                Err(error) => {
                    refused("a section could not be opened as a heap; its ranges go through upload memory", handle, &error);
                    None
                }
            });
            let Some(heap) = heap.clone() else {
                out.clear();
                return not_in_place(len);
            };
            let mut title = a;
            for (w, off, bytes, window) in windows_of(offset, n as u64, section.size) {
                let buffer = section.windows.entry(w).or_insert_with(|| match place(&host.device, &heap, w * WINDOW, window) {
                    Ok(buffer) => Some(buffer),
                    Err(error) => {
                        refused("a buffer could not be placed in a section's heap; its ranges go through upload memory", handle, &error);
                        None
                    }
                });
                let Some(buffer) = buffer.clone() else {
                    out.clear();
                    return not_in_place(len);
                };
                out.push(Source { at: title, len: bytes, buffer, offset: off });
                title += bytes as usize;
            }
            if title != a + n {
                out.clear();
                return not_in_place(len);
            }
        }
        true
    })
}

/// The driver refused: said four times at most.
fn refused(what: &str, handle: usize, error: &windows::core::Error) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) < 4 {
        tracing::warn!(section = format_args!("{handle:#x}"), %error, "the fed graphics heap: {what}");
    }
}

/// The frame-rate line's part (debug): per frame, ranges and KiB read in
/// place and through upload memory.
pub(crate) fn line(frames: f64) {
    let c: [f64; 4] = std::array::from_fn(|k| COUNTS[k].swap(0, Ordering::Relaxed) as f64 / frames);
    if tracing::enabled!(tracing::Level::DEBUG) && (c[0] > 0.0 || c[2] > 0.0) {
        tracing::debug!(
            "the fed graphics heap per frame: {:.1} ranges ({:.0} KiB) read in place, {:.1} ({:.0} KiB) through upload memory",
            c[0],
            c[1] / 1024.0,
            c[2],
            c[3] / 1024.0
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_cut_at_their_bounds() {
        let size = WINDOW + (32 << 20);
        let v: Vec<_> = windows_of(WINDOW - 4096, 8192, size).collect();
        assert_eq!(v, vec![(0, WINDOW - 4096, 4096, WINDOW), (1, 0, 4096, 32 << 20)]);
        let v: Vec<_> = windows_of(10, 20, size).collect();
        assert_eq!(v, vec![(0, 10, 20, WINDOW)]);
        let v: Vec<_> = windows_of(size - 100, 1000, size).collect();
        assert_eq!(v, vec![(1, (32 << 20) - 100, 100, 32 << 20)]);
        assert_eq!(windows_of(size, 10, size).count(), 0);
    }

    /// On the card: a section opened as a heap, buffers placed over two
    /// windows, and copies from them read the bytes as the CPU last wrote
    /// them before the copy ran.
    #[test]
    #[ignore = "needs a D3D12 device"]
    fn the_card_copies_from_a_section_in_place() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE, SEC_COMMIT, UnmapViewOfFile,
        };
        const N: u64 = 14 << 20;
        let size: u64 = WINDOW + (32 << 20);
        // SAFETY: a section, view, device and buffers of the test's own.
        unsafe {
            let handle =
                CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE | SEC_COMMIT, (size >> 32) as u32, size as u32, std::ptr::null());
            assert!(!handle.is_null());
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size as usize);
            assert!(!view.Value.is_null());
            let bytes = std::slice::from_raw_parts_mut(view.Value as *mut u8, size as usize);
            let pattern = |i: usize, salt: u8| (i as u8).wrapping_mul(31).wrapping_add(salt) ^ (i >> 12) as u8;
            for (i, b) in bytes.iter_mut().enumerate() {
                *b = pattern(i, 1);
            }
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            let device = device.unwrap();
            let heap = open(&device, handle as usize).expect("opened as a heap");
            let w0 = place(&device, &heap, 0, WINDOW).expect("window 0");
            let w1 = place(&device, &heap, WINDOW, size - WINDOW).expect("window 1");
            let buffer = |kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 2 * N,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                };
                let props = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
                let mut r: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut r).unwrap();
                r.unwrap()
            };
            let card = buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
            let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_COPY, ..Default::default() }).unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let list_of = |record: &dyn Fn(&ID3D12GraphicsCommandList)| {
                let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY).unwrap();
                let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &alloc, None).unwrap();
                record(&list);
                list.Close().unwrap();
                (alloc, list)
            };
            let run = |list: &ID3D12GraphicsCommandList, value: u64| {
                queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().unwrap())]);
                queue.Signal(&fence, value).unwrap();
                fence.SetEventOnCompletion(value, HANDLE::default()).unwrap();
            };
            let (a, b) = (WINDOW - N - 4096, 4096u64);
            let (_k1, first) = list_of(&|l| {
                l.CopyBufferRegion(&card, 0, &w0, a, N);
                l.CopyBufferRegion(&card, N, &w1, b, N);
            });
            // Written after the copies were recorded, before they run.
            for i in (a as usize..(a + N) as usize).chain((WINDOW + b) as usize..(WINDOW + b + N) as usize) {
                bytes[i] = pattern(i, 7);
            }
            run(&first, 1);
            let (_k2, second) = list_of(&|l| l.CopyBufferRegion(&back, 0, &card, 0, 2 * N));
            run(&second, 2);
            let mut p: *mut std::ffi::c_void = std::ptr::null_mut();
            back.Map(0, None, Some(&mut p)).unwrap();
            let got = std::slice::from_raw_parts(p as *const u8, (2 * N) as usize);
            assert!(got[..N as usize] == bytes[a as usize..(a + N) as usize], "window 0");
            assert!(got[N as usize..] == bytes[(WINDOW + b) as usize..(WINDOW + b + N) as usize], "window 1");
            back.Unmap(0, None);
            assert!(device.GetDeviceRemovedReason().is_ok());
            drop((w0, w1, heap));
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view.Value });
            CloseHandle(handle);
        }
    }
}
