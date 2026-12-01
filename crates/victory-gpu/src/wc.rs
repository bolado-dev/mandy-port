//! Shader writes left on the card for write-combined title memory
//! (`VICTORY_WC_NO_BACK=1`, off by default; foxhound's, -5 ms a frame there).
//!
//! The write-back of shader writes ([`crate::shadow::Shadow::gpu_writes`]:
//! hashes after sends, compare passes, fetches of the pieces that differ and
//! their merge into title memory) keeps title memory the newest for the
//! title's CPU. foxhound found about half of what a gameplay frame compared
//! (360 of 730 MB) in the title's write-combined memory (protection 0x2404),
//! memory the CPU writes and does not read (uncached reads on the console).
//! With the switch, what shaders write into a copy in the card's memory of
//! such memory stays on the card: not compared, fetched or merged.
//!
//! What it risks: the title's CPU reading what shaders wrote there reads
//! older bytes; a page the CPU writes goes up whole and takes back what
//! shaders wrote in it; another host copy of the same bytes does not see
//! the shaders' writes. `VICTORY_WC_NO_BACK_MIN_KB` keeps the write-back
//! for copies under that size (foxhound: with every copy left, cutscenes
//! went near black on a 4070 SUPER: small results the title reads back,
//! such as exposure, came back stale).

use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) fn no_back() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_WC_NO_BACK").is_some_and(|v| v == "1"))
}

/// The smallest copy whose shader writes [`no_back`] leaves on the card,
/// in bytes (`VICTORY_WC_NO_BACK_MIN_KB`; unset or 0: all).
pub(crate) fn no_back_min() -> u64 {
    static MIN: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MIN.get_or_init(|| {
        std::env::var("VICTORY_WC_NO_BACK_MIN_KB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0) * 1024
    })
}

/// Bytes declared written by shaders and left on the card.
pub(crate) static LEFT: AtomicU64 = AtomicU64::new(0);

/// Title memory asked for write-combined (the console's 0x400 protection
/// bit), as `[start, end)`; regions are hundreds of MB to GB, a handful.
static WRITE_COMBINED: RwLock<Vec<(u64, u64)>> = RwLock::new(Vec::new());

/// The title asked for `[at, at + len)` write-combined (noted only with
/// [`no_back`]).
pub fn title_memory_write_combined(at: usize, len: usize) {
    if !no_back() || len == 0 {
        return;
    }
    let mut all = WRITE_COMBINED.write().unwrap_or_else(|e| e.into_inner());
    all.push((at as u64, at.saturating_add(len) as u64));
    tracing::info!(
        at = format_args!("{at:#x}"),
        len = format_args!("{len:#x}"),
        "write-combined title memory noted (VICTORY_WC_NO_BACK)"
    );
}

/// The title let go of `[at, at + len)` (`len` 0: of the allocation at
/// `at`): write-combined regions in it are forgotten.
pub fn title_memory_wc_freed(at: usize, len: usize) {
    if !no_back() {
        return;
    }
    let (at, end) = (at as u64, at.saturating_add(len) as u64);
    let mut all = WRITE_COMBINED.write().unwrap_or_else(|e| e.into_inner());
    all.retain(|&(from, to)| if len == 0 { from != at } else { to <= at || from >= end });
}

/// Whether all of `[start, start + len)` lies in write-combined title memory.
pub(crate) fn is_write_combined(start: u64, len: u64) -> bool {
    let all = WRITE_COMBINED.read().unwrap_or_else(|e| e.into_inner());
    all.iter().any(|&(from, to)| from <= start && start + len <= to)
}

/// The per-frame line's part.
pub(crate) fn take_left() -> u64 {
    LEFT.swap(0, Ordering::Relaxed)
}

// ---------------------------------------------------------------------------
// `VICTORY_WC_READBACK=1` (off by default): the title's CPU readback buffers,
// recognised when they are made, keep the write-back under [`no_back`].
//
// All CPU reads of GPU output go through one engine class (research note
// `re-readback-ring.md` §1): its slots are made by a functor called from the
// slot loop, and each slot's buffer (memory + optional resource + view) is
// made under two calls whose return addresses are fixed in the image:
// `f+0x1adc322` (the slot loop's call of the functor) and `f+0x236eeb5` (the
// functor's call of the generic buffer path). The title runs natively and
// calls the device on its own thread and stack, so when the device makes a
// placed unordered view or a resource at an address, the title's return
// addresses are in the words just above our frames: a scan of the first
// [`scan_len`] bytes above the stack pointer for either value says the view
// or resource is one of those buffers.

/// The slot loop's return from the functor that makes a readback slot.
pub(crate) const READBACK_SLOT_RETURN: usize = 0x1adc322;
/// The functor's return from the generic buffer path.
pub(crate) const READBACK_BUFFER_RETURN: usize = 0x236eeb5;

/// Where the title's main image is mapped (0: not yet).
static TITLE_IMAGE: AtomicU64 = AtomicU64::new(0);

/// Records the title's main image base (for [`readback_created`]).
pub fn set_title_image(base: usize) {
    TITLE_IMAGE.store(base as u64, Ordering::Release);
}

pub(crate) fn readback() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("VICTORY_WC_READBACK").is_some_and(|v| v == "1");
        if on {
            tracing::info!(scan = scan_len(), "title readback buffers keep the write-back (VICTORY_WC_READBACK=1)");
        }
        on
    })
}

/// Bytes of the stack scanned above the stack pointer
/// (`VICTORY_WC_READBACK_SCAN_KB`, default 16).
fn scan_len() -> usize {
    static LEN: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *LEN.get_or_init(|| {
        std::env::var("VICTORY_WC_READBACK_SCAN_KB")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&kb| kb > 0)
            .unwrap_or(16)
            * 1024
    })
}

/// Disjoint `[start, end)` ranges, merged when they touch.
#[derive(Default)]
pub(crate) struct Ranges(std::collections::BTreeMap<u64, u64>);

impl Ranges {
    /// Adds `[start, end)`; false when it was already held whole.
    pub(crate) fn insert(&mut self, mut start: u64, mut end: u64) -> bool {
        if start >= end || self.holds(start, end) {
            return false;
        }
        let touching: Vec<(u64, u64)> =
            self.0.range(..=end).rev().take_while(|&(_, &e)| e >= start).map(|(&s, &e)| (s, e)).collect();
        for (s, e) in touching {
            self.0.remove(&s);
            start = start.min(s);
            end = end.max(e);
        }
        self.0.insert(start, end);
        true
    }

    fn holds(&self, start: u64, end: u64) -> bool {
        self.0.range(..=start).next_back().is_some_and(|(_, &e)| e >= end)
    }

    /// The parts of `[start, end)` the set holds, in order.
    pub(crate) fn overlaps(&self, start: u64, end: u64) -> Vec<(u64, u64)> {
        let mut out: Vec<(u64, u64)> = self
            .0
            .range(..end)
            .rev()
            .take_while(|&(_, &e)| e > start)
            .map(|(&s, &e)| (s.max(start), e.min(end)))
            .collect();
        out.reverse();
        out
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

/// The readback buffers registered so far (never forgotten: memory reused
/// for something else only keeps a write-back it could have skipped).
static READBACKS: RwLock<Ranges> = RwLock::new(Ranges(std::collections::BTreeMap::new()));
/// Whether any is registered (checked before the lock).
static ANY_READBACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Registrations logged (each new range once).
static READBACK_COUNT: AtomicU64 = AtomicU64::new(0);

/// Shader write declarations kept for readback buffers, and their bytes.
pub(crate) static READBACK_KEPT: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Which readback return address, as an image offset, is in the first
/// `words` of `stack`.
fn readback_return(stack: &[u64], base: u64) -> Option<usize> {
    let slot = base + READBACK_SLOT_RETURN as u64;
    let buffer = base + READBACK_BUFFER_RETURN as u64;
    stack.iter().find_map(|&w| {
        if w == slot {
            Some(READBACK_SLOT_RETURN)
        } else if w == buffer {
            Some(READBACK_BUFFER_RETURN)
        } else {
            None
        }
    })
}

/// The device made something over `[address, address + len)` (`what`: a
/// placed unordered view, a resource at an address) on the title's thread:
/// registered as a readback buffer when the title's readback returns are
/// on the stack. Only with [`readback`] and [`no_back`].
#[inline(never)]
pub(crate) fn readback_created(address: u64, len: u64, what: &str) {
    if !no_back() || !readback() || address == 0 || len == 0 {
        return;
    }
    let base = TITLE_IMAGE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let Some(found) = scan_stack(base) else {
        return;
    };
    register(address, len, found, what);
}

fn register(address: u64, len: u64, found: usize, what: &str) {
    let new = READBACKS.write().unwrap_or_else(|e| e.into_inner()).insert(address, address.saturating_add(len));
    if new {
        ANY_READBACK.store(true, Ordering::Release);
        let total = READBACK_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
        tracing::info!(
            address = format_args!("{address:#x}"),
            len = format_args!("{len:#x}"),
            returns_to = format_args!("f+{found:#x}"),
            what,
            total,
            "title readback buffer registered (VICTORY_WC_READBACK)"
        );
    }
}

/// Scans the words above the stack pointer, up to the thread's stack top.
#[cfg(windows)]
#[inline(never)]
fn scan_stack(base: u64) -> Option<usize> {
    use windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits;
    let here = 0u64;
    let sp = std::ptr::addr_of!(here) as usize & !7;
    let (mut low, mut high) = (0usize, 0usize);
    // SAFETY: two out values.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    if sp < low || sp >= high {
        return None;
    }
    let end = high.min(sp.saturating_add(scan_len()));
    // SAFETY: `[sp, end)` is committed stack of this thread, above our frame.
    let words = unsafe { std::slice::from_raw_parts(sp as *const u64, (end - sp) / 8) };
    readback_return(words, base)
}

#[cfg(not(windows))]
fn scan_stack(_: u64) -> Option<usize> {
    None
}

/// The parts of `[address, address + len)` in registered readback buffers
/// (empty without any).
pub(crate) fn readback_parts(address: u64, len: u64) -> Vec<(u64, u64)> {
    if !ANY_READBACK.load(Ordering::Acquire) {
        return Vec::new();
    }
    READBACKS.read().unwrap_or_else(|e| e.into_inner()).overlaps(address, address.saturating_add(len))
}

/// The per-frame line's part: declarations kept and their bytes.
pub(crate) fn take_readback_kept() -> (u64, u64) {
    (READBACK_KEPT[0].swap(0, Ordering::Relaxed), READBACK_KEPT[1].swap(0, Ordering::Relaxed))
}

/// Registered readback ranges (for the frame line).
pub(crate) fn readback_ranges() -> usize {
    if !ANY_READBACK.load(Ordering::Acquire) {
        return 0;
    }
    READBACKS.read().unwrap_or_else(|e| e.into_inner()).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readback_ranges_merge_and_overlap() {
        let mut r = Ranges::default();
        assert!(r.insert(0x1000, 0x1100));
        assert!(!r.insert(0x1010, 0x1020), "held whole");
        assert!(r.insert(0x2000, 0x2040));
        assert!(r.insert(0x1100, 0x1200), "touching merges");
        assert_eq!(r.len(), 2);
        assert!(r.overlaps(0x0, 0x1000).is_empty());
        assert!(r.overlaps(0x1200, 0x2000).is_empty());
        assert_eq!(r.overlaps(0x1180, 0x2010), vec![(0x1180, 0x1200), (0x2000, 0x2010)]);
        assert_eq!(r.overlaps(0, u64::MAX), vec![(0x1000, 0x1200), (0x2000, 0x2040)]);
        // Bridging two ranges makes one.
        assert!(r.insert(0x11f0, 0x2010));
        assert_eq!(r.len(), 1);
        assert_eq!(r.overlaps(0x1500, 0x1501), vec![(0x1500, 0x1501)]);
        assert!(!r.insert(5, 5), "empty");
    }

    #[test]
    fn readback_returns_found_on_the_stack() {
        let base = 0x7ff6_0000_0000u64;
        let mut stack = [0u64; 64];
        assert_eq!(readback_return(&stack, base), None);
        stack[40] = base + READBACK_BUFFER_RETURN as u64;
        assert_eq!(readback_return(&stack, base), Some(READBACK_BUFFER_RETURN));
        stack[10] = base + READBACK_SLOT_RETURN as u64;
        assert_eq!(readback_return(&stack, base), Some(READBACK_SLOT_RETURN));
        stack[10] = base + READBACK_SLOT_RETURN as u64 + 1;
        stack[40] = 0;
        assert_eq!(readback_return(&stack, base), None);
    }
}
