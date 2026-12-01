//! Resident tails (plan `texturas-8gb.md` idea 1b): for a title texture
//! whose host copy has been made, a tiny host texture with its smallest
//! levels, which outlives the host copy. A slot written with a view of the
//! texture while it has no host copy (let go, or refused for lack of room)
//! shows the tail, blurred, instead of nothing (black), and waits for the
//! real copy as before.
//!
//! The rules:
//! - A tail holds levels `k..` of its texture, `k` the first level that is
//!   at most `VICTORY_TEXTURE_TAILS_PX` (32) on its longer side and not
//!   before the console's packed tail (`Layout::first_tail_mip`): all its
//!   bytes lie in the first block of the texture's memory, the first the
//!   title maps and the last it unmaps.
//! - Only two-dimensional textures of one layer and more than one level
//!   above `k`, in block-compressed formats (BC1-BC7: sampled; a texture
//!   read texel by texel would change size), with a console layout.
//! - It is written by the same list as an upload of its texture, from the
//!   same staging buffer, once, when it is made; it is shown only after
//!   that list was submitted ([`READY`]), and only if every one of its
//!   levels was the title's when the staging buffer was filled (never
//!   zeros of memory not mapped).
//! - It goes stale ([`STALE`], not shown again) when the first block of its
//!   texture's memory is mapped, unmapped or written by the runtime
//!   ([`changed`]), when a later upload finds other bytes in its levels,
//!   or when the title releases its texture. A stale tail held by no slot
//!   goes back (after the submissions running then), and its texture gets
//!   a new one at its next upload.
//! - Tails live in heaps of our own (4 MiB), placed at 4 KiB where the
//!   card allows it, at 64 KiB otherwise, up to `VICTORY_TEXTURE_TAILS_MB`
//!   (192); past that, the tails used longest ago that no slot holds go.
//!
//! `VICTORY_TEXTURE_TAILS=1` shows them, `=observe` makes and keeps them and
//! counts the slots that would have shown one; off by default.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// Written by a list not yet submitted.
pub(crate) const WRITTEN: u8 = 0;
/// Its list was submitted with all its levels the title's: may be shown.
pub(crate) const READY: u8 = 1;
/// Not to be shown again.
pub(crate) const STALE: u8 = 2;

/// 0 off, 1 shown, 2 observe (`VICTORY_TEXTURE_TAILS`).
pub(crate) fn mode() -> u8 {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VICTORY_TEXTURE_TAILS").ok().as_deref().map(str::trim) {
        Some("1" | "on") => 1,
        Some("observe" | "2") => 2,
        _ => 0,
    })
}

/// The longest side of a tail's first level, in texels.
pub(crate) fn px() -> u64 {
    static PX: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *PX.get_or_init(|| {
        std::env::var("VICTORY_TEXTURE_TAILS_PX").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(32).clamp(4, 256)
    })
}

/// The most bytes of tail heaps.
fn cap() -> u64 {
    static MB: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MB.get_or_init(|| {
        std::env::var("VICTORY_TEXTURE_TAILS_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(192).clamp(4, 2048)
    }) << 20
}

/// Since the start (or now): tails alive, heap bytes now, made, shown in a
/// slot, slots that would have shown one (observe), made stale by the
/// runtime's mapping or writing, by other bytes at an upload, by levels not
/// the title's, by the title releasing the texture; textures without one
/// by shape, by format; placed at 4 KiB, at 64 KiB; refused for the cap;
/// gone back.
pub(crate) static STATS: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
pub(crate) enum S {
    Alive = 0,
    HeapBytes,
    Made,
    Shown,
    WouldShow,
    StaleMapped,
    StaleBytes,
    StaleNotHeld,
    StaleReleased,
    NoShape,
    NoFormat,
    Small,
    Large,
    Full,
    Gone,
    TailBytes,
}

fn add(s: S, n: u64) {
    STATS[s as usize].fetch_add(n, Relaxed);
}

/// Whether DXGI format `format` is block-compressed (BC1-BC7).
pub(crate) fn block_compressed(format: i32) -> bool {
    matches!(format, 70..=84 | 94..=99)
}

/// The first level of a tail of a texture `width` x `height` with `mips`
/// levels whose console layout packs its levels from `first_tail_mip` on
/// into its first block: the first level at most `px` on its longer side,
/// not before `first_tail_mip`. `None` if it would be level 0, past the
/// last level, or not a whole number of 4x4 blocks on both sides (a
/// block-compressed texture's first level must be).
pub(crate) fn first_level(width: u64, height: u64, mips: u32, first_tail_mip: u32, px: u64) -> Option<u32> {
    let small = (0..mips).find(|&l| (width >> l).max(1).max((height >> l).max(1)) <= px)?;
    let k = small.max(first_tail_mip);
    let (w, h) = ((width >> k).max(1), (height >> k).max(1));
    (k >= 1 && k < mips && w % 4 == 0 && h % 4 == 0).then_some(k)
}

/// The view of a tail holding levels `first..first + levels` of its
/// texture, for a title view `title` of that texture (`None`: all of it):
/// the same levels where the tail has them (`MostDetailedMip' = max(M, k) -
/// k`, the levels left, `ResourceMinLODClamp' = max(clamp - k, 0)`).
/// `None` unless the title's view is two-dimensional and shows a level the
/// tail has.
pub(crate) fn view_desc(
    title: Option<D3D12_SHADER_RESOURCE_VIEW_DESC>,
    format: DXGI_FORMAT,
    first: u32,
    levels: u32,
) -> Option<D3D12_SHADER_RESOURCE_VIEW_DESC> {
    let mut desc = title.unwrap_or(D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: 5768,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: u32::MAX, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
        },
    });
    if desc.ViewDimension != D3D12_SRV_DIMENSION_TEXTURE2D {
        return None;
    }
    // SAFETY: the two-dimensional member, as the dimension says.
    let t = unsafe { &mut desc.Anonymous.Texture2D };
    if t.PlaneSlice != 0 {
        return None;
    }
    let most = t.MostDetailedMip;
    let end = if t.MipLevels == u32::MAX { u32::MAX } else { most.saturating_add(t.MipLevels) };
    let from = most.max(first);
    if from >= first + levels || end <= from {
        return None;
    }
    t.MostDetailedMip = from - first;
    t.MipLevels = if end == u32::MAX { u32::MAX } else { (end.min(first + levels)) - from };
    t.ResourceMinLODClamp = (t.ResourceMinLODClamp - first as f32).max(0.0);
    if desc.Format.0 == 0 {
        desc.Format = format;
    }
    // A typeless format makes no view (the texture's own, when the title
    // gave none, may be one).
    if matches!(desc.Format.0, 70 | 73 | 76 | 79 | 82 | 94 | 97) {
        return None;
    }
    Some(desc)
}

/// A tail: its host texture and what it holds.
pub(crate) struct Tail {
    pub(crate) texture: ID3D12Resource,
    /// Its texture's first level it holds, and how many.
    pub(crate) first: u32,
    pub(crate) levels: u32,
    pub(crate) format: DXGI_FORMAT,
    /// Where it lies: the heap's place, first page, pages.
    place: (usize, u32, u32),
    /// The first block of its texture's memory: start and bytes.
    block: (u64, u64),
    pub(crate) state: AtomicU8,
    /// The hash of the bytes it was written with.
    pub(crate) hash: AtomicU64,
    /// When a slot last showed it (`crate::host::moment`).
    pub(crate) used: AtomicU64,
    /// When it was made (`crate::host::now_ms`).
    pub(crate) made_ms: u64,
}

// SAFETY: a texture of the device named only in calls any thread may make,
// and plain numbers.
unsafe impl Send for Tail {}
// SAFETY: as above.
unsafe impl Sync for Tail {}

impl Tail {
    pub(crate) fn ready(&self) -> bool {
        self.state.load(Relaxed) == READY
    }

    /// Not to be shown again; `why` is counted.
    pub(crate) fn stale(&self, why: S) {
        if self.state.swap(STALE, Relaxed) != STALE {
            add(why, 1);
        }
    }
}

impl Drop for Tail {
    fn drop(&mut self) {
        let (heap, first, pages) = self.place;
        give_back(heap, first, pages);
        STATS[S::Alive as usize].fetch_sub(1, Relaxed);
        STATS[S::TailBytes as usize].fetch_sub(u64::from(pages) * PAGE, Relaxed);
    }
}

/// A heap's pages.
const PAGE: u64 = 4096;
/// Pages of a heap (4 MiB).
const HEAP_PAGES: u32 = 1024;

/// One heap of tails and its free runs of pages (first, pages), in order.
struct TailHeap {
    heap: ID3D12Heap,
    free: Vec<(u32, u32)>,
}

// SAFETY: a heap of the device; its runs are behind `HEAPS`' lock.
unsafe impl Send for TailHeap {}

static HEAPS: Mutex<Vec<Option<TailHeap>>> = Mutex::new(Vec::new());

/// Takes `pages` pages starting on a multiple of `align` pages from the
/// free runs `free`; the first page.
fn take_run(free: &mut Vec<(u32, u32)>, pages: u32, align: u32) -> Option<u32> {
    for i in 0..free.len() {
        let (start, len) = free[i];
        let at = start.next_multiple_of(align);
        if at + pages > start + len {
            continue;
        }
        let (before, after) = (at - start, start + len - (at + pages));
        free.remove(i);
        if after > 0 {
            free.insert(i, (at + pages, after));
        }
        if before > 0 {
            free.insert(i, (start, before));
        }
        return Some(at);
    }
    None
}

/// Gives a run back to free runs `free`, joining touching runs.
fn put_run(free: &mut Vec<(u32, u32)>, first: u32, pages: u32) {
    free.push((first, pages));
    free.sort_unstable();
    let mut joined: Vec<(u32, u32)> = Vec::with_capacity(free.len());
    for &(from, n) in free.iter() {
        match joined.last_mut() {
            Some(last) if last.0 + last.1 == from => last.1 += n,
            _ => joined.push((from, n)),
        }
    }
    *free = joined;
}

fn give_back(heap: usize, first: u32, pages: u32) {
    let mut heaps = HEAPS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Some(h)) = heaps.get_mut(heap) else {
        return;
    };
    put_run(&mut h.free, first, pages);
    if h.free == [(0, HEAP_PAGES)] && heaps.iter().flatten().count() > 1 {
        heaps[heap] = None;
        STATS[S::HeapBytes as usize].fetch_sub(u64::from(HEAP_PAGES) * PAGE, Relaxed);
    }
}

/// A tail of levels `first..` of a host texture described by `desc`,
/// placed in a heap of ours, in the copy destination state. `None` if the
/// card will not make it or the cap is reached.
pub(crate) fn make(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, first: u32, block: (u64, u64)) -> Option<Tail> {
    let levels = u32::from(desc.MipLevels) - first;
    let mut tail = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: PAGE,
        Width: (desc.Width >> first).max(1),
        Height: (desc.Height >> first).max(1),
        DepthOrArraySize: 1,
        MipLevels: levels as u16,
        Format: desc.Format,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    };
    // SAFETY: a plain query.
    let mut info = unsafe { device.GetResourceAllocationInfo(0, &[tail]) };
    if info.Alignment != PAGE {
        tail.Alignment = 0;
        // SAFETY: as above.
        info = unsafe { device.GetResourceAllocationInfo(0, &[tail]) };
    }
    if info.SizeInBytes == u64::MAX || info.SizeInBytes == 0 || info.SizeInBytes > u64::from(HEAP_PAGES) * PAGE {
        add(S::NoShape, 1);
        return None;
    }
    let small = info.Alignment == PAGE;
    let align = (info.Alignment / PAGE).max(1) as u32;
    let pages = info.SizeInBytes.div_ceil(PAGE) as u32;
    let mut heaps = HEAPS.lock().unwrap_or_else(|e| e.into_inner());
    let mut found = None;
    for (i, h) in heaps.iter_mut().enumerate() {
        if let Some(h) = h
            && let Some(at) = take_run(&mut h.free, pages, align)
        {
            found = Some((i, at));
            break;
        }
    }
    if found.is_none() {
        if STATS[S::HeapBytes as usize].load(Relaxed) + u64::from(HEAP_PAGES) * PAGE > cap() {
            add(S::Full, 1);
            return None;
        }
        let heap_desc = D3D12_HEAP_DESC {
            SizeInBytes: u64::from(HEAP_PAGES) * PAGE,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
        };
        let mut made: Option<ID3D12Heap> = None;
        // SAFETY: plain creation; the out pointer is ours.
        if unsafe { device.CreateHeap::<ID3D12Heap>(&raw const heap_desc, &raw mut made) }.is_err() {
            add(S::Full, 1);
            return None;
        }
        let mut h = TailHeap { heap: made?, free: vec![(0, HEAP_PAGES)] };
        let at = take_run(&mut h.free, pages, align)?;
        STATS[S::HeapBytes as usize].fetch_add(u64::from(HEAP_PAGES) * PAGE, Relaxed);
        let index = match heaps.iter().position(Option::is_none) {
            Some(index) => {
                heaps[index] = Some(h);
                index
            }
            None => {
                heaps.push(Some(h));
                heaps.len() - 1
            }
        };
        found = Some((index, at));
    }
    let (index, at) = found?;
    let heap = heaps[index].as_ref()?.heap.clone();
    drop(heaps);
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: a range of our heap no other resource holds; plain creation.
    let made = unsafe {
        device.CreatePlacedResource(
            &heap,
            u64::from(at) * PAGE,
            &raw const tail,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut texture,
        )
    };
    let Some(texture) = made.ok().and(texture) else {
        give_back(index, at, pages);
        add(S::NoShape, 1);
        return None;
    };
    add(if small { S::Small } else { S::Large }, 1);
    add(S::Made, 1);
    add(S::Alive, 1);
    add(S::TailBytes, u64::from(pages) * PAGE);
    Some(Tail {
        texture,
        first,
        levels,
        format: desc.Format,
        place: (index, at, pages),
        block,
        state: AtomicU8::new(WRITTEN),
        hash: AtomicU64::new(0),
        used: AtomicU64::new(crate::host::moment()),
        made_ms: crate::host::now_ms(),
    })
}

/// Every tail, by the start of its texture's first block: they are kept
/// here, and go only from here ([`sweep`]).
static ALL: Mutex<std::collections::BTreeMap<u64, Vec<Arc<Tail>>>> = Mutex::new(std::collections::BTreeMap::new());

/// The largest first block a tail is kept for: ranges are looked up from
/// this far before their start.
const MOST_BLOCK: u64 = 64 << 10;

pub(crate) fn register(tail: &Arc<Tail>) {
    ALL.lock().unwrap_or_else(|e| e.into_inner()).entry(tail.block.0).or_default().push(tail.clone());
}

/// The runtime mapped, unmapped or wrote the ranges `ranges` (start, end)
/// of title memory: the tails whose first block lies there go stale.
pub(crate) fn changed(ranges: &[(u64, u64)]) {
    if mode() == 0 || ranges.is_empty() {
        return;
    }
    let all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    for &(start, end) in ranges {
        for tails in all.range(start.saturating_sub(MOST_BLOCK)..end).map(|(_, t)| t) {
            for tail in tails {
                let (at, len) = tail.block;
                if at < end && at + len > start {
                    tail.stale(S::StaleMapped);
                }
            }
        }
    }
}

/// Once a second, before a submission starts: the stale tails no slot and
/// no list holds go back (after the submissions running now), and past the
/// cap the ones used longest ago that nothing holds.
pub(crate) fn sweep() {
    if mode() == 0 {
        return;
    }
    let over = STATS[S::TailBytes as usize].load(Relaxed).saturating_sub(cap() - cap() / 8);
    let mut gone = Vec::new();
    let mut idle: Vec<(u64, u64, usize)> = Vec::new();
    {
        let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
        for (&start, tails) in all.iter_mut() {
            let mut i = 0;
            while i < tails.len() {
                let free = Arc::strong_count(&tails[i]) == 1 && crate::host::references(&tails[i].texture) == 1;
                let state = tails[i].state.load(Relaxed);
                // (A tail still being written: its list holds it.)
                let lost = state == WRITTEN && crate::host::now_ms().saturating_sub(tails[i].made_ms) > 10_000;
                if free && (state == STALE || lost) {
                    gone.push(tails.swap_remove(i));
                    continue;
                }
                if free && over > 0 && state == READY {
                    idle.push((tails[i].used.load(Relaxed) & 0xffff_ffff, start, i));
                }
                i += 1;
            }
        }
        if over > 0 {
            idle.sort_unstable();
            let mut freed = 0u64;
            // Taken out in reverse order of place within each block, so the
            // places of the others stay right.
            let mut out: Vec<(u64, usize)> = Vec::new();
            for &(_, start, i) in &idle {
                if freed >= over {
                    break;
                }
                if let Some(t) = all.get(&start).and_then(|t| t.get(i)) {
                    freed += u64::from(t.place.2) * PAGE;
                    out.push((start, i));
                }
            }
            out.sort_unstable_by(|a, b| b.cmp(a));
            for (start, i) in out {
                if let Some(tails) = all.get_mut(&start)
                    && i < tails.len()
                {
                    gone.push(tails.swap_remove(i));
                }
            }
        }
        all.retain(|_, tails| !tails.is_empty());
    }
    add(S::Gone, gone.len() as u64);
    for tail in gone {
        crate::host::retire(tail);
    }
}

/// A slot showed a tail (or would have, in observe mode).
pub(crate) fn shown(tail: &Tail, observe: bool) {
    add(if observe { S::WouldShow } else { S::Shown }, 1);
    let now = crate::host::moment();
    if tail.used.load(Relaxed) != now {
        tail.used.store(now, Relaxed);
    }
}

/// The hash of `bytes`.
pub(crate) fn hash(bytes: &[u8]) -> u64 {
    let h = blake3::hash(bytes);
    let mut first = [0u8; 8];
    first.copy_from_slice(&h.as_bytes()[..8]);
    u64::from_le_bytes(first).max(1)
}

#[cfg(feature = "diagnostics")]
pub(crate) fn log() {
    if mode() == 0 {
        return;
    }
    let s: Vec<u64> = STATS.iter().map(|a| a.load(Relaxed)).collect();
    tracing::info!(
        "texture tails: mode {}; {} alive {} MB in heaps of {} MB; {} made ({} at 4 KiB, {} at 64 KiB), {} refused for the cap, {} gone \
         back; slots shown a tail {}, would have been (observe) {}; made stale by the runtime's mapping {}, by other bytes {}, by levels \
         not the title's {}, by the title releasing its texture {}; textures without one by shape {}, by format or layout {}",
        if mode() == 1 { "on" } else { "observe" },
        s[S::Alive as usize],
        s[S::TailBytes as usize] >> 20,
        s[S::HeapBytes as usize] >> 20,
        s[S::Made as usize],
        s[S::Small as usize],
        s[S::Large as usize],
        s[S::Full as usize],
        s[S::Gone as usize],
        s[S::Shown as usize],
        s[S::WouldShow as usize],
        s[S::StaleMapped as usize],
        s[S::StaleBytes as usize],
        s[S::StaleNotHeld as usize],
        s[S::StaleReleased as usize],
        s[S::NoShape as usize],
        s[S::NoFormat as usize],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tail_starts_at_the_first_small_level_past_the_packed_ones() {
        // 1024x1024, 11 levels: level 5 is 32x32.
        assert_eq!(first_level(1024, 1024, 11, 0, 32), Some(5));
        // The console packs levels from 7 on: the tail starts there.
        assert_eq!(first_level(1024, 1024, 11, 7, 32), Some(7));
        // 512x128: level 4 is 32x8.
        assert_eq!(first_level(512, 128, 10, 0, 32), Some(4));
        // A texture of 32x32 or less: no tail (it would be the texture).
        assert_eq!(first_level(32, 32, 6, 0, 32), None);
        // Past the last level: none.
        assert_eq!(first_level(1024, 1024, 3, 0, 32), None);
        // 1000x1000: level 5 is 31x31, not whole blocks.
        assert_eq!(first_level(1000, 1000, 10, 0, 32), None);
        // Packed levels from 9 on: 2x2, not whole blocks.
        assert_eq!(first_level(1024, 1024, 11, 9, 32), None);
    }

    fn title_view(most: u32, levels: u32, clamp: f32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
        D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT(71),
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: 5768,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: most, MipLevels: levels, PlaneSlice: 0, ResourceMinLODClamp: clamp },
            },
        }
    }

    fn levels_of(d: &D3D12_SHADER_RESOURCE_VIEW_DESC) -> (u32, u32, f32) {
        // SAFETY: two-dimensional views alone are made.
        let t = unsafe { d.Anonymous.Texture2D };
        (t.MostDetailedMip, t.MipLevels, t.ResourceMinLODClamp)
    }

    #[test]
    fn a_tail_view_keeps_the_titles_first_level_and_lod_clamp() {
        let f = DXGI_FORMAT(71);
        // The tail holds levels 5..11 (6 levels).
        // A view of everything: the tail's levels from its first.
        let all = view_desc(Some(title_view(0, u32::MAX, 0.0)), f, 5, 6).unwrap();
        assert_eq!(levels_of(&all), (0, u32::MAX, 0.0));
        // A view from level 7 on: the tail's level 2 on.
        let from7 = view_desc(Some(title_view(7, u32::MAX, 0.0)), f, 5, 6).unwrap();
        assert_eq!(levels_of(&from7), (2, u32::MAX, 0.0));
        // Levels 2..8: the tail has 5..8, three of them.
        let part = view_desc(Some(title_view(2, 6, 3.0)), f, 5, 6).unwrap();
        assert_eq!(levels_of(&part), (0, 3, 0.0));
        // A clamp past the tail's first level moves with it.
        let clamped = view_desc(Some(title_view(0, u32::MAX, 6.5)), f, 5, 6).unwrap();
        assert_eq!(levels_of(&clamped), (0, u32::MAX, 1.5));
        // Levels 0..4 only: none the tail has.
        assert!(view_desc(Some(title_view(0, 4, 0.0)), f, 5, 6).is_none());
        // Not two-dimensional: none.
        let mut cube = title_view(0, u32::MAX, 0.0);
        cube.ViewDimension = D3D12_SRV_DIMENSION_TEXTURECUBE;
        assert!(view_desc(Some(cube), f, 5, 6).is_none());
        // No title view: all of the tail, in its format, unless typeless.
        let whole = view_desc(None, f, 5, 6).unwrap();
        assert_eq!((whole.Format, levels_of(&whole)), (f, (0, u32::MAX, 0.0)));
        assert!(view_desc(None, DXGI_FORMAT(70), 5, 6).is_none());
    }

    #[test]
    fn tail_pages_are_taken_aligned_and_given_back_whole() {
        let mut free = vec![(0, 1024)];
        assert_eq!(take_run(&mut free, 1, 1), Some(0));
        // 64 KiB alignment: 16 pages.
        assert_eq!(take_run(&mut free, 16, 16), Some(16));
        assert_eq!(free, vec![(1, 15), (32, 992)]);
        assert_eq!(take_run(&mut free, 2, 1), Some(1));
        put_run(&mut free, 16, 16);
        put_run(&mut free, 0, 1);
        put_run(&mut free, 1, 2);
        assert_eq!(free, vec![(0, 1024)]);
        assert_eq!(take_run(&mut free, 2000, 1), None);
    }

    /// On the software adapter: a tail of a 1024x1024 BC1 texture with 11
    /// levels holds levels 5..11, placed at 4 KiB (or 64 KiB where the
    /// adapter will not), and the bytes copied into its levels from a
    /// staging buffer laid out as the whole texture's are those levels'.
    #[test]
    fn warp_a_tail_holds_the_small_levels_of_its_texture() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        use windows::core::Interface;
        let Ok(adapter) = crate::host::warp_adapter() else {
            eprintln!("no software adapter: skipped");
            return;
        };
        // SAFETY: plain object creation and use on a device of our own,
        // waited for before anything is read or dropped.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            if D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).is_err() {
                eprintln!("no software device: skipped");
                return;
            }
            let device = device.unwrap();
            let whole = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Alignment: 0,
                Width: 1024,
                Height: 1024,
                DepthOrArraySize: 1,
                MipLevels: 11,
                Format: DXGI_FORMAT(71),
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                Flags: D3D12_RESOURCE_FLAG_NONE,
            };
            let first = first_level(1024, 1024, 11, 0, 32).unwrap();
            assert_eq!(first, 5);
            let before = [S::Small as usize, S::Large as usize].map(|i| STATS[i].load(Relaxed));
            let tail = make(&device, &whole, first, (0x1000, 4096)).expect("a tail");
            let after = [S::Small as usize, S::Large as usize].map(|i| STATS[i].load(Relaxed));
            assert_eq!(after[0] + after[1], before[0] + before[1] + 1, "placed at 4 KiB or 64 KiB");
            eprintln!("tail placed at {} KiB", if after[0] > before[0] { 4 } else { 64 });
            let d = tail.texture.GetDesc();
            assert_eq!((d.Width, d.Height, d.MipLevels, tail.first, tail.levels), (32, 32, 6, 5, 6));
            // The whole texture's staging layout, as the upload has it.
            let mut footprints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 11];
            let mut rows = vec![0u32; 11];
            let mut total = 0u64;
            device.GetCopyableFootprints(&whole, 0, 11, 0, Some(footprints.as_mut_ptr()), Some(rows.as_mut_ptr()), None, Some(&mut total));
            let upload_heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
            let readback_heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
            let buffer = |bytes: u64| D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut staging: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(&upload_heap, D3D12_HEAP_FLAG_NONE, &buffer(total), D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut staging)
                .unwrap();
            let staging = staging.unwrap();
            let mut data = std::ptr::null_mut();
            staging.Map(0, None, Some(&mut data)).unwrap();
            // Each level's bytes are its level number.
            for (level, f) in footprints.iter().enumerate() {
                let len = u64::from(f.Footprint.RowPitch) * u64::from(rows[level]);
                std::ptr::write_bytes(data.cast::<u8>().add(f.Offset as usize), level as u8, len as usize);
            }
            let mut back: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(&readback_heap, D3D12_HEAP_FLAG_NONE, &buffer(total), D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
                .unwrap();
            let back = back.unwrap();
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .unwrap();
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            let location = |r: &ID3D12Resource, sub: Option<u32>, f: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>| match sub {
                Some(i) => D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(r),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: i },
                },
                None => D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(r),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f.unwrap() },
                },
            };
            // As `texture.rs` `tail_step`: the tail's level l - 5 from the
            // texture's level l.
            for level in first..11 {
                let f = footprints[level as usize];
                list.CopyTextureRegion(&location(&tail.texture, Some(level - first), None), 0, 0, 0, &location(&staging, None, Some(f)), None);
            }
            list.ResourceBarrier(&[crate::host::transition(&tail.texture, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            // And back, each level of the tail into the same place.
            for level in first..11 {
                let f = footprints[level as usize];
                list.CopyTextureRegion(&location(&back, None, Some(f)), 0, 0, 0, &location(&tail.texture, Some(level - first), None), None);
            }
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            queue.Signal(&fence, 1).unwrap();
            fence.SetEventOnCompletion(1, event).unwrap();
            WaitForSingleObject(event, INFINITE);
            assert_eq!(device.GetDeviceRemovedReason(), Ok(()));
            let mut read = std::ptr::null_mut();
            back.Map(0, None, Some(&mut read)).unwrap();
            for level in first..11 {
                let f = footprints[level as usize];
                // BC1: 8 bytes per 4x4 block in a row.
                let blocks = u64::from(f.Footprint.Width.div_ceil(4)) * 8;
                let row = std::slice::from_raw_parts(read.cast::<u8>().add(f.Offset as usize), blocks as usize);
                assert!(row.iter().all(|&b| b == level as u8), "level {level}");
            }
            drop(tail);
        }
    }

    #[test]
    fn only_block_compressed_formats_get_tails() {
        for f in [71, 72, 74, 77, 80, 83, 95, 98] {
            assert!(block_compressed(f), "{f}");
        }
        for f in [28, 2, 10, 61, 87, 100] {
            assert!(!block_compressed(f), "{f}");
        }
    }
}
