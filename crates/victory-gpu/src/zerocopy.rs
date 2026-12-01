//! Zero copy (`VICTORY_ZERO_COPY=1`; off by default, and nothing at all
//! where the device has no GPU upload heaps): title pools the CPU writes
//! and shaders read live in the card's memory, mapped for the CPU through a
//! resizable BAR, so their host copies are the title's own bytes and nothing
//! is copied either way.
//!
//! D3D12 cannot map a heap at an address of our choosing (`Map` gives the
//! driver's address; no placed mapping exists as Vulkan's
//! `VK_EXT_map_memory_placed`), and the card's pages cannot be a view of a
//! section (`MapViewOfFile3` takes pagefile sections only). So the pool is
//! made where the driver maps it: when the title reserves a pool whose
//! address it leaves to us (`XMemVirtualAlloc` with no base), the runtime
//! hands it the mapped address of a buffer in a GPU upload heap
//! ([`alloc`]) instead of memory of its own, if that address meets what the
//! title asked of it (bits, alignment). Every host copy asked for inside
//! such a pool is then that buffer, shaped as an in-place copy
//! ([`place_for`], `Shadow::placed`): its refresh copies nothing, nothing
//! guards or write-watches it, and what shaders write lands in title memory.
//!
//! Pools (re\R2-memoria.md, R6): `arena` is the private arena i2 (#3,
//! 1,277 MB, flags 0x283, committed at once, 22 MB/frame written by the CPU);
//! `pool` the pool of 64 KiB blocks (#367, 1,791 MB, a placeholder with
//! flags 0x23 the title maps physical pages into: the runtime copies a page
//! in when it is mapped there and out when it goes, see `victory_hle`'s
//! xmem). The heap of 32 bits (#8) cannot be had: its addresses must be
//! below 4 GiB and the driver's mapping is not.
//!
//! The CPU reads write-combined memory slowly (uncached reads over the
//! bus): a pool the title reads a lot would be slower here. Each pool can be
//! left out (`VICTORY_ZERO_COPY_POOLS`).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

const K64: u64 = 64 << 10;
const MIB: u64 = 1 << 20;

/// The kinds of title pools zero copy can take.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pool {
    /// Private memory committed at once (arena i2, #3).
    Arena,
    /// A placeholder of 64 KiB pages for physical pages (#367).
    Pages,
    /// The heap of 32 bits (#8): a placeholder of 64 KiB pages below 4 GiB.
    Heap32,
}

impl Pool {
    /// Whether the title maps physical pages into it.
    pub fn physical(self) -> bool {
        self != Pool::Arena
    }
}

impl Pool {
    fn name(self) -> &'static str {
        match self {
            Pool::Arena => "arena",
            Pool::Pages => "pool",
            Pool::Heap32 => "32-bit heap",
        }
    }
}

/// What the title asked for, as `XMemVirtualAlloc` sees it.
#[derive(Clone, Copy, Debug)]
pub struct Ask {
    pub size: u64,
    /// The XMem flags (the u64 argument).
    pub flags: u64,
    /// Committed at once (else a placeholder of 64 KiB pages).
    pub commit: bool,
    /// The title's address limits, first and last byte.
    pub lowest: u64,
    pub highest: u64,
    /// The alignment asked for (0: the host's 64 KiB).
    pub align: u64,
}

/// The switches, read once.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Config {
    pub on: bool,
    pub arena: bool,
    pub pages: bool,
    pub heap32: bool,
    /// The most bytes of the card's memory pools may take.
    pub most: u64,
    /// Addresses above the title's limit are taken (`VICTORY_ZERO_COPY_HIGH=1`).
    pub high: bool,
    /// `VICTORY_L0_POOLS` (`arena`, `heap32`; `+`, `,`, `;` or spaces
    /// between): pools made of the driver's heaps in the PC's memory, CPU
    /// pages write-back (cached), memory pool L0 ([`make`]), whatever
    /// `VICTORY_ZERO_COPY` says. Before a GPU upload heap for the same pool.
    pub l0_arena: bool,
    pub l0_heap32: bool,
}

impl Config {
    fn from(on: Option<&str>, pools: Option<&str>, most: Option<&str>, high: Option<&str>) -> Config {
        let on = on.is_some_and(|v| v.trim() == "1");
        let pools = pools.map(str::to_ascii_lowercase);
        // Unset: the pool alone. The arena holds the title's render targets
        // and textures, and with it in the card's memory the title never
        // reaches the world (runs zc-arena, 56b87063): only when named.
        let listed = |name: &str| pools.as_deref().is_some_and(|p| p.split([',', ' ', ';', '+']).any(|w| w == name));
        Config {
            on,
            arena: on && listed("arena"),
            pages: on && (pools.is_none() || listed("pool")),
            // Only when named until measured in the title.
            heap32: on && listed("heap32"),
            most: most.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(3200) * MIB,
            high: high.is_some_and(|v| v.trim() == "1"),
            l0_arena: false,
            l0_heap32: false,
        }
    }

    /// With `VICTORY_L0_POOLS` as `l0`.
    fn with_l0(mut self, l0: Option<&str>) -> Config {
        let l0 = l0.map(str::to_ascii_lowercase);
        let listed = |name: &str| l0.as_deref().is_some_and(|p| p.split([',', ' ', ';', '+']).any(|w| w.trim() == name));
        self.l0_arena = listed("arena");
        self.l0_heap32 = listed("heap32");
        self
    }

    /// Whether anything here is on (zero copy, or a pool in L0 heaps).
    pub(crate) fn any(&self) -> bool {
        self.on || self.l0_arena || self.l0_heap32
    }

    /// Whether `pool` is made of L0 heaps ([`make`]).
    pub(crate) fn l0(&self, pool: Pool) -> bool {
        match pool {
            Pool::Arena => self.l0_arena,
            Pool::Heap32 => self.l0_heap32,
            Pool::Pages => false,
        }
    }
}

pub(crate) fn config() -> Config {
    static CONFIG: std::sync::OnceLock<Config> = std::sync::OnceLock::new();
    *CONFIG.get_or_init(|| {
        let var = |name| std::env::var(name).ok();
        Config::from(
            var("VICTORY_ZERO_COPY").as_deref(),
            var("VICTORY_ZERO_COPY_POOLS").as_deref(),
            var("VICTORY_ZERO_COPY_MB").as_deref(),
            var("VICTORY_ZERO_COPY_HIGH").as_deref(),
        )
        .with_l0(var("VICTORY_L0_POOLS").as_deref())
    })
}

/// Which pool, if any, an allocation is ([`Config`] says which may be
/// taken). By the flags and size the title gives each (R2 table a): the
/// arena i2 alone has flags 0x283 (i0, i4, i5 have 0x183); the pool of
/// 64 KiB blocks has 0x23 as the resource arena i7 (#10, 3,977 MB) does, and
/// is told from it by its size; the heap of 32 bits (#8, 185 MB) has 0x7.
/// `taken`: bytes pools hold in the card's memory so far (L0 pools hold
/// none).
pub(crate) fn pick(config: &Config, ask: &Ask, taken: u64) -> Option<Pool> {
    if !config.any() {
        return None;
    }
    let low = ask.highest <= u32::MAX as u64;
    let pool = match (ask.commit, ask.flags & 0xfff) {
        (false, 0x7) if low && (config.heap32 || config.l0_heap32) && (64 * MIB..=512 * MIB).contains(&ask.size) => Pool::Heap32,
        _ if low => return None,
        (true, 0x283) if (config.arena || config.l0_arena) && ask.size >= 64 * MIB => Pool::Arena,
        (false, 0x23) if config.pages && (1024 * MIB..=2048 * MIB).contains(&ask.size) => Pool::Pages,
        _ => return None,
    };
    (config.l0(pool) || taken + ask.size <= config.most).then_some(pool)
}

/// Where a pool starts in a buffer mapped at `mapped` and how many bytes the
/// buffer needs, for `size` bytes aligned to `align` (0: 64 KiB): the
/// buffer is made bigger by the alignment when the mapping may not meet it.
#[cfg(test)]
pub(crate) fn aligned(mapped: u64, align: u64) -> u64 {
    let align = align.max(K64);
    mapped.next_multiple_of(align)
}

/// Bytes the buffer is made with for a pool of `size` aligned to `align`.
#[cfg(test)]
pub(crate) fn buffer_bytes(size: u64, align: u64) -> u64 {
    let align = align.max(K64);
    size.next_multiple_of(K64) + if align > K64 { align } else { 0 }
}

/// Whether a pool at `base` of `size` bytes meets the title's limits.
#[cfg(test)]
pub(crate) fn within(base: u64, size: u64, ask: &Ask, high: bool) -> bool {
    base >= ask.lowest && (high || base.checked_add(size - 1).is_some_and(|last| last <= ask.highest))
}

/// A pool in the card's memory.
struct Region {
    /// Its first title address and bytes.
    base: u64,
    size: u64,
    pool: Pool,
    heap: ID3D12Heap,
    buffer: ID3D12Resource,
    /// The buffer's host GPU address at `base`.
    gpu: u64,
    /// Bytes from the buffer's first byte to `base`.
    lead: u64,
    /// A heap in the PC's memory (L0, write-back), else a GPU upload heap.
    l0: bool,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Region {}

static REGIONS: Mutex<Vec<Region>> = Mutex::new(Vec::new());
/// Bytes taken by pools.
static TAKEN: AtomicU64 = AtomicU64::new(0);
/// Per frame: refreshes of copies in pools (nothing copied) and their bytes;
/// copies placed there; asks turned down (no device heaps, out of range,
/// host refusal).
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
const SERVED: usize = 0;
const SERVED_BYTES: usize = 1;
const PLACED: usize = 2;
const PLACED_BYTES: usize = 3;
const REFUSED: usize = 4;

/// The most bytes of one GPU upload heap (`VICTORY_ZERO_COPY_CHUNK_MB`,
/// 1024 by default). On the RTX 4060 (test
/// `shaders_in_upload_memory_against_ordinary_memory`) shaders read and
/// write a heap of up to 1,280 MiB as fast as the card's ordinary memory,
/// and one of 1,536 MiB 11 to 84 times slower (PCIe speed: the driver
/// keeps a heap that big out of the card): with the pool of 1,790 MB in
/// one heap the title's lists took 180 ms instead of 86 (run gt-pool). A
/// pool is made of heaps of at most this many bytes, mapped one after
/// the other ([`make_at`]).
fn chunk_most() -> u64 {
    static MOST: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| std::env::var("VICTORY_ZERO_COPY_CHUNK_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(1024).max(64) * MIB)
}

/// The heaps a pool of `size` bytes is made of: as few as [`chunk_most`]
/// allows, of equal sizes on 64 KiB lines (the last takes the rest).
pub(crate) fn chunks(size: u64, most: u64) -> Vec<u64> {
    let size = size.next_multiple_of(K64);
    let n = size.div_ceil(most.max(K64));
    let each = (size / n).next_multiple_of(K64);
    let mut left = size;
    let mut out = Vec::new();
    while left > 0 {
        let c = each.min(left);
        out.push(c);
        left -= c;
    }
    out
}

/// Whether the title's allocation is to be a pool in the card's memory and,
/// if so, its address (committed, read-write, zeroed). `None` leaves the
/// caller to allocate as before. Makes the host device if there is none
/// yet.
pub fn alloc(ask: Ask) -> Option<(usize, Pool)> {
    let config = config();
    let pool = pick(&config, &ask, CARD.load(Ordering::Relaxed))?;
    let l0 = config.l0(pool);
    let refuse = |why: &str| {
        COUNTS[REFUSED].fetch_add(1, Ordering::Relaxed);
        if l0 {
            tracing::warn!(pool = pool.name(), size_mb = ask.size >> 20, "L0 pool not active (VICTORY_L0_POOLS): {why}; it stays the title's own memory, on the copy path");
        } else {
            tracing::warn!(pool = pool.name(), size_mb = ask.size >> 20, "zero copy not active for this pool: {why}; it stays in the PC's memory");
        }
        None
    };
    let Some(host) = crate::host::host() else { return refuse("no host device") };
    if !l0 && !host.gpu_upload() {
        return refuse("the device has no GPU upload heaps (resizable BAR off?)");
    }
    if l0 {
        return alloc_l0(&host.device, ask, pool, &refuse);
    }
    // The driver maps a heap where the kernel finds room, above the title's
    // 40 bits (runs zc-on: 0x2aa21400000), where the title does not run
    // (runs zc-high: never the world). So the pool's addresses are chosen in
    // the title's range and each heap is made while all other free address
    // space is reserved ([`make_at`]).
    let highest = if config.high { u64::MAX } else { ask.highest };
    let total = ask.size.next_multiple_of(K64);
    // `VICTORY_ZERO_COPY_CARD_MB`: only that much of the pool in the card's
    // memory, the rest ordinary memory of the PC's on the copy path.
    let part = split(total, card_part(), card_high());
    let sizes = chunks(part.card_len, chunk_most());
    let Some(base) = room(&free_regions(), ask.lowest, highest, total, ask.align) else {
        return refuse(&format!("no free room of {} MB in the title's addresses", total >> 20));
    };
    // The PC's part first (one reservation, so the heaps' fences keep its
    // room), committed and write-watched as the title's other memory is.
    if part.pc_len > 0 && !pc_part(base + part.pc_at, part.pc_len) {
        return refuse("the PC's part of the pool could not be had at its address");
    }
    let made = match make_at(&host.device, base + part.card_at, &sizes, false) {
        Ok(made) => made,
        Err(why) => {
            if part.pc_len > 0 {
                free_pc_part(base + part.pc_at);
            }
            return refuse(&why);
        }
    };
    let taken = TAKEN.fetch_add(ask.size, Ordering::Relaxed) + ask.size;
    CARD.fetch_add(part.card_len, Ordering::Relaxed);
    if part.pc_len > 0 {
        PC_PARTS.lock().unwrap_or_else(|e| e.into_inner()).push((base + part.pc_at, part.pc_len));
        tracing::info!(
            "zero copy: {} MB of the pool at {:#x} in the card's memory, {} MB at {:#x} in the PC's on the copy path (VICTORY_ZERO_COPY_CARD_MB)",
            part.card_len >> 20,
            base + part.card_at,
            part.pc_len >> 20,
            base + part.pc_at
        );
    }
    let mut regions = REGIONS.lock().unwrap_or_else(|e| e.into_inner());
    let mut at = base + part.card_at;
    for (heap, buffer, size) in made {
        // SAFETY: a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        crate::host::name(&buffer, || format!("title {} {at:#x}+{size:#x} in a GPU upload heap (zero copy)", pool.name()));
        regions.push(Region { base: at, size, pool, heap, buffer, gpu, lead: 0, l0: false });
        at += size;
    }
    POOLS.lock().unwrap_or_else(|e| e.into_inner()).push((base, total));
    tracing::info!(
        "zero copy active (VICTORY_ZERO_COPY=1): title {} of {} MB at {base:#x} is in the card's memory ({} GPU upload heaps of at most {} MB, one after the other); {} MB in pools so far, of {} MB allowed",
        pool.name(),
        ask.size >> 20,
        sizes.len(),
        chunk_most() >> 20,
        taken >> 20,
        config.most >> 20
    );
    Some((base as usize, pool))
}

/// [`alloc`] for a pool of L0 heaps (`VICTORY_L0_POOLS`): the title's
/// memory is the driver's, in the PC's memory with cached CPU pages, at the
/// address the title would have had (room found in its limits, each heap
/// made while the rest of the free address space is fenced off), so every
/// host copy inside it is the memory itself ([`place_for`]): no refresh, no
/// write watching or guards for its buffers, no copy back of what shaders
/// write, and the CPU reads it at the speed of ordinary memory (textures
/// that live there keep their path). The heaps allow write watching, so
/// what asks the kernel what the title wrote (textures) still can.
fn alloc_l0(device: &ID3D12Device, ask: Ask, pool: Pool, refuse: &dyn Fn(&str) -> Option<(usize, Pool)>) -> Option<(usize, Pool)> {
    let total = ask.size.next_multiple_of(K64);
    let sizes = chunks(total, chunk_most());
    let Some(base) = room(&free_regions(), ask.lowest, ask.highest, total, ask.align) else {
        return refuse(&format!("no free room of {} MB in the title's addresses ({:#x}..={:#x})", total >> 20, ask.lowest, ask.highest));
    };
    let made = match make_at(device, base, &sizes, true) {
        Ok(made) => made,
        Err(why) => return refuse(&why),
    };
    TAKEN.fetch_add(ask.size, Ordering::Relaxed);
    let mut regions = REGIONS.lock().unwrap_or_else(|e| e.into_inner());
    let mut at = base;
    for (heap, buffer, size) in made {
        // SAFETY: a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        crate::host::name(&buffer, || format!("title {} {at:#x}+{size:#x} in an L0 heap (VICTORY_L0_POOLS)", pool.name()));
        regions.push(Region { base: at, size, pool, heap, buffer, gpu, lead: 0, l0: true });
        at += size;
    }
    drop(regions);
    POOLS.lock().unwrap_or_else(|e| e.into_inner()).push((base, total));
    tracing::info!(
        "L0 pool active (VICTORY_L0_POOLS): title {} of {} MB at {base:#x}..{:#x} is the driver's memory in the PC's (write-back, L0, {} heaps of at most {} MB one after the other): its host copies are the memory itself",
        pool.name(),
        ask.size >> 20,
        base + total,
        sizes.len(),
        chunk_most() >> 20
    );
    Some((base as usize, pool))
}

/// Pools whole (their heaps are in [`REGIONS`]), first address and bytes.
static POOLS: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
/// The parts of pools left in the PC's memory (`VICTORY_ZERO_COPY_CARD_MB`).
static PC_PARTS: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
/// Bytes of pools in the card's memory.
static CARD: AtomicU64 = AtomicU64::new(0);

/// `VICTORY_ZERO_COPY_CARD_MB=N`: of a pool, only N MB (on 64 KiB lines)
/// go to the card's memory; unset: all of it, as before. The pool of 64 KiB
/// blocks takes 1,791 MB of an 8 GB card whose hot set is ~42 MB a frame
/// (re R2/R6), and texture copies were then refused for room.
fn card_part() -> u64 {
    static MOST: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| {
        std::env::var("VICTORY_ZERO_COPY_CARD_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).map_or(u64::MAX, |mb| (mb * MIB).max(K64))
    })
}

/// `VICTORY_ZERO_COPY_CARD_AT=high`: the card's part is the pool's top;
/// unset or `low`: its bottom.
fn card_high() -> bool {
    static HIGH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HIGH.get_or_init(|| std::env::var("VICTORY_ZERO_COPY_CARD_AT").is_ok_and(|v| v.trim().eq_ignore_ascii_case("high")))
}

/// Where a pool of `total` bytes (on 64 KiB lines) is split between the
/// card (at most `card_most` bytes) and the PC: offsets and bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Split {
    pub card_at: u64,
    pub card_len: u64,
    pub pc_at: u64,
    pub pc_len: u64,
}

pub(crate) fn split(total: u64, card_most: u64, high: bool) -> Split {
    let card_len = (card_most & !(K64 - 1)).max(K64).min(total);
    let pc_len = total - card_len;
    if high {
        Split { card_at: pc_len, card_len, pc_at: 0, pc_len }
    } else {
        Split { card_at: 0, card_len, pc_at: card_len, pc_len }
    }
}

/// Ordinary memory at `[at, at + len)`, committed, read-write and
/// write-watched (as `victory_hle`'s xmem makes the title's).
fn pc_part(at: u64, len: u64) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
    const MEM_WRITE_WATCH: u32 = 0x0020_0000;
    // SAFETY: an allocation of free address space at a chosen address.
    let p = unsafe { VirtualAlloc(at as *const _, len as usize, MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH, PAGE_READWRITE) };
    p as u64 == at
}

fn free_pc_part(at: u64) {
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
    // SAFETY: our own allocation, made by `pc_part`.
    unsafe { VirtualFree(at as *mut _, 0, MEM_RELEASE) };
}

/// Bytes of pools in the card's memory and in the PC's.
pub(crate) fn card_and_pc() -> (u64, u64) {
    let pc = PC_PARTS.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|p| p.1).sum();
    (CARD.load(Ordering::Relaxed), pc)
}

/// The process's free address space, as (first, end) in address order.
fn free_regions() -> Vec<(u64, u64)> {
    use windows_sys::Win32::System::Memory::{MEM_FREE, MEMORY_BASIC_INFORMATION, VirtualQuery};
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
    let mut info = SYSTEM_INFO::default();
    // SAFETY: fills the structure.
    unsafe { GetSystemInfo(&mut info) };
    let (mut at, top) = (info.lpMinimumApplicationAddress as u64, info.lpMaximumApplicationAddress as u64 + 1);
    let mut free = Vec::new();
    while at < top {
        let mut m = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: a query of our own address space.
        if unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) } == 0 {
            break;
        }
        let (base, end) = (m.BaseAddress as u64, m.BaseAddress as u64 + m.RegionSize as u64);
        if m.State == MEM_FREE {
            free.push((base, end));
        }
        at = end.max(at + K64);
    }
    free
}

/// Where `total` bytes fit in free space inside `[lowest, highest]`: at
/// the top of the highest free region that holds them, on a line of
/// `align` (64 KiB at least), as the kernel itself places big mappings.
pub(crate) fn room(free: &[(u64, u64)], lowest: u64, highest: u64, total: u64, align: u64) -> Option<u64> {
    let align = align.max(K64);
    free.iter().rev().find_map(|&(base, end)| {
        let lo = base.max(lowest).next_multiple_of(align);
        let hi = end.min(highest.saturating_add(1));
        let at = hi.checked_sub(total)? & !(align - 1);
        (at >= lo).then_some(at)
    })
}

/// The parts of free space `[base, end)` outside every `keep` range, on
/// 64 KiB lines (a reservation starts on one; a smaller end stays free).
pub(crate) fn outside_of(base: u64, end: u64, keep: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut keep: Vec<(u64, u64)> = keep.iter().copied().filter(|&(a, b)| b > base && a < end).collect();
    keep.sort_unstable();
    let mut parts = Vec::new();
    let mut part = |from: u64, to: u64| {
        let (from, to) = (from.next_multiple_of(K64), to & !(K64 - 1));
        if to > from {
            parts.push((from, to - from));
        }
    };
    let mut at = base;
    for (a, b) in keep {
        part(at, a.max(at));
        at = at.max(b);
    }
    part(at, end);
    parts
}

/// Free space left free beside the heap's own room while all else is
/// reserved, for what the runtime and the driver allocate meanwhile: the
/// lowest free `bytes` at least 64 KiB away from `hole` (so the two are not
/// one room where the heap could land elsewhere), and smaller than any heap.
pub(crate) fn slack(free: &[(u64, u64)], hole: (u64, u64), bytes: u64) -> Option<(u64, u64)> {
    let (near_lo, near_hi) = (hole.0.saturating_sub(K64), hole.1 + K64);
    free.iter().find_map(|&(base, end)| {
        for (from, to) in [(base, end.min(near_lo)), (base.max(near_hi), end)] {
            let from = from.next_multiple_of(K64);
            if to > from && to - from >= bytes {
                return Some((from, from + bytes));
            }
        }
        None
    })
}

/// The free address space outside `keep`, reserved (no commit) until
/// dropped: a mapping made meanwhile can only land in `keep`. Other threads
/// allocating meanwhile get addresses there too; it lasts as long as making
/// one heap.
pub(crate) struct Fence(Vec<usize>);

impl Fence {
    pub(crate) fn keeping(free: &[(u64, u64)], keep: &[(u64, u64)]) -> Fence {
        use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc};
        let mut held = Vec::new();
        for &(base, end) in free {
            for (from, len) in outside_of(base, end, keep) {
                // SAFETY: a reservation of free address space, released on drop.
                let p = unsafe { VirtualAlloc(from as *const _, len as usize, MEM_RESERVE, PAGE_NOACCESS) };
                if !p.is_null() {
                    held.push(p as usize);
                }
            }
        }
        Fence(held)
    }

    /// Reservations held.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
        for &p in &self.0 {
            // SAFETY: our reservation.
            unsafe { VirtualFree(p as *mut _, 0, MEM_RELEASE) };
        }
    }
}

/// GPU upload heaps of `sizes`, each with one buffer over it, mapped one
/// after the other from `base`: each is made while the free address space
/// is reserved but for exactly its room and a slack ([`slack`]), and must
/// land there. On a miss everything made goes and the reason comes back.
fn make_at(device: &ID3D12Device, base: u64, sizes: &[u64], l0: bool) -> Result<Vec<(ID3D12Heap, ID3D12Resource, u64)>, String> {
    const SLACK: u64 = 64 * MIB;
    let mut made = Vec::new();
    let mut at = base;
    for &size in sizes {
        let free = free_regions();
        let hole = (at, at + size);
        if !free.iter().any(|&(a, b)| a <= hole.0 && hole.1 <= b) {
            return Err(format!("the room at {at:#x}+{size:#x} was taken meanwhile"));
        }
        let mut keep = vec![hole];
        keep.extend(slack(&free, hole, SLACK));
        let fence = Fence::keeping(&free, &keep);
        let heap = make(device, size, l0);
        drop(fence);
        let (heap, buffer, mapped) = heap.map_err(|e| format!("the host refused a{} heap of {} MB ({e})", if l0 { "n L0" } else { " GPU upload" }, size >> 20))?;
        if mapped as u64 != at {
            return Err(format!("the driver mapped a heap at {:#x}, not at {at:#x} where its room was kept", mapped as u64));
        }
        made.push((heap, buffer, size));
        at += size;
    }
    Ok(made)
}

/// A GPU upload heap of `bytes`, one buffer over all of it, and where it is
/// mapped.
fn make(device: &ID3D12Device, bytes: u64, l0: bool) -> windows::core::Result<(ID3D12Heap, ID3D12Resource, *mut u8)> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: bytes,
        Properties: if l0 { l0_properties() } else { D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_GPU_UPLOAD, ..Default::default() } },
        Alignment: 0,
        // An L0 heap is write-watched as the title's own memory was
        // (`VICTORY_L0_WRITE_WATCH=0`: not).
        Flags: if l0 && l0_write_watch() { D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | D3D12_HEAP_FLAG_ALLOW_WRITE_WATCH } else { D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS },
    };
    let buffer_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    // SAFETY: plain creation of a heap, a buffer over it, and its mapping.
    unsafe {
        let mut heap: Option<ID3D12Heap> = None;
        device.CreateHeap(&desc, &mut heap)?;
        let heap = heap.ok_or_else(windows::core::Error::empty)?;
        let mut buffer: Option<ID3D12Resource> = None;
        device.CreatePlacedResource(&heap, 0, &buffer_desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer)?;
        let buffer = buffer.ok_or_else(windows::core::Error::empty)?;
        let mut data = std::ptr::null_mut();
        buffer.Map(0, None, Some(&mut data))?;
        if data.is_null() {
            return Err(windows::core::Error::empty());
        }
        Ok((heap, buffer, data.cast()))
    }
}

/// A heap in the PC's memory the card reaches over the bus: CPU pages
/// write-back (cached), memory pool L0. The driver's own (unlike memory
/// opened with `OpenExistingHeapFromAddress`, which XCL measured 8-22
/// times slower for shaders on NVIDIA).
pub(crate) fn l0_properties() -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_CUSTOM,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
        MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
        CreationNodeMask: 0,
        VisibleNodeMask: 0,
    }
}

fn l0_write_watch() -> bool {
    std::env::var_os("VICTORY_L0_WRITE_WATCH").is_none_or(|v| v != "0")
}

/// Whether `[at, at + len)` lies in a pool.
pub fn contains(at: usize, len: usize) -> bool {
    if TAKEN.load(Ordering::Relaxed) == 0 {
        return false;
    }
    let pools = POOLS.lock().unwrap_or_else(|e| e.into_inner());
    pools.iter().any(|&(base, size)| inside(base, size, at as u64, len as u64))
}

/// Whether `[at, at + len)` lies in `[base, base + size)`.
pub(crate) fn inside(base: u64, size: u64, at: u64, len: u64) -> bool {
    at >= base && at.checked_add(len.max(1)).is_some_and(|end| end <= base + size)
}

/// The host copy of title memory `[start, start + len)` if it lies in a
/// pool: the pool's own buffer, shaped as memory in place.
pub(crate) fn place_for(start: u64, len: u64) -> Option<crate::inplace::Placed> {
    if TAKEN.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let regions = REGIONS.lock().unwrap_or_else(|e| e.into_inner());
    let r = regions.iter().find(|r| inside(r.base, r.size, start, len))?;
    let into = start - r.base;
    COUNTS[PLACED].fetch_add(1, Ordering::Relaxed);
    COUNTS[PLACED_BYTES].fetch_add(len, Ordering::Relaxed);
    if r.l0 {
        L0_PLACED.fetch_add(1, Ordering::Relaxed);
    }
    Some(crate::inplace::Placed {
        buffer: r.buffer.clone(),
        heap: r.heap.clone(),
        gpu: r.gpu + into,
        bias: r.lead + into,
    })
}

/// A refresh of `len` bytes of a copy in a pool: nothing to copy.
pub(crate) fn served(start: u64, len: u64) {
    if counting() {
        SERVED_BY[kind_at(start, 1)].fetch_add(len, Ordering::Relaxed);
    }
    COUNTS[SERVED].fetch_add(1, Ordering::Relaxed);
    COUNTS[SERVED_BYTES].fetch_add(len, Ordering::Relaxed);
    SUB[0].fetch_add(1, Ordering::Relaxed);
    SUB[1].fetch_add(len, Ordering::Relaxed);
}

/// Host copies placed over L0 pools since the start.
static L0_PLACED: AtomicU64 = AtomicU64::new(0);
/// Per frame, by title region ([`kind_at`]): bytes of refreshes served in
/// place (nothing copied).
static SERVED_BY: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// As [`COUNTS`]' first two, for the `submit parts per frame` line.
static SUB: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The counters for the `submit parts per frame` line, taken: refreshes
/// and MB a frame served without copies.
pub(crate) fn take_served(frames: f64) -> (f64, f64) {
    let n = SUB[0].swap(0, Ordering::Relaxed) as f64 / frames;
    let bytes = SUB[1].swap(0, Ordering::Relaxed) as f64 / frames;
    (n, bytes / 1e6)
}

/// The zero-copy line, every few seconds while pools are taken.
pub(crate) fn line(frames: f64) {
    copies_line(frames);
    if !config().on || frames <= 0.0 {
        return;
    }
    let taken = TAKEN.load(Ordering::Relaxed);
    let pools: Vec<String> = REGIONS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|r| format!("{} {:#x} {} MB", r.pool.name(), r.base, r.size >> 20))
        .collect();
    let served = COUNTS[SERVED].swap(0, Ordering::Relaxed) as f64 / frames;
    let served_mb = COUNTS[SERVED_BYTES].swap(0, Ordering::Relaxed) as f64 / frames / 1e6;
    let placed = COUNTS[PLACED].swap(0, Ordering::Relaxed) as f64 / frames;
    let placed_mb = COUNTS[PLACED_BYTES].swap(0, Ordering::Relaxed) as f64 / frames / 1e6;
    let (card, pc) = card_and_pc();
    tracing::info!(
        "zero copy per frame: {served_mb:.1} MB served without copies in {served:.0} refreshes, {placed:.1} copies ({placed_mb:.1} MB) made over pools; pools {} MB ({} MB in the card's memory, {} MB in the PC's on the copy path) [{}]; {} turned down since the start (VICTORY_ZERO_COPY=1)",
        taken >> 20,
        card >> 20,
        pc >> 20,
        pools.join(", "),
        COUNTS[REFUSED].load(Ordering::Relaxed)
    );
}

/// The title regions known by their signature ([`kind_of`]), whatever the
/// switches: where the copies' bytes come from ([`count_copy`]).
static KNOWN: Mutex<Vec<(u64, u64, usize)>> = Mutex::new(Vec::new());
const KIND_NAMES: [&str; 4] = ["arena i2 (#3)", "pool of 64 KiB blocks (#367)", "32-bit heap (#8)", "elsewhere"];
const ARENA: usize = 0;
const OTHER: usize = 3;
/// Per frame, by kind: bytes refreshed into copies of title buffers, then
/// into windows outside buffers.
static COPY_BY: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// The kind of title region an allocation is, by flags and size alone (as
/// [`pick`] tells them, without the switches).
pub(crate) fn kind_of(ask: &Ask) -> Option<usize> {
    let low = ask.highest <= u32::MAX as u64;
    match (ask.commit, ask.flags & 0xfff) {
        (true, 0x283) if !low && ask.size >= 64 * MIB => Some(ARENA),
        (false, 0x23) if !low && (1024 * MIB..=2048 * MIB).contains(&ask.size) => Some(1),
        (false, 0x7) if low && (64 * MIB..=512 * MIB).contains(&ask.size) => Some(2),
        _ => None,
    }
}

/// The title has `ask` at `at` (wherever it lives): noted if it is one of
/// the regions [`kind_of`] knows.
pub fn title_region(ask: &Ask, at: u64) {
    if let Some(kind) = kind_of(ask) {
        KNOWN.lock().unwrap_or_else(|e| e.into_inner()).push((at, ask.size, kind));
        tracing::info!("title region {} at {at:#x}, {} MB (zero copy counts its copies)", KIND_NAMES[kind], ask.size >> 20);
    }
}

fn kind_at(at: u64, len: u64) -> usize {
    let known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    known.iter().find(|&&(base, size, _)| inside(base, size, at, len)).map_or(OTHER, |k| k.2)
}

fn counting() -> bool {
    config().any() || arena_buffers() || other_buffers().is_some() || crate::substats::on()
}

/// Every title allocation of 4 MiB or more the runtime was told of
/// ([`title_alloc`]), by start: its size and name. The latest at a start
/// wins (nothing is taken out at a free).
static NAMED: Mutex<std::collections::BTreeMap<u64, (u64, String)>> = Mutex::new(std::collections::BTreeMap::new());

/// What run RE2's table (research_notes/re/R2-memoria.md) calls the
/// allocations at these starts (the same in every run seen).
const NAMES_AT: [(u64, &str); 6] = [
    (0x9_0000_0000, "arena i0 (#2)"),
    (0x9_9880_0000, "arena i4 (#4)"),
    (0x9_a4a0_0000, "arena i5 (#5)"),
    (0x9_b600_0000, "page manager #10 (i7?)"),
    (0x1_0000_0000, "reserve #0 (16 GiB, physical views)"),
    (0x5_0000_0000, "reserve #1 (16 GiB)"),
];

/// The title has `size` bytes at `at`, from `how` (the call and its flags):
/// named for the line of copies by region.
pub fn title_alloc(at: u64, size: u64, how: &str) {
    crate::quiet::reserve_seen(at, size, how);
    if size < 4 * MIB || at == 0 || !counting() {
        return;
    }
    let name = NAMES_AT
        .iter()
        .find(|n| n.0 == at)
        .map_or_else(|| format!("{how} {} MB at {at:#x}", size >> 20), |n| format!("{} {} MB", n.1, size >> 20));
    NAMED.lock().unwrap_or_else(|e| e.into_inner()).insert(at, (size, name));
}

/// The name of the allocation that holds `at`, if one was told of.
fn name_at(at: u64) -> Option<String> {
    let named = NAMED.lock().unwrap_or_else(|e| e.into_inner());
    let (&base, (size, name)) = named.range(..=at).next_back()?;
    (at < base + size).then(|| name.clone())
}

/// Per frame, bytes refreshed into copies of memory [`kind_at`] does not
/// know, by the allocation that holds it (else by GiB of address):
/// buffers, windows.
static OTHER_BY: Mutex<Option<std::collections::HashMap<String, [u64; 2]>>> = Mutex::new(None);

/// `VICTORY_ZERO_COPY_OTHER_BUFFERS`: `1` gives every title buffer outside
/// the regions [`kind_of`] knows a copy in a GPU upload heap, as the
/// arena's get ([`arena_buffers`]); a list of words (`i0,i5,#314`) only
/// those in allocations whose name ([`title_alloc`]) holds one. Off by
/// default. Buffers shaders write go back to the old path the same way.
fn other_buffers() -> Option<&'static [String]> {
    static WORDS: std::sync::OnceLock<Option<Vec<String>>> = std::sync::OnceLock::new();
    WORDS
        .get_or_init(|| {
            let v = std::env::var("VICTORY_ZERO_COPY_OTHER_BUFFERS").ok()?;
            let v = v.trim();
            match v {
                "" | "0" => None,
                "1" => Some(Vec::new()),
                list => Some(list.split(',').map(|w| w.trim().to_owned()).filter(|w| !w.is_empty()).collect()),
            }
        })
        .as_deref()
}

/// Whether the copy of the title buffer `[start, start + len)` goes to a GPU
/// upload heap ([`arena_buffers`], [`other_buffers`]).
fn upload_wanted(start: u64, len: u64) -> bool {
    match kind_at(start, len) {
        ARENA => arena_buffers(),
        OTHER => other_buffers().is_some_and(|words| {
            words.is_empty() || name_at(start).is_some_and(|name| words.iter().any(|w| name.contains(w.as_str())))
        }),
        _ => false,
    }
}

/// A refresh copied `bytes` into the copy of title memory starting at
/// `start` (a window outside buffers or a buffer's).
pub(crate) fn count_copy(start: u64, bytes: u64, window: bool) {
    if !counting() {
        return;
    }
    let kind = kind_at(start, 1);
    COPY_BY[kind * 2 + usize::from(window)].fetch_add(bytes, Ordering::Relaxed);
    if kind == OTHER {
        let name = name_at(start).unwrap_or_else(|| format!("unnamed GiB at {:#x}", start >> 30 << 30));
        let mut by = OTHER_BY.lock().unwrap_or_else(|e| e.into_inner());
        by.get_or_insert_with(Default::default).entry(name).or_default()[usize::from(window)] += bytes;
    }
}

/// Whether the arena's buffers get copies in GPU upload heaps that the
/// refresh writes directly (`VICTORY_ZERO_COPY_ARENA_BUFFERS=1`; off by
/// default). The arena stays in the PC's memory where the title has it
/// (in the card's memory whole, it never reaches the world: render targets
/// and textures live there); only the host copies of title buffers inside
/// it move. A copy in the card's memory was two buffers, one in the PC's
/// memory the refresh filled and one on the card that `card_before` sent
/// the changes to and hashed; here it is one, written through the BAR.
/// Not for buffers shaders write (bringing their writes back would read
/// write-combined memory): a copy whose buffer a shader is declared to write
/// is let go at once ([`arena_written`]) and that memory keeps the old path.
pub(crate) fn arena_buffers() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_ZERO_COPY_ARENA_BUFFERS").is_some_and(|v| v == "1"))
}

/// The most bytes of arena buffer copies in GPU upload heaps
/// (`VICTORY_ZERO_COPY_ARENA_MB`, 768 by default).
fn arena_most() -> u64 {
    static MOST: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| std::env::var("VICTORY_ZERO_COPY_ARENA_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(768) * MIB)
}

/// Bytes of arena buffer copies alive in GPU upload heaps; made, turned
/// down for shader writes, for the most, let go for shader writes.
static ARENA_BYTES: AtomicU64 = AtomicU64::new(0);
static ARENA_COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// 64 KiB blocks of the arena some shader was declared to write.
static ARENA_WRITTEN: Mutex<std::collections::BTreeSet<u64>> = Mutex::new(std::collections::BTreeSet::new());

/// Blocks of 64 KiB `[start, start + len)` touches.
pub(crate) fn blocks(start: u64, len: u64) -> std::ops::Range<u64> {
    start / K64..(start + len.max(1)).div_ceil(K64)
}

/// A buffer in a GPU upload heap of `size` bytes, and its mapping, for the
/// copy of the title buffer `[start, start + len)`, if [`arena_buffers`]
/// says so and it lies in the arena, no shader has written it, and there is
/// room; `None` keeps the old path.
pub(crate) fn arena_buffer_for(start: u64, len: u64, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
    if !upload_wanted(start, len) {
        return None;
    }
    if ARENA_WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).range(blocks(start, len)).next().is_some() {
        ARENA_COUNTS[1].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    // Only a buffer proven not to be written by shaders: its first copy is
    // on the old path, and only once it has gone `VICTORY_ZERO_COPY_PROVE_S`
    // seconds without a shader write declared is that copy let go and the
    // next one made here ([`promote`]). A copy here that shaders write
    // would be read back through write-combined memory over the bus, at
    // every flight that declares it, for as long as views of it stay in the
    // title's heap: run fd2 froze for seconds in the relay's merges of such
    // copies, and the title's own watchdog quit.
    let proven = PROVEN.lock().unwrap_or_else(|e| e.into_inner()).remove(&start);
    if !proven {
        CANDIDATES.lock().unwrap_or_else(|e| e.into_inner()).entry(start).or_insert((len, std::time::Instant::now()));
        return None;
    }
    if ARENA_BYTES.fetch_add(size, Ordering::Relaxed) + size > arena_most() {
        ARENA_BYTES.fetch_sub(size, Ordering::Relaxed);
        ARENA_COUNTS[2].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let made = crate::host::host()?.gpu_upload_buffer(size);
    match made {
        Some(made) => {
            ARENA_COUNTS[0].fetch_add(1, Ordering::Relaxed);
            Some(made)
        }
        None => {
            ARENA_BYTES.fetch_sub(size, Ordering::Relaxed);
            None
        }
    }
}

/// Title buffers whose copy is on the old path while they are proven
/// ([`arena_buffer_for`]): start, then length and since when.
static CANDIDATES: Mutex<std::collections::BTreeMap<u64, (u64, std::time::Instant)>> = Mutex::new(std::collections::BTreeMap::new());
/// Starts proven, whose next copy goes to a GPU upload heap.
static PROVEN: Mutex<std::collections::BTreeSet<u64>> = Mutex::new(std::collections::BTreeSet::new());
/// Promoted so far, and candidates dropped for a shader write.
static PROMOTED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn prove_s() -> f64 {
    static S: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *S.get_or_init(|| std::env::var("VICTORY_ZERO_COPY_PROVE_S").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(20.0))
}

/// A shader is declared to write `[start, start + len)` of a copy on the
/// old path: with [`arena_buffers`] or [`other_buffers`] its blocks are
/// noted: a candidate there is not promoted ([`promote`]).
pub(crate) fn shader_wrote(start: u64, len: u64) {
    if !arena_buffers() && other_buffers().is_none() {
        return;
    }
    let range = blocks(start, len);
    {
        let mut written = ARENA_WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
        if written.contains(&range.start) && written.contains(&(range.end - 1)) {
            return;
        }
        written.extend(range);
    }
    // (A candidate it touches is dropped when it is due: `promote`.)
}


/// Candidates that went [`prove_s`] seconds without a shader write: their
/// copies on the old path are let go, so that the next ask makes one in a
/// GPU upload heap. From the frame-rate line.
fn promote() {
    let now = std::time::Instant::now();
    let due: Vec<(u64, u64)> = {
        let mut candidates = CANDIDATES.lock().unwrap_or_else(|e| e.into_inner());
        let due: Vec<(u64, u64)> = candidates
            .iter()
            .filter(|(_, (_, since))| now.duration_since(*since).as_secs_f64() >= prove_s())
            .map(|(&s, &(l, _))| (s, l))
            .collect();
        for (s, _) in &due {
            candidates.remove(s);
        }
        due
    };
    if due.is_empty() {
        return;
    }
    let written = ARENA_WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for (start, len) in due {
        if written.range(blocks(start, len)).next().is_some() {
            PROMOTED[1].fetch_add(1, Ordering::Relaxed);
            continue;
        }
        PROVEN.lock().unwrap_or_else(|e| e.into_inner()).insert(start);
        crate::shadow::let_go_at(start);
        PROMOTED[0].fetch_add(1, Ordering::Relaxed);
    }
}

/// An arena copy of `size` bytes in a GPU upload heap is gone.
pub(crate) fn arena_gone(size: u64) {
    ARENA_BYTES.fetch_sub(size, Ordering::Relaxed);
}

/// A shader is declared to write `[start, start + len)`, which an arena copy
/// in a GPU upload heap holds: the memory keeps the old path from now on
/// (the caller lets the copy go).
/// False if it was so already (dispatches declare the same ranges thousands
/// of times).
pub(crate) fn arena_written(start: u64, len: u64) -> bool {
    let mut written = ARENA_WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    let range = blocks(start, len);
    if written.contains(&range.start) {
        return false;
    }
    written.extend(range);
    ARENA_COUNTS[3].fetch_add(1, Ordering::Relaxed);
    true
}

/// Per frame, by title region ([`kind_at`]): ticks of `Shadow::update`
/// (`VICTORY_SUBMIT_STATS=1`) and how many.
static UPDATE_BY: [[AtomicU64; 2]; 4] = [const { [const { AtomicU64::new(0) }; 2] }; 4];

/// A refresh of a host copy at `start` took `ticks` (`crate::substats::tsc`).
pub(crate) fn update_ticks(start: u64, ticks: u64) {
    let k = kind_at(start, 1);
    UPDATE_BY[k][0].fetch_add(ticks, Ordering::Relaxed);
    UPDATE_BY[k][1].fetch_add(1, Ordering::Relaxed);
}

/// The line of copies by title region, and of the arena's buffers.
fn copies_line(frames: f64) {
    crate::quiet::line(frames);
    if !counting() || frames <= 0.0 {
        return;
    }
    let by: Vec<f64> = COPY_BY.iter().map(|a| a.swap(0, Ordering::Relaxed) as f64 / frames / 1e6).collect();
    let total: f64 = by.iter().sum();
    let parts: Vec<String> = (0..4).map(|k| format!("{} {:.1} MB (buffers {:.1}, windows {:.1})", KIND_NAMES[k], by[2 * k] + by[2 * k + 1], by[2 * k], by[2 * k + 1])).collect();
    let served: Vec<String> = (0..4).map(|k| format!("{} {:.1} MB", KIND_NAMES[k], SERVED_BY[k].swap(0, Ordering::Relaxed) as f64 / frames / 1e6)).collect();
    tracing::info!(
        "served in place per frame by title region (zero copy, VICTORY_L0_POOLS): {}; host copies placed over L0 pools since the start: {}",
        served.join(", "),
        L0_PLACED.load(Ordering::Relaxed)
    );
    let mut others: Vec<(String, [u64; 2])> = OTHER_BY.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default().into_iter().collect();
    others.sort_by_key(|(_, b)| std::cmp::Reverse(b[0] + b[1]));
    let mb = |b: u64| b as f64 / frames / 1e6;
    let others: Vec<String> = others
        .iter()
        .take(8)
        .map(|(name, b)| format!("{name} {:.1} MB (buffers {:.1}, windows {:.1})", mb(b[0] + b[1]), mb(b[0]), mb(b[1])))
        .collect();
    tracing::info!("copies refreshed per frame from elsewhere, by title allocation (the most first): {}", others.join("; "));
    let times: Vec<String> = (0..4)
        .map(|k| {
            let [ticks, n] = [0, 1].map(|i| UPDATE_BY[k][i].swap(0, Ordering::Relaxed));
            format!("{} {:.2} ms in {:.0}", KIND_NAMES[k], crate::substats::ticks_ms(ticks) / frames, n as f64 / frames)
        })
        .collect();
    tracing::info!("refreshes of host copies per frame by title region, their time (VICTORY_SUBMIT_STATS=1): {}", times.join(", "));
    promote();
    let (apart, joined) = crate::host::fills_joined();
    tracing::info!(
        "copies refreshed per frame by title region: {total:.1} MB = {}; fills in groups per frame: {:.0} copies, {:.0} joined to the one before (VICTORY_FILL_JOIN=1); buffers in GPU upload heaps (VICTORY_ZERO_COPY_ARENA_BUFFERS=1, VICTORY_ZERO_COPY_OTHER_BUFFERS): {} MB alive, {} made, {} kept on the old path for shader writes, {} for the most, {} let go for shader writes; proven without shader writes (VICTORY_ZERO_COPY_PROVE_S): {} promoted, {} dropped for a shader write, {} waiting",
        parts.join(", "),
        apart as f64 / frames,
        joined as f64 / frames,
        ARENA_BYTES.load(Ordering::Relaxed) >> 20,
        ARENA_COUNTS[0].load(Ordering::Relaxed),
        ARENA_COUNTS[1].load(Ordering::Relaxed),
        ARENA_COUNTS[2].load(Ordering::Relaxed),
        ARENA_COUNTS[3].load(Ordering::Relaxed),
        PROMOTED[0].load(Ordering::Relaxed),
        PROMOTED[1].load(Ordering::Relaxed),
        CANDIDATES.lock().unwrap_or_else(|e| e.into_inner()).len(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> Config {
        Config::from(Some("1"), None, None, None)
    }

    fn arena() -> Ask {
        Ask { size: 1277 * MIB, flags: 0x283, commit: true, lowest: 1 << 32, highest: (1 << 40) - 1, align: 0 }
    }

    #[test]
    fn off_takes_nothing() {
        let off = Config::from(None, None, None, None);
        assert_eq!(pick(&off, &arena(), 0), None);
        let zero = Config::from(Some("0"), None, None, None);
        assert_eq!(pick(&zero, &arena(), 0), None);
    }

    #[test]
    fn picks_the_arena_and_the_pool_by_flags_and_size() {
        let c = Config::from(Some("1"), Some("arena,pool"), None, None);
        assert_eq!(pick(&c, &arena(), 0), Some(Pool::Arena));
        // Arenas i0, i4, i5 (0x183) and the small 0x181 one stay.
        for (size, flags) in [(1162, 0x183), (194, 0x183), (258, 0x183), (20, 0x181)] {
            assert_eq!(pick(&c, &Ask { size: size * MIB, flags, ..arena() }, 0), None);
        }
        let pool = Ask { size: 1791 * MIB, flags: 0x23, commit: false, ..arena() };
        assert_eq!(pick(&c, &pool, 0), Some(Pool::Pages));
        // The resource arena i7 has the pool's flags and 3,977 MB.
        assert_eq!(pick(&c, &Ask { size: 3977 * MIB, ..pool }, 0), None);
        // The 32-bit heap (#8) never.
        let heap32 = Ask { size: 185 * MIB, flags: 0x7, commit: false, lowest: 0, highest: u32::MAX as u64, align: 0 };
        assert_eq!(pick(&c, &heap32, 0), None);
        // Committed memory with the pool's flags is not the pool.
        assert_eq!(pick(&c, &Ask { commit: true, ..pool }, 0), None);
    }

    #[test]
    fn by_default_the_pool_alone() {
        let pool = Ask { size: 1791 * MIB, flags: 0x23, commit: false, ..arena() };
        let heap32 = Ask { size: 185 * MIB, flags: 0x7, commit: false, lowest: 0, highest: u32::MAX as u64, align: 0 };
        assert_eq!(pick(&on(), &arena(), 0), None, "the arena only when named");
        assert_eq!(pick(&on(), &pool, 0), Some(Pool::Pages));
        assert_eq!(pick(&on(), &heap32, 0), None, "the 32-bit heap only when named");
        let named = Config::from(Some("1"), Some("pool,heap32"), None, None);
        assert_eq!(pick(&named, &heap32, 0), Some(Pool::Heap32));
        // Other memory below 4 GiB, or the heap's flags above it: no.
        assert_eq!(pick(&named, &Ask { flags: 0x23, ..heap32 }, 0), None);
        assert_eq!(pick(&named, &Ask { highest: (1 << 40) - 1, ..heap32 }, 0), None);
        let pool_only = Config::from(Some("1"), Some("pool"), None, None);
        assert_eq!(pick(&pool_only, &heap32, 0), None);
        let heap_only = Config::from(Some("1"), Some("heap32"), None, None);
        assert_eq!(pick(&heap_only, &heap32, 0), Some(Pool::Heap32));
        assert_eq!(pick(&heap_only, &pool, 0), None);
    }

    /// On this machine's card: a GPU upload heap of the 32-bit heap's size
    /// mapped below 4 GiB. Skipped without GPU upload heaps or without room.
    #[test]
    fn a_heap_lands_below_4_gib() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation.
        if unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            return;
        }
        let device = device.unwrap();
        let mut o16 = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
        // SAFETY: a feature query into a structure of its size.
        let ok = unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS16, (&raw mut o16).cast(), size_of_val(&o16) as u32) }.is_ok();
        if !ok || !o16.GPUUploadHeapSupported.as_bool() {
            eprintln!("no GPU upload heaps: skipped");
            return;
        }
        let sizes = chunks(185 * MIB, 1024 * MIB);
        let Some(base) = room(&free_regions(), 0, u32::MAX as u64, 185 * MIB, 0) else {
            eprintln!("no room below 4 GiB: skipped");
            return;
        };
        let made = make_at(&device, base, &sizes, false).unwrap_or_else(|e| panic!("{e}"));
        eprintln!("185 MB upload heap mapped at {base:#x}");
        assert!(base + 185 * MIB <= 1 << 32);
        // The CPU's writes are what the card reads.
        // SAFETY: the heap's mapping, 185 MB from `base`.
        unsafe {
            (base as *mut u32).write_volatile(0x1234_5678);
            ((base + 185 * MIB - 4) as *mut u32).write_volatile(0x9abc_def0);
        }
        let mut rig = crate::inplace::Rig::new(&device).unwrap();
        let back = {
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: 8,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut b: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut b) }.unwrap();
            b.unwrap()
        };
        let buffer = &made[0].1;
        // SAFETY: live buffers; the ranges inside both.
        rig.run(|list| unsafe {
            list.CopyBufferRegion(&back, 0, buffer, 0, 4);
            list.CopyBufferRegion(&back, 4, buffer, 185 * MIB - 4, 4);
        })
        .unwrap();
        let mut data = std::ptr::null_mut();
        // SAFETY: the readback buffer's 8 bytes while mapped.
        let got = unsafe {
            back.Map(0, None, Some(&mut data)).unwrap();
            let got = std::slice::from_raw_parts(data.cast::<u32>(), 2).to_vec();
            back.Unmap(0, None);
            got
        };
        assert_eq!(got, [0x1234_5678, 0x9abc_def0]);
    }

    #[test]
    fn pools_can_be_left_out_and_the_room_is_capped() {
        let only_arena = Config::from(Some("1"), Some("arena"), None, None);
        let pool = Ask { size: 1791 * MIB, flags: 0x23, commit: false, ..arena() };
        assert_eq!(pick(&only_arena, &pool, 0), None);
        assert_eq!(pick(&only_arena, &arena(), 0), Some(Pool::Arena));
        let only_pool = Config::from(Some("1"), Some("POOL"), None, None);
        assert_eq!(pick(&only_pool, &arena(), 0), None);
        assert_eq!(pick(&only_pool, &pool, 0), Some(Pool::Pages));
        let small = Config::from(Some("1"), Some("arena,pool"), Some("2000"), None);
        assert_eq!(pick(&small, &arena(), 0), Some(Pool::Arena));
        assert_eq!(pick(&small, &pool, 1277 * MIB), None);
        assert_eq!(on().most, 3200 * MIB);
    }

    #[test]
    fn a_pool_is_cut_into_heaps_the_card_keeps() {
        // The pool of 1,790.69 MB in heaps of at most 1 GiB: two of ~895 MB.
        let size = 1_877_671_936u64;
        let c = chunks(size, 1024 * MIB);
        assert_eq!(c.len(), 2);
        assert!(c.iter().all(|&s| s % K64 == 0 && s <= 1024 * MIB));
        assert_eq!(c.iter().sum::<u64>(), size.next_multiple_of(K64));
        assert_eq!(chunks(64 * MIB, 1024 * MIB), vec![64 * MIB]);
        assert_eq!(chunks(3 * 1024 * MIB, 1024 * MIB), vec![1024 * MIB; 3]);
    }

    #[test]
    fn a_pool_is_split_between_card_and_pc() {
        let total = 1791 * MIB;
        assert_eq!(split(total, u64::MAX, false), Split { card_at: 0, card_len: total, pc_at: total, pc_len: 0 });
        let low = split(total, 256 * MIB, false);
        assert_eq!(low, Split { card_at: 0, card_len: 256 * MIB, pc_at: 256 * MIB, pc_len: 1535 * MIB });
        let high = split(total, 256 * MIB, true);
        assert_eq!(high, Split { card_at: 1535 * MIB, card_len: 256 * MIB, pc_at: 0, pc_len: 1535 * MIB });
        // On 64 KiB lines, at least one.
        assert_eq!(split(total, MIB + 5, false).card_len, MIB);
        assert_eq!(split(total, 0, false).card_len, K64);
    }

    #[test]
    fn room_fence_and_slack() {
        let (lo, hi) = (1u64 << 32, (1u64 << 40) - 1);
        let free = [(0x1_0000, 0x8000_0000), (0x9_0000_0000, 0xa_0000_0000), (0xf0_0000_0000, 0x7fff_ffff_0000)];
        // The top of the highest free region inside the range.
        assert_eq!(room(&free, lo, hi, 2 << 30, 0), Some((1 << 40) - (2 << 30)));
        // Too big for anything below the limit but the low region: none there.
        assert_eq!(room(&free, lo, 0xa_0000_0000 - 1, 8 << 30, 0), None);
        assert_eq!(room(&free, lo, 0xa_0000_0000 - 1, 1 << 30, 0), Some(0xa_0000_0000 - (1 << 30)));
        // Aligned down on the line asked for.
        assert_eq!(room(&[(0x9_0000_0000, 0x9_0123_4000)], lo, hi, MIB, 2 * MIB), Some(0x9_0100_0000));
        assert_eq!(room(&[(0x9_0010_0000, 0x9_0030_0000)], lo, hi, MIB, 2 * MIB), Some(0x9_0020_0000));
        assert_eq!(room(&[(0x9_0010_0000, 0x9_0028_0000)], lo, hi, MIB, 2 * MIB), None);
        // Reserved: everything but what is kept, on 64 KiB lines.
        assert_eq!(
            outside_of(0x1_0000, 0x100_0000, &[(0x40_0000, 0x80_0000), (0x10_0000, 0x20_1000)]),
            vec![(0x1_0000, 0xf_0000), (0x21_0000, 0x1f_0000), (0x80_0000, 0x80_0000)]
        );
        assert!(outside_of(0x40_0000, 0x80_0000, &[(0x40_0000, 0x80_0000)]).is_empty());
        // The slack is away from the hole, never touching it.
        let hole = (0x9_0000_0000, 0x9_4000_0000);
        assert_eq!(slack(&free, hole, 64 * MIB), Some((0x1_0000, 0x1_0000 + 64 * MIB)));
        let near = [(0x8_f000_0000, 0x9_8000_0000)];
        let (a, b) = slack(&near, hole, 64 * MIB).unwrap();
        assert!(b + K64 <= hole.0 || a >= hole.1 + K64, "{a:#x}..{b:#x}");
    }

    /// On this machine's card: a pool of two heaps is mapped one after the
    /// other where its room was found (under 40 bits), and where the driver
    /// maps a heap with no fence (`--nocapture`). Skipped without GPU
    /// upload heaps.
    #[test]
    fn heaps_land_one_after_the_other_under_40_bits() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation.
        if unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            return;
        }
        let device = device.unwrap();
        let mut o16 = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
        // SAFETY: a feature query into a structure of its size.
        let ok = unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS16, (&raw mut o16).cast(), size_of_val(&o16) as u32) }.is_ok();
        if !ok || !o16.GPUUploadHeapSupported.as_bool() {
            eprintln!("no GPU upload heaps: skipped");
            return;
        }
        let (_h, _b, free) = make(&device, 64 * MIB, false).expect("an upload heap");
        let sizes = chunks(1_877_671_936, 1024 * MIB);
        let total: u64 = sizes.iter().sum();
        let base = room(&free_regions(), 1 << 32, (1 << 40) - 1, total, 0).expect("room under 40 bits");
        let made = make_at(&device, base, &sizes, false).unwrap_or_else(|e| panic!("{e}"));
        eprintln!("upload heap without a fence at {:#x}; pool of {} heaps from {base:#x}", free as u64, made.len());
        assert_eq!(made.len(), 2);
        assert!(base + total <= 1 << 40);
        // A fence that keeps a hole: the reservations are held, then gone.
        let fence = Fence::keeping(&free_regions(), &[]);
        assert!(fence.len() > 0);
    }

    /// On this machine's card: what shaders pay to read, write, read and
    /// write, and add atomically into a buffer in a GPU upload heap against
    /// one in the card's ordinary memory (`--nocapture` prints the table).
    /// Measures only; asserts nothing about speed.
    #[test]
    fn shaders_in_upload_memory_against_ordinary_memory() {
        use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
        use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
        use windows::core::s;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation.
        if unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            return;
        }
        let device = device.unwrap();
        let mut o16 = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
        // SAFETY: a feature query into a structure of its size.
        let ok = unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS16, (&raw mut o16).cast(), size_of_val(&o16) as u32) }.is_ok();
        if !ok || !o16.GPUUploadHeapSupported.as_bool() {
            eprintln!("no GPU upload heaps: skipped");
            return;
        }
        let bytes = std::env::var("ZC_BENCH_MB").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(64) * MIB;
        let (_heap, upload, _) = make(&device, bytes, false).unwrap();
        // Other upload heaps first (`ZC_BENCH_EXTRA_MB`, in heaps of 512 MiB): whether a limit is per heap or for all.
        let extra = std::env::var("ZC_BENCH_EXTRA_MB").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let _extra: Vec<_> = (0..extra.div_ceil(512)).map(|_| make(&device, 512 * MIB, false).unwrap()).collect();
        let ordinary = {
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut b: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut b) }.unwrap();
            b.unwrap()
        };
        // The same bytes in an L0 heap of the driver's, and in memory of ours
        // opened as a heap (`OpenExistingHeapFromAddress`).
        let (_l0_heap, l0, _) = make(&device, bytes, true).unwrap();
        let opened = opened_buffer(&device, bytes);
        let mut rig = crate::inplace::Rig::new(&device).unwrap();
        // One dword a thread, 16 Mi threads: the whole 64 MiB.
        let modes = [
            ("read", "uint v = b.Load(a); if (v == 0x9e3779b9u) b.Store(0, v);"),
            ("write", "b.Store(a, id.x);"),
            ("read+write", "b.Store(a, b.Load(a) + 1);"),
            ("atomic add", "uint o; b.InterlockedAdd(a, 1, o);"),
            ("atomic add, 4 KiB apart", "uint o; b.InterlockedAdd((a * 1024u) % 67108864u, 1, o);"),
            ("read, scattered over the buffer", "uint h = id.x * 2654435761u; h ^= h >> 13; uint v = b.Load((h % SIZE_WORDS) * 4u); if (v == 0x9e3779b9u) b.Store(0, v);"),
            ("read+write, scattered over the buffer", "uint h = id.x * 2654435761u; h ^= h >> 13; uint w = (h % SIZE_WORDS) * 4u; b.Store(w, b.Load(w) + 1);"),
        ];
        let mut lines = Vec::new();
        for (name, body) in modes {
            let source = format!(
                "#define SIZE_WORDS {}u\n#define RS \"UAV(u0)\"\nRWByteAddressBuffer b : register(u0);\n[RootSignature(RS)]\n[numthreads(256, 1, 1)]\nvoid main(uint3 g : SV_GroupID, uint3 t : SV_GroupThreadID) {{ uint3 id = uint3((g.y * 32768u + g.x) * 256u + t.x, 0, 0); uint a = id.x * 4u; {body} }}\n",
                bytes / 4
            );
            let mut code: Option<ID3DBlob> = None;
            // SAFETY: the source and names live through the calls; the blob holds the root signature.
            let (root, pso): (ID3D12RootSignature, ID3D12PipelineState) = unsafe {
                D3DCompile(source.as_ptr().cast(), source.len(), s!("zc"), None, None, s!("main"), s!("cs_5_1"), 0, 0, &mut code, None).unwrap();
                let code = code.unwrap();
                let blob = std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
                let root: ID3D12RootSignature = device.CreateRootSignature(0, blob).unwrap();
                let pso = device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: blob.as_ptr().cast(), BytecodeLength: blob.len() },
                        ..Default::default()
                    })
                    .unwrap();
                (root, pso)
            };
            let mut ms = [0.0f64; 4];
            for (k, buffer) in [&ordinary, &upload, &l0, &opened].into_iter().enumerate() {
                // SAFETY: a live buffer.
                let gpu = unsafe { buffer.GetGPUVirtualAddress() };
                let mut best = f64::MAX;
                for _ in 0..4 {
                    let started = std::time::Instant::now();
                    // SAFETY: an open list of ours; the view names a live buffer of 64 MiB.
                    rig.run(|list| unsafe {
                        list.SetComputeRootSignature(&root);
                        list.SetPipelineState(&pso);
                        list.SetComputeRootUnorderedAccessView(0, gpu);
                        for _ in 0..8 {
                            list.Dispatch(32768, 2, 1);
                            let barrier = D3D12_RESOURCE_BARRIER {
                                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                                    UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::transmute_copy(buffer) }),
                                },
                                ..Default::default()
                            };
                            list.ResourceBarrier(&[barrier]);
                        }
                    })
                    .unwrap();
                    best = best.min(started.elapsed().as_secs_f64() * 1000.0);
                }
                ms[k] = best / 8.0;
            }
            lines.push(format!("{name}: ordinary {:.2} ms, upload heap {:.2} ({:.1}x), L0 heap {:.2} ({:.1}x), opened from an address {:.2} ({:.1}x) a pass of 16 Mi threads", ms[0], ms[1], ms[1] / ms[0], ms[2], ms[2] / ms[0], ms[3], ms[3] / ms[0]));
        }
        for line in &lines {
            eprintln!("shaders over 64 MiB: {line}");
        }
    }

    /// A buffer over `bytes` of our own memory opened as a heap
    /// (`OpenExistingHeapFromAddress`), as the old in-place path made them.
    fn opened_buffer(device: &ID3D12Device, bytes: u64) -> ID3D12Resource {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        // SAFETY: fresh memory of ours, kept for the test's life.
        let at = unsafe { VirtualAlloc(std::ptr::null(), bytes as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        assert!(!at.is_null());
        let device3: ID3D12Device3 = windows::core::Interface::cast(device).unwrap();
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        // SAFETY: our committed memory; plain creation over the heap.
        unsafe {
            let heap: ID3D12Heap = device3.OpenExistingHeapFromAddress(at).unwrap();
            let mut b: Option<ID3D12Resource> = None;
            device
                .CreatePlacedResource(&heap, 0, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut b)
                .unwrap();
            std::mem::forget(heap);
            b.unwrap()
        }
    }

    /// On this machine's card (`--nocapture` prints the numbers): L0 heaps
    /// of the driver (write-back, the PC's memory) land at fenced addresses
    /// (the 32-bit heap's size below 4 GiB, the arena's in two heaps under 40
    /// bits); the CPU reads and writes them at the speed of ordinary memory;
    /// the card reads what the CPU wrote and the CPU what the card wrote;
    /// the kernel's write watch sees the CPU's writes.
    #[test]
    fn l0_heaps_at_fenced_addresses() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation.
        if unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            return;
        }
        let device = device.unwrap();
        // The 32-bit heap's size below 4 GiB.
        let small = 185 * MIB;
        let low = room(&free_regions(), 0, u32::MAX as u64, small, 0).expect("room below 4 GiB");
        let made_low = make_at(&device, low, &chunks(small, 1024 * MIB), true).unwrap_or_else(|e| panic!("{e}"));
        assert!(low + small <= 1 << 32);
        // The arena's size under 40 bits, two heaps one after the other.
        let arena = 1277 * MIB;
        let sizes = chunks(arena, 1024 * MIB);
        let total: u64 = sizes.iter().sum();
        let high = room(&free_regions(), 1 << 32, (1 << 40) - 1, total, 0).expect("room under 40 bits");
        let made_high = make_at(&device, high, &sizes, true).unwrap_or_else(|e| panic!("{e}"));
        eprintln!("L0 heaps: {} MB at {low:#x} (below 4 GiB), {} MB at {high:#x} in {} heaps", small >> 20, total >> 20, made_high.len());
        assert_eq!(made_high.len(), 2);
        // CPU speed, 64 MiB, against ordinary memory.
        let n = (64 * MIB) as usize;
        let mut ordinary = vec![0u8; n];
        let speed = |at: *mut u8| {
            // SAFETY: `n` bytes of a mapping or vector, ours.
            let bytes = unsafe { std::slice::from_raw_parts_mut(at, n) };
            let t = std::time::Instant::now();
            for _ in 0..4 {
                bytes.fill(0x5a);
            }
            let write = 4.0 * n as f64 / t.elapsed().as_secs_f64() / MIB as f64;
            let t = std::time::Instant::now();
            let mut sum = 0u64;
            for _ in 0..4 {
                sum = sum.wrapping_add(bytes.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).fold(0u64, u64::wrapping_add));
            }
            std::hint::black_box(sum);
            (write, 4.0 * n as f64 / t.elapsed().as_secs_f64() / MIB as f64)
        };
        let (ow, or) = speed(ordinary.as_mut_ptr());
        let (lw, lr) = speed(high as *mut u8);
        eprintln!("CPU over 64 MiB: ordinary memory writes {ow:.0} MiB/s, reads {or:.0} MiB/s; L0 heap writes {lw:.0} MiB/s, reads {lr:.0} MiB/s");
        assert!(lr > or / 4.0, "the CPU reads an L0 heap as slowly as uncached memory: {lr:.0} MiB/s");
        // The kernel's write watch over the CPU's writes.
        {
            use windows_sys::Win32::System::Memory::{GetWriteWatch, ResetWriteWatch};
            // SAFETY: our heap's mapping.
            unsafe {
                ResetWriteWatch(low as *const _, small as usize);
                (low as *mut u32).add(4096).write_volatile(7);
                let mut pages = vec![std::ptr::null_mut(); 16];
                let (mut count, mut granularity) = (pages.len(), 0u32);
                let r = GetWriteWatch(0, low as *const _, small as usize, pages.as_mut_ptr(), &mut count, &mut granularity);
                eprintln!("write watch over the L0 heap: result {r}, {count} pages written");
                assert!(r != 0 || count >= 1, "no write watch over an L0 heap");
            }
        }
        // Card and CPU see each other's writes.
        // SAFETY: the heaps' mappings.
        unsafe {
            (low as *mut u32).write_volatile(0x1234_5678);
            ((high + total - 4) as *mut u32).write_volatile(0x9abc_def0);
        }
        let mut rig = crate::inplace::Rig::new(&device).unwrap();
        let (lo_buf, hi_buf) = (&made_low[0].1, &made_high[1].1);
        let hi_last = made_high[1].2 - 4;
        // SAFETY: live buffers, ranges inside both: the low heap's first word
        // and the high pool's last into the low heap at 64 and 68, then the
        // card writes its own words at 128 (the CPU reads them after).
        rig.run(|list| unsafe {
            list.CopyBufferRegion(lo_buf, 64, lo_buf, 0, 4);
            list.CopyBufferRegion(lo_buf, 68, hi_buf, hi_last, 4);
            list.CopyBufferRegion(&made_high[0].1, 0, lo_buf, 0, 8);
        })
        .unwrap();
        // SAFETY: the mappings, after the card ran.
        let got = unsafe { [((low + 64) as *const u32).read_volatile(), ((low + 68) as *const u32).read_volatile(), (high as *const u32).read_volatile()] };
        assert_eq!(got, [0x1234_5678, 0x9abc_def0, 0x1234_5678]);
    }

    #[test]
    fn l0_pools_by_name_without_zero_copy() {
        let c = Config::from(None, None, None, None).with_l0(Some("arena+heap32"));
        let heap32 = Ask { size: 185 * MIB, flags: 0x7, commit: false, lowest: 0, highest: u32::MAX as u64, align: 0 };
        let pool = Ask { size: 1791 * MIB, flags: 0x23, commit: false, ..arena() };
        assert_eq!(pick(&c, &arena(), 0), Some(Pool::Arena));
        assert_eq!(pick(&c, &heap32, 0), Some(Pool::Heap32));
        assert_eq!(pick(&c, &pool, 0), None, "the pool never in L0 heaps");
        assert!(c.l0(Pool::Arena) && c.l0(Pool::Heap32) && !c.l0(Pool::Pages));
        // The card's cap does not hold them back.
        assert_eq!(pick(&c, &arena(), 10_000 * MIB), Some(Pool::Arena));
        let only = Config::from(None, None, None, None).with_l0(Some("heap32"));
        assert_eq!(pick(&only, &arena(), 0), None);
        assert_eq!(pick(&only, &heap32, 0), Some(Pool::Heap32));
        // `+` between names for zero copy's pools too.
        let zc = Config::from(Some("1"), Some("pool+heap32"), None, None);
        assert_eq!(pick(&zc, &heap32, 0), Some(Pool::Heap32));
        assert!(!zc.l0(Pool::Heap32));
    }

    #[test]
    fn address_math() {
        // 64 KiB: a mapping on a 64 KiB line is taken as is.
        assert_eq!(aligned(0x2000_0001_0000, 0), 0x2000_0001_0000);
        assert_eq!(aligned(0x2000_0000_1000, 0), 0x2000_0001_0000);
        // 2 MiB asked: the buffer has room to move up to the line.
        assert_eq!(aligned(0x1_0001_0000, 2 * MIB), 0x1_0020_0000);
        assert_eq!(buffer_bytes(1277 * MIB, 0), 1277 * MIB);
        assert_eq!(buffer_bytes(1277 * MIB + 1, 0), 1277 * MIB + K64);
        assert_eq!(buffer_bytes(1277 * MIB, 2 * MIB), 1279 * MIB);
        let base = aligned(0x1_0001_0000, 2 * MIB);
        assert!(base + 1277 * MIB <= 0x1_0001_0000 + buffer_bytes(1277 * MIB, 2 * MIB));
        // The title's limits.
        let a = arena();
        assert!(within(0x9_0000_0000, a.size, &a, false));
        assert!(!within(0x200_0000_0000, a.size, &a, false));
        assert!(within(0x200_0000_0000, a.size, &a, true));
        assert!(!within(0x8000_0000, a.size, &a, true));
        // The last byte counts.
        assert!(!within((1 << 40) - a.size + 1, a.size, &a, false));
        assert!(within((1 << 40) - a.size, a.size, &a, false));
        // Inside a region.
        assert!(inside(0x1000_0000, 0x10_0000, 0x1000_0000, 0x10_0000));
        assert!(inside(0x1000_0000, 0x10_0000, 0x1008_0000, 0));
        assert!(!inside(0x1000_0000, 0x10_0000, 0x1008_0000, 0x8_0001));
        assert!(!inside(0x1000_0000, 0x10_0000, 0xfff_ffff, 2));
        assert!(!inside(0x1000_0000, 0x10_0000, u64::MAX, 2));
    }
}
