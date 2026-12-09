//! Hot pure-CPU functions of the title replaced whole by Rust ones.
//!
//! The title is native x86-64; a few of its small, hottest functions
//! (locks, MPMC queues, hash lookups, allocators, LOD and culling helpers)
//! are replaced by Rust implementations of the same Windows x64 ABI. Each
//! target's first bytes are compared with the build's (accepting larp's own
//! TLS-load redirection) before a 5-byte `jmp rel32` to a tail-jump stub is
//! written over them; a target that differs is left alone. Only the known
//! build is touched, and all of it is placed before the title runs.
//!
//! The groups are installed in [`apply`]; the stub page is made execute-read
//! once they are placed.
//!
//! Ported from LarpCeption (larpalpatin/LarpCeption, `crates/larp-recomp`),
//! its default ("Mode 1") set: the groups that touch no GPU state.

#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub mod sync;

#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub mod alloc;

#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub mod lookup;

#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub mod lod;

#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub mod spatial;

#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub mod core_rt;

#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub mod jobs;

#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub mod stream_gc;

/// The build the targets are for.
pub const KNOWN_BLAKE3: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// What became of replacing one title function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecompStatus {
    /// Prologue matched and tail-jump detour installed.
    Done,
    /// The title's bytes at the target offset did not match (another build).
    Differs,
    /// Outside the image, out of reach, or Windows refused protection change.
    Failed(&'static str),
}

/// A target function in the title image to replace with a compiled Rust
/// function of matching Windows x64 ABI.
pub struct FunctionTarget {
    pub name: &'static str,
    pub offset: usize,
    pub prologue: &'static [u8],
    pub replacement: usize,
}

/// Builds a 14-byte zero-clobber indirect absolute tail jump:
/// `jmp qword ptr [rip + 0]` followed by the 64-bit destination address.
/// Preserves every GPR, XMM/YMM register, flag, and stack alignment.
pub fn tail_jump_stub(target: usize) -> [u8; 14] {
    let mut out = [0u8; 14];
    out[..6].copy_from_slice(&[0xff, 0x25, 0x00, 0x00, 0x00, 0x00]);
    out[6..14].copy_from_slice(&(target as u64).to_le_bytes());
    out
}

const STUBS_LEN: usize = 64 * 1024;
const TLS_LOAD_LEN: usize = 9;

fn is_tls_load(c: &[u8]) -> bool {
    if c.len() < TLS_LOAD_LEN {
        return false;
    }
    let rex = c[1];
    let reg = usize::from((c[3] >> 3) & 7) | if rex & 4 != 0 { 8 } else { 0 };
    c[0] == 0x65
        && (rex == 0x48 || rex == 0x4c)
        && c[2] == 0x8b
        && (c[3] & 0xc7) == 0x04
        && c[4] == 0x25
        && c[5..9] == [0x58, 0, 0, 0]
        && reg != 4
}

fn is_redirected_tls_load(c: &[u8]) -> bool {
    c.len() >= TLS_LOAD_LEN && c[0] == 0xe8 && c[5..9] == [0x0f, 0x1f, 0x40, 0x00]
}

fn same_code(live: &[u8], expected: &[u8]) -> bool {
    if live.len() != expected.len() {
        return false;
    }
    let mut i = 0;
    while i < expected.len() {
        if is_tls_load(&expected[i..])
            && (live[i..i + TLS_LOAD_LEN] == expected[i..i + TLS_LOAD_LEN]
                || is_redirected_tls_load(&live[i..]))
        {
            i += TLS_LOAD_LEN;
        } else if live[i] == expected[i] {
            i += 1;
        } else {
            return false;
        }
    }
    true
}

fn encode_jmp_rel32(from: usize, to: usize) -> Option<[u8; 5]> {
    let disp = (to as i128) - ((from + 5) as i128);
    let rel = i32::try_from(disp).ok()?;
    let mut out = [0xe9, 0, 0, 0, 0];
    out[1..5].copy_from_slice(&rel.to_le_bytes());
    Some(out)
}

#[cfg(windows)]
fn near_exec(near_addr: usize) -> Option<usize> {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
    let step: usize = 64 * 1024;
    let base = near_addr & !(step - 1);
    let max_dist: usize = 0x7000_0000;
    for d in (step..=max_dist).step_by(step) {
        for cand in [base.checked_sub(d), base.checked_add(d)].into_iter().flatten() {
            if cand < 0x1_0000 {
                continue;
            }
            // SAFETY: requesting a new RWX allocation at a candidate address.
            let p = unsafe { VirtualAlloc(cand as *const _, STUBS_LEN, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) };
            if !p.is_null() {
                return Some(p as usize);
            }
        }
    }
    None
}

#[cfg(windows)]
unsafe fn write_code_bytes(at: usize, bytes: &[u8]) -> Result<(), &'static str> {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut old: u32 = 0;
    // SAFETY: caller guarantees `[at, at + bytes.len())` is mapped title code and no thread executes it yet.
    if unsafe { VirtualProtect(at as *const _, bytes.len(), PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
        return Err("VirtualProtect failed");
    }
    // SAFETY: page is now writable and owned before title threads start.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len());
        let _ = FlushInstructionCache(GetCurrentProcess(), at as *const _, bytes.len());
        let _ = VirtualProtect(at as *const _, bytes.len(), old, &mut old);
    }
    Ok(())
}

/// Pool of executable stub memory allocated within ±2 GiB of the title image
/// so 5-byte `jmp rel32` detours always reach.
#[cfg(windows)]
pub(crate) struct DetourPool {
    base: usize,
    used: usize,
}

#[cfg(windows)]
impl DetourPool {
    pub(crate) fn new(near_addr: usize) -> Option<Self> {
        Some(Self { base: near_exec(near_addr)?, used: 0 })
    }

    /// Allocates 16-byte-aligned stub space and writes a `tail_jump_stub` to
    /// `replacement`, returning the stub address.
    pub(crate) fn emit_tail_jump(&mut self, replacement: usize) -> Option<usize> {
        let stub = tail_jump_stub(replacement);
        let align_len = stub.len().next_multiple_of(16);
        if self.used + align_len > STUBS_LEN {
            return None;
        }
        let addr = self.base + self.used;
        // SAFETY: `self.base` is RWX memory allocated by `near_exec`,
        // of length `STUBS_LEN`, exclusively owned by this pool before any
        // title thread executes.
        unsafe {
            std::ptr::copy_nonoverlapping(stub.as_ptr(), addr as *mut u8, stub.len());
        }
        self.used += align_len;
        Some(addr)
    }
}

/// Verifies `target.prologue` at `base + target.offset` without modifying
/// memory, accepting TLS-redirected `mov r64, gs:[0x58]` loads via
/// [`same_code`].
///
/// # Safety
/// The image of `size` bytes at `base` must be mapped and readable.
#[cfg(windows)]
pub(crate) unsafe fn verify_target(base: usize, size: usize, target: &FunctionTarget) -> RecompStatus {
    if target.prologue.len() < 5 {
        return RecompStatus::Failed("prologue signature shorter than 5-byte jump");
    }
    if target.offset.checked_add(target.prologue.len()).is_none_or(|end| end > size) {
        return RecompStatus::Failed("target prologue extends past mapped image");
    }
    // SAFETY: delegated to caller; range checked within `[base, base + size)`.
    let live = unsafe { std::slice::from_raw_parts((base + target.offset) as *const u8, target.prologue.len()) };
    if same_code(live, target.prologue) {
        RecompStatus::Done
    } else {
        RecompStatus::Differs
    }
}

/// Installs a 5-byte `jmp rel32` at `base + target.offset` targeting a
/// `tail_jump_stub` in `pool` that transfers control to `target.replacement`.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread executes
/// `base + target.offset` yet. `target.replacement` must point to a valid
/// `extern "win64"` function with matching ABI that does not unwind.
#[cfg(windows)]
pub(crate) unsafe fn install_detour(base: usize, size: usize, pool: &mut DetourPool, target: &FunctionTarget) -> RecompStatus {
    // SAFETY: delegated to caller.
    let verified = unsafe { verify_target(base, size, target) };
    if verified != RecompStatus::Done {
        return verified;
    }
    let at = base + target.offset;
    let Some(stub_addr) = pool.emit_tail_jump(target.replacement) else {
        return RecompStatus::Failed("no room in detour pool");
    };
    let Some(jump) = encode_jmp_rel32(at, stub_addr) else {
        return RecompStatus::Failed("detour stub out of rel32 reach");
    };
    // SAFETY: verified >= 5 bytes inside mapped image, no thread running yet.
    match unsafe { write_code_bytes(at, &jump) } {
        Ok(()) => RecompStatus::Done,
        Err(why) => RecompStatus::Failed(why),
    }
}


#[cfg(windows)]
impl DetourPool {
    /// Makes the stub page execute-read once every stub is written.
    fn seal(&self) {
        use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, VirtualProtect};
        let mut old = 0u32;
        // SAFETY: the pool's own page, fully written; no stub is written after this.
        unsafe { VirtualProtect(self.base as *const _, STUBS_LEN, PAGE_EXECUTE_READ, &mut old) };
    }
}

/// One group of replacements: its name, the count of its targets, and its
/// installer (which returns how many it replaced).
#[cfg(windows)]
type Group = (&'static str, usize, unsafe fn(usize, usize, &mut DetourPool) -> usize);

/// The groups placed, in order (later groups call into `sync`'s and
/// `alloc`'s replacements).
#[cfg(windows)]
const GROUPS: &[Group] = &[
    ("sync", 13, sync::apply),
    ("alloc", 14, alloc::apply),
    ("lookup", 8, lookup::apply),
    ("lod", 2, lod::apply),
    ("spatial", 2, spatial::apply),
    ("core_rt", 11, core_rt::apply),
    ("jobs", 2, jobs::apply),
    ("stream_gc", 3, stream_gc::apply),
    // GROUPS
];

/// Replaces every group's targets in the title image at `[base, base + size)`
/// of the known build; returns how many functions were replaced.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped for the life of the
/// process, larp's own hooks are placed already, and no title thread runs.
#[cfg(windows)]
pub unsafe fn apply(blake3_hex: &str, base: usize, size: usize) -> usize {
    if !blake3_hex.eq_ignore_ascii_case(KNOWN_BLAKE3) || GROUPS.is_empty() {
        return 0;
    }
    let Some(mut pool) = DetourPool::new(base) else {
        tracing::warn!("title functions in Rust: no stub page near the image; none replaced");
        return 0;
    };
    sync::init_base(base);
    alloc::init_base(base);
    let mut total = 0;
    for &(name, of, install) in GROUPS {
        // SAFETY: delegated to the caller.
        let n = unsafe { install(base, size, &mut pool) };
        tracing::info!("title functions in Rust [{name}]: {n} of {of} replaced");
        total += n;
    }
    pool.seal();
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_jump_stub_encoding() {
        let addr = 0x1122_3344_5566_7788usize;
        let stub = tail_jump_stub(addr);
        assert_eq!(&stub[..6], &[0xff, 0x25, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(u64::from_le_bytes(stub[6..14].try_into().unwrap()), addr as u64);
    }

    #[test]
    fn jmp_rel32_reaches_only_within_2_gib() {
        assert_eq!(encode_jmp_rel32(0x1000, 0x2000), Some([0xe9, 0xfb, 0x0f, 0, 0]));
        assert!(encode_jmp_rel32(0x1000, 0x1000 + (1 << 32)).is_none());
    }

    #[test]
    fn tls_redirected_prologue_still_matches() {
        // `mov rax, gs:[0x58]` as the build has it, and as larp's loader rewrites it.
        let expected = [0x65, 0x48, 0x8b, 0x04, 0x25, 0x58, 0, 0, 0, 0xc3];
        let redirected = [0xe8, 1, 2, 3, 4, 0x0f, 0x1f, 0x40, 0x00, 0xc3];
        assert!(same_code(&expected, &expected));
        assert!(same_code(&redirected, &expected));
        assert!(!same_code(&[0x90; 10], &expected));
    }

    #[cfg(windows)]
    #[test]
    fn detour_transfers_control_with_full_win64_abi() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};

        extern "win64" fn replacement(a: u64, b: u64, c: u64, d: u64) -> u64 {
            a.wrapping_mul(3).wrapping_add(b.wrapping_mul(5)).wrapping_add(c.wrapping_mul(7)).wrapping_add(d.wrapping_mul(11))
        }

        const ORIG: [u8; 16] = [0x48, 0x83, 0xec, 0x28, 0x31, 0xc0, 0x48, 0x83, 0xc4, 0x28, 0xc3, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc];
        // SAFETY: memory of ours, written, run and freed here.
        unsafe {
            let mem = VirtualAlloc(std::ptr::null(), 0x10000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
            assert!(!mem.is_null());
            let off = 0x1000usize;
            std::ptr::copy_nonoverlapping(ORIG.as_ptr(), mem.add(off), ORIG.len());
            let mut pool = DetourPool::new(mem as usize).expect("detour pool");
            let target = FunctionTarget { name: "test_fn", offset: off, prologue: &ORIG[..11], replacement: replacement as *const () as usize };
            assert_eq!(install_detour(mem as usize, 0x10000, &mut pool, &target), RecompStatus::Done);
            pool.seal();
            let f: extern "win64" fn(u64, u64, u64, u64) -> u64 = std::mem::transmute(mem.add(off));
            assert_eq!(f(2, 3, 5, 7), 2 * 3 + 3 * 5 + 5 * 7 + 7 * 11);
            assert_eq!(install_detour(mem as usize, 0x10000, &mut pool, &target), RecompStatus::Differs);
            VirtualFree(mem.cast(), 0, MEM_RELEASE);
        }
    }

    /// Every target's first bytes as the build has them, from the title's
    /// executable when it is found next to this checkout
    /// (`../game/game_scarlett_master.exe`); skipped without it.
    #[test]
    fn targets_match_the_known_build() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/game_scarlett_master.exe");
        let Ok(bytes) = std::fs::read(&path) else { return };
        let pe = u32::from_le_bytes(bytes[0x3c..0x40].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(bytes[pe + 6..pe + 8].try_into().unwrap()) as usize;
        let optional = u16::from_le_bytes(bytes[pe + 20..pe + 22].try_into().unwrap()) as usize;
        let at = pe + 24 + optional;
        let sections: Vec<(usize, usize, usize, usize)> = (0..count)
            .map(|i| {
                let s = &bytes[at + i * 40..at + (i + 1) * 40];
                let word = |o: usize| u32::from_le_bytes(s[o..o + 4].try_into().unwrap()) as usize;
                (word(12), word(8), word(20), word(16))
            })
            .collect();
        let at_rva = |rva: usize, len: usize| -> &[u8] {
            let &(va, _, raw, _) = sections.iter().find(|&&(va, vs, _, rs)| rva >= va && rva + len <= va + vs.max(rs)).expect("in a section");
            &bytes[raw + rva - va..raw + rva - va + len]
        };
        let targets: &[(&str, usize, &[u8])] = &[
            ("vic_CriticalSectionLock", sync::CRIT_SECTION_LOCK_RVA, sync::CRIT_SECTION_LOCK_PROLOGUE),
            ("SYNC_UnlockCriticalSection", sync::CRIT_SECTION_UNLOCK_RVA, sync::CRIT_SECTION_UNLOCK_PROLOGUE),
            ("vic_MpmcPriorityPop", sync::MPMC_PRIORITY_POP_RVA, sync::MPMC_PRIORITY_POP_PROLOGUE),
            ("SYNC_PushMpmcPriorityQueue", sync::MPMC_PRIORITY_PUSH_RVA, sync::MPMC_PRIORITY_PUSH_PROLOGUE),
            ("vic_MpmcDrainQueue", sync::MPMC_DRAIN_QUEUE_RVA, sync::MPMC_DRAIN_QUEUE_PROLOGUE),
            ("vic_MarkStreamingBit", sync::MARK_STREAMING_BIT_RVA, sync::MARK_STREAMING_BIT_PROLOGUE),
            ("vic_MarkStreamingBitRaw", sync::MARK_STREAMING_RAW_RVA, sync::MARK_STREAMING_RAW_PROLOGUE),
            ("SYNC_AcquireRwLockRead", sync::RWLOCK_ACQ_READ_RVA, sync::RWLOCK_ACQ_READ_PROLOGUE),
            ("SYNC_AcquireRwLockWrite", sync::RWLOCK_ACQ_WRITE_RVA, sync::RWLOCK_ACQ_WRITE_PROLOGUE),
            ("SYNC_UnlockRwLockRead", sync::RWLOCK_REL_READ_RVA, sync::RWLOCK_REL_READ_PROLOGUE),
            ("SYNC_UnlockRwLockWrite", sync::RWLOCK_REL_WRITE_RVA, sync::RWLOCK_REL_WRITE_PROLOGUE),
            ("SYNC_ReleaseSharedRwLockDirect", sync::RWLOCK_REL_SHARED_DIRECT_RVA, sync::RWLOCK_REL_SHARED_DIRECT_PROLOGUE),
            ("D3D12_WaitGfxFlushSyncSignal", sync::WAIT_GFX_FLUSH_RVA, sync::WAIT_GFX_FLUSH_PROLOGUE),
            ("vic_AllocLcmBump", alloc::ALLOC_LCM_BUMP_RVA, alloc::ALLOC_LCM_BUMP_PROLOGUE),
            ("vic_AlignDownRel", alloc::ALIGN_DOWN_REL_RVA, alloc::ALIGN_DOWN_REL_PROLOGUE),
            ("vic_AlignUpRel", alloc::ALIGN_UP_REL_RVA, alloc::ALIGN_UP_REL_PROLOGUE),
            ("MEM_FlushCpuCacheRangeClwb", alloc::FLUSH_CPU_CACHE_CLWB_RVA, alloc::FLUSH_CPU_CACHE_CLWB_PROLOGUE),
            ("GFX_FlushVideoDecoderPlanesClwb", alloc::FLUSH_VIDEO_PLANES_CLWB_RVA, alloc::FLUSH_VIDEO_PLANES_CLWB_PROLOGUE),
            ("GFX_FillBufferNonTemporal0xFF", alloc::FILL_BUFFER_NT_0XFF_RVA, alloc::FILL_BUFFER_NT_0XFF_PROLOGUE),
            ("AUDIO_ZeroBuffer1024NonTemporal", alloc::ZERO_BUFFER_1024_NT_RVA, alloc::ZERO_BUFFER_1024_NT_PROLOGUE),
            ("MEM_SetTlsAllocator", alloc::SET_TLS_ALLOCATOR_RVA, alloc::SET_TLS_ALLOCATOR_PROLOGUE),
            ("MEM_PushScopedTlsAllocator", alloc::PUSH_SCOPED_TLS_ALLOC_RVA, alloc::PUSH_SCOPED_TLS_ALLOC_PROLOGUE),
            ("MEM_AllocEngineAligned", alloc::ALLOC_ENGINE_ALIGNED_RVA, alloc::ALLOC_ENGINE_ALIGNED_PROLOGUE),
            ("MEM_FreeEngineBlockDirect", alloc::FREE_ENGINE_BLOCK_DIRECT_RVA, alloc::FREE_ENGINE_BLOCK_DIRECT_PROLOGUE),
            ("MEM_PushScopedMemTypeHeap", alloc::PUSH_SCOPED_MEM_TYPE_HEAP_RVA, alloc::PUSH_SCOPED_MEM_TYPE_HEAP_PROLOGUE),
            ("MEM_PushDefaultHeapTlsScope", alloc::PUSH_DEFAULT_HEAP_TLS_SCOPE_RVA, alloc::PUSH_DEFAULT_HEAP_TLS_SCOPE_PROLOGUE),
            ("MEM_PopDefaultHeapTlsScope", alloc::POP_DEFAULT_HEAP_TLS_SCOPE_RVA, alloc::POP_DEFAULT_HEAP_TLS_SCOPE_PROLOGUE),
            ("vic_LookupShaderParamSet", lookup::LOOKUP_SHADER_PARAM_RVA, lookup::LOOKUP_SHADER_PARAM_PROLOGUE),
            ("vic_OpenHashLookupU32", lookup::OPEN_HASH_LOOKUP_U32_RVA, lookup::OPEN_HASH_LOOKUP_U32_PROLOGUE),
            ("HASH_FindNextPrimeTableSize", lookup::FIND_NEXT_PRIME_RVA, lookup::FIND_NEXT_PRIME_PROLOGUE),
            ("HASH_LookupChainedMapU32", lookup::LOOKUP_CHAINED_MAP_U32_RVA, lookup::LOOKUP_CHAINED_MAP_U32_PROLOGUE),
            ("HASH_LookupGlobalChainedMapU64", lookup::LOOKUP_GLOBAL_CHAINED_U64_RVA, lookup::LOOKUP_GLOBAL_CHAINED_U64_PROLOGUE),
            ("HASH_FindKeyInChainedTables", lookup::FIND_KEY_IN_CHAINED_TABLES_RVA, lookup::FIND_KEY_IN_CHAINED_TABLES_PROLOGUE),
            ("HASH_Murmur3LookupU16", lookup::MURMUR3_LOOKUP_U16_RVA, lookup::MURMUR3_LOOKUP_U16_PROLOGUE),
            ("HASH_Murmur3LockedLookupPtr", lookup::MURMUR3_LOCKED_LOOKUP_PTR_RVA, lookup::MURMUR3_LOCKED_LOOKUP_PTR_PROLOGUE),
            ("vic_ComputeLodScale", lod::COMPUTE_LOD_SCALE_RVA, lod::COMPUTE_LOD_SCALE_PROLOGUE),
            ("vic_GetLodMultipliers", lod::GET_LOD_MULTIPLIERS_RVA, lod::GET_LOD_MULTIPLIERS_PROLOGUE),
            ("vic_SpatialRadiusCullAvx2", spatial::SPATIAL_RADIUS_CULL_RVA, spatial::SPATIAL_RADIUS_CULL_PROLOGUE),
            ("CULL_AdvanceSpatialGridIterator", spatial::ADVANCE_SPATIAL_GRID_ITER_RVA, spatial::ADVANCE_SPATIAL_GRID_ITER_PROLOGUE),
            ("RAGE_SetTlsBitsetPlaneFlags", core_rt::SET_TLS_BITSET_PLANE_FLAGS_RVA, core_rt::SET_TLS_BITSET_PLANE_FLAGS_PROLOGUE),
            ("RAGE_PushAndCopyFivePlaneBitset", core_rt::PUSH_AND_COPY_FIVE_PLANE_BITSET_RVA, core_rt::PUSH_AND_COPY_FIVE_PLANE_BITSET_PROLOGUE),
            ("RAGE_ClearFivePlaneBitsetArray", core_rt::CLEAR_FIVE_PLANE_BITSET_ARRAY_RVA, core_rt::CLEAR_FIVE_PLANE_BITSET_ARRAY_PROLOGUE),
            ("RAGE_SetTlsSecondaryBitsetFlags", core_rt::SET_TLS_SECONDARY_BITSET_FLAGS_RVA, core_rt::SET_TLS_SECONDARY_BITSET_FLAGS_PROLOGUE),
            ("RAGE_CopyCStringBounded", core_rt::COPY_CSTRING_BOUNDED_RVA, core_rt::COPY_CSTRING_BOUNDED_PROLOGUE),
            ("PED_FindActiveTaskInTree", core_rt::PED_FIND_ACTIVE_TASK_IN_TREE_RVA, core_rt::PED_FIND_ACTIVE_TASK_IN_TREE_PROLOGUE),
            ("AI_SearchTaskTreeDfsByType", core_rt::AI_SEARCH_TASK_TREE_DFS_RVA, core_rt::AI_SEARCH_TASK_TREE_DFS_PROLOGUE),
            ("ANIM_CheckClipStateActiveDispatch", core_rt::ANIM_CHECK_CLIP_ACTIVE_DISPATCH_RVA, core_rt::ANIM_CHECK_CLIP_ACTIVE_DISPATCH_PROLOGUE),
            ("ANIM_CheckClipStateActiveBase", core_rt::ANIM_CHECK_CLIP_ACTIVE_BASE_RVA, core_rt::ANIM_CHECK_CLIP_ACTIVE_BASE_PROLOGUE),
            ("RAGE_UnlinkPoolListNode", core_rt::UNLINK_POOL_LIST_NODE_RVA, core_rt::UNLINK_POOL_LIST_NODE_PROLOGUE),
            ("RAGE_AddWeakRefNodeToObject", core_rt::ADD_WEAK_REF_NODE_TO_OBJECT_RVA, core_rt::ADD_WEAK_REF_NODE_TO_OBJECT_PROLOGUE),
            ("JOB_AllocDependencySlotRing", jobs::ALLOC_DEPENDENCY_SLOT_RING_RVA, jobs::ALLOC_DEPENDENCY_SLOT_RING_PROLOGUE),
            ("JOB_EnqueueLockFreeNode16", jobs::ENQUEUE_LOCK_FREE_NODE16_RVA, jobs::ENQUEUE_LOCK_FREE_NODE16_PROLOGUE),
            ("STREAM_FindOrCreateResourceSlot", stream_gc::STREAM_FIND_OR_CREATE_SLOT_RVA, stream_gc::STREAM_FIND_OR_CREATE_SLOT_PROLOGUE),
            ("SCR_ReleaseGcHandle", stream_gc::SCR_RELEASE_GC_HANDLE_RVA, stream_gc::SCR_RELEASE_GC_HANDLE_PROLOGUE),
            ("SCR_FlushDeferredGcHandles", stream_gc::SCR_FLUSH_DEFERRED_GC_HANDLES_RVA, stream_gc::SCR_FLUSH_DEFERRED_GC_HANDLES_PROLOGUE),
            // TARGETS
        ];
        for &(name, rva, expected) in targets {
            assert_eq!(at_rva(rva, expected.len()), expected, "{name} at {rva:#x}");
        }
    }
}
