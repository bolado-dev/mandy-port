//! The title's view heap seen through a window of the host's
//! (`VICTORY_HEAP_WINDOW=1`, off by default).
//!
//! The title's shader-visible view heap holds 1,245,184 slots; NVIDIA caps
//! a host view heap at 1,000,000, of which the dynamic slots take 2^18, so
//! the mirror (host slot = title slot) has host slots for title slots below
//! 737,855 only. Every table reaching past that is made afresh for every
//! draw (11,355 tables with constant views a frame, 2026-11-30). The title
//! does not use its heap evenly (`research_notes/re/R5-streaming-carga.md`,
//! texture writes over 300 s): a persistent library at 0x00000-0x1ffff,
//! nothing at 0x20000-0x4ffff, shared per-frame arrays at 0x50000-0x57fff
//! and a ring of per-draw tables from 0x58000 up.
//!
//! With the window the heap is cut in blocks of [`BLOCK`] slots. A block
//! wholly below the cap keeps its host block (host slot = title slot);
//! a block past it, the first time it is met, borrows the host block of a
//! title block below the cap that the title has neither written nor read a
//! table from so far (from [`floor`] up, neighbours of its own neighbours'
//! first, so a table across two lent blocks stays contiguous where it
//! can), and the slots it already holds are mirrored there.
//!
//! What the translated shaders see: a table's slots are reached from the
//! byte offset in its root constant (`State::user_value`), which becomes
//! the table's host slot here, so tables need no new shaders. A table whose
//! slots do not map to consecutive host slots is made afresh as before.
//! Shaders that pick views from the heap by an index they compute
//! (`RootType::ResourceHeap`, the texture library) use the title's
//! absolute index: those keep their host slots, which is why only blocks
//! the title has not touched are lent. Should the title later touch a lent
//! block, the block is counted as a conflict and its slots are taken as
//! having no host slot (tables made afresh, writes not mirrored); an index
//! a shader computes into it reads the borrowing block's view.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

/// Slots in a block (16,384).
pub(crate) const SHIFT: u32 = 14;
pub(crate) const BLOCK: u32 = 1 << SHIFT;
const MASK: u32 = BLOCK - 1;
const NONE: u32 = u32::MAX;

/// Whether `VICTORY_HEAP_WINDOW=1`.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_HEAP_WINDOW").is_some_and(|v| v == "1"))
}

/// The lowest title slot whose block may be lent (`VICTORY_HEAP_WINDOW_FLOOR`,
/// default 0x20000: the texture library below it is filled late, at the
/// world's load, after the ring has gone past the cap).
pub(crate) fn floor() -> u32 {
    static FLOOR: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *FLOOR.get_or_init(|| {
        std::env::var("VICTORY_HEAP_WINDOW_FLOOR")
            .ok()
            .and_then(|v| {
                let v = v.trim();
                v.strip_prefix("0x").map_or_else(|| v.parse().ok(), |h| u32::from_str_radix(h, 16).ok())
            })
            .unwrap_or(0x20000)
    })
}

/// What a title slot is in the host heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    /// Its host slot.
    Slot(u32),
    /// Its host slot, in a block this lookup lent it: `(slot, title block,
    /// host block)`; the caller mirrors the block's slots there.
    Lent(u32, u32, u32),
    /// No host slot.
    Past,
}

pub(crate) struct Window {
    /// Title slots.
    title: u32,
    /// Host slots for title slots (`HostHeap::count`).
    cap: u32,
    /// Lowest block that may be lent.
    floor: u32,
    /// Title block -> host block, or `NONE`.
    map: Vec<AtomicU32>,
    /// Host block -> title block shown there.
    back: Vec<AtomicU32>,
    /// Title blocks below the cap touched (written or read) by the title.
    seen: Vec<AtomicBool>,
    lending: Mutex<()>,
    /// Blocks lent, lookups into a lent block, highest title slot looked up.
    lent: AtomicU64,
    conflicts: AtomicU64,
    highest: AtomicU32,
}

impl Window {
    /// A window for a title heap of `title` slots onto `cap` host slots,
    /// lending blocks from title slot `floor` up.
    pub(crate) fn new(title: u32, cap: u32, floor: u32) -> Window {
        let blocks = title.div_ceil(BLOCK);
        let below = (cap >> SHIFT).min(blocks);
        Window {
            title,
            cap,
            floor: floor.div_ceil(BLOCK),
            map: (0..blocks).map(|b| AtomicU32::new(if b < below { b } else { NONE })).collect(),
            back: (0..below).map(AtomicU32::new).collect(),
            seen: (0..below).map(|_| AtomicBool::new(false)).collect(),
            lending: Mutex::new(()),
            lent: AtomicU64::new(0),
            conflicts: AtomicU64::new(0),
            highest: AtomicU32::new(0),
        }
    }

    fn below(&self) -> u32 {
        self.back.len() as u32
    }

    /// The host slot of title slot `t`, lending its block one if it has
    /// none and can get one (`t` below the title's count).
    pub(crate) fn lookup(&self, t: u32) -> Lookup {
        let b = t >> SHIFT;
        let Some(m) = self.map.get(b as usize) else {
            return Lookup::Past;
        };
        let h = m.load(Relaxed);
        if h != NONE {
            if h == b {
                let seen = &self.seen[b as usize];
                if !seen.load(Relaxed) {
                    seen.store(true, Relaxed);
                }
            }
            return Lookup::Slot(h << SHIFT | (t & MASK));
        }
        self.highest.fetch_max(t, Relaxed);
        if b < self.below() {
            // A block of ours lent to another: the title uses it after all.
            if self.conflicts.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(
                    slot = t,
                    "VICTORY_HEAP_WINDOW: the title uses a block of its heap that was lent to a block past the host heap; \
                     its slots get no host slot from now on"
                );
            }
            return Lookup::Past;
        }
        match self.lend(b) {
            Some((h, true)) => Lookup::Lent(h << SHIFT | (t & MASK), b, h),
            Some((h, false)) => Lookup::Slot(h << SHIFT | (t & MASK)),
            None => Lookup::Past,
        }
    }

    /// A host block for title block `b` past the cap, if one is free, and
    /// whether this call lent it (another thread may have, meanwhile).
    fn lend(&self, b: u32) -> Option<(u32, bool)> {
        let _one = self.lending.lock().unwrap_or_else(|e| e.into_inner());
        let h = self.map[b as usize].load(Relaxed);
        if h != NONE {
            return Some((h, false));
        }
        let free = |h: u32| {
            h >= self.floor
                && h < self.below()
                && self.back[h as usize].load(Relaxed) == h
                && !self.seen[h as usize].load(Relaxed)
        };
        let near = |n: u32, step: i64| {
            let m = self.map.get(n as usize)?.load(Relaxed);
            (m != NONE && m < self.below()).then(|| i64::from(m) + step).and_then(|h| u32::try_from(h).ok()).filter(|&h| free(h))
        };
        let h = b
            .checked_sub(1)
            .and_then(|p| near(p, 1))
            .or_else(|| near(b + 1, -1))
            .or_else(|| (self.floor..self.below()).find(|&h| free(h)))?;
        self.back[h as usize].store(b, Relaxed);
        self.map[h as usize].store(NONE, Relaxed);
        self.map[b as usize].store(h, Relaxed);
        self.lent.fetch_add(1, Relaxed);
        tracing::info!(
            title_block = format_args!("{:#x}", b << SHIFT),
            host_block = format_args!("{:#x}", h << SHIFT),
            slots = BLOCK,
            "VICTORY_HEAP_WINDOW: a block of the title's heap past the host heap is shown in a block the title has not used"
        );
        Some((h, true))
    }

    /// The host slot of title slot `t` without lending (`None`: no host slot).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn mapped(&self, t: u32) -> Option<u32> {
        let h = self.map.get((t >> SHIFT) as usize)?.load(Relaxed);
        (h != NONE).then_some(h << SHIFT | (t & MASK))
    }

    /// What a title slot without a host slot is called in host-slot terms:
    /// at or past the cap, so a caller's bound check (`HostHeap::count`)
    /// refuses it, and told back by [`Window::title_of`].
    pub(crate) fn past(&self, t: u32) -> u32 {
        if t >= self.cap { t } else { self.title + t }
    }

    /// The title slot host slot `m` shows (or that [`Window::past`] named).
    pub(crate) fn title_of(&self, m: u32) -> u32 {
        if m < self.cap {
            match self.back.get((m >> SHIFT) as usize) {
                Some(b) => b.load(Relaxed) << SHIFT | (m & MASK),
                // In the cap's partial block: host slots no title slot has.
                None => self.title + m,
            }
        } else if m < self.title {
            m
        } else {
            m - self.title
        }
    }

    /// Title slots of block `b` lent host block `h` so far (for mirroring
    /// them when the host heap is made after).
    pub(crate) fn lent_blocks(&self) -> Vec<(u32, u32)> {
        (0..self.below())
            .filter_map(|h| {
                let b = self.back[h as usize].load(Relaxed);
                (b != h).then_some((b, h))
            })
            .collect()
    }

    /// One line on the window: title blocks below the cap touched, lent
    /// blocks, conflicts, highest title slot past the cap.
    pub(crate) fn describe(&self) -> String {
        let seen: Vec<String> = ranges(self.seen.iter().map(|s| s.load(Relaxed)));
        let lent: Vec<String> = self
            .lent_blocks()
            .iter()
            .map(|(b, h)| format!("{:#x}->{:#x}", b << SHIFT, h << SHIFT))
            .collect();
        format!(
            "title heap {} slots, host slots for {} ({} blocks of {BLOCK}); blocks below the cap the title used: [{}]; \
             lent ({}): [{}]; conflicts {}; highest title slot met without a host slot {:#x}",
            self.title,
            self.cap,
            self.below(),
            seen.join(" "),
            self.lent.load(Relaxed),
            lent.join(" "),
            self.conflicts.load(Relaxed),
            self.highest.load(Relaxed),
        )
    }
}

/// Runs of `true` blocks as `0x..-0x..` title slot ranges.
fn ranges(flags: impl Iterator<Item = bool>) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = None;
    let mut n = 0u32;
    for (i, f) in flags.enumerate() {
        let i = i as u32;
        n = i + 1;
        match (f, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push(format!("{:#x}-{:#x}", s << SHIFT, (i << SHIFT) - 1));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push(format!("{:#x}-{:#x}", s << SHIFT, (n << SHIFT) - 1));
    }
    out
}

/// Tables of any kind made afresh because they reach past the host heap,
/// and tables read from the mirror though their title slots lie past the
/// cap (read through a lent block), since the last line.
static PAST: AtomicU64 = AtomicU64::new(0);
static THROUGH: AtomicU64 = AtomicU64::new(0);

pub(crate) fn past_table() {
    PAST.fetch_add(1, Relaxed);
}

pub(crate) fn lent_table() {
    THROUGH.fetch_add(1, Relaxed);
}

/// Logs tables past the host heap per frame (every table, with or without
/// the window, so the two can be compared), and the window's state.
/// (With the window or `VICTORY_TABLE_DIRECT=1`, whose line it goes with.)
pub(crate) fn log(frames: f64) {
    if !on() && !crate::tabledirect::on() {
        return;
    }
    let frames = frames.max(1.0);
    let past = PAST.swap(0, Relaxed) as f64 / frames;
    let through = THROUGH.swap(0, Relaxed) as f64 / frames;
    let described: Vec<String> = live().iter().map(|w| w.describe()).collect();
    tracing::info!(
        "descriptor tables past the host heap per frame: {past:.0} made afresh, {through:.0} read through lent blocks \
         (VICTORY_HEAP_WINDOW={}){}{}",
        u8::from(on()),
        if described.is_empty() { "" } else { "; " },
        described.join("; "),
    );
}

/// The windows of live heaps, for the log.
static LIVE: Mutex<Vec<std::sync::Weak<Window>>> = Mutex::new(Vec::new());

pub(crate) fn register(w: &std::sync::Arc<Window>) {
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    live.retain(|w| w.strong_count() > 0);
    live.push(std::sync::Arc::downgrade(w));
}

fn live() -> Vec<std::sync::Arc<Window>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(std::sync::Weak::upgrade).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The retail title on NVIDIA: 1,245,184 title slots, 737,855 host ones.
    const TITLE: u32 = 0x130000;
    const CAP: u32 = 737_855;

    fn window() -> Window {
        Window::new(TITLE, CAP, 0x20000)
    }

    #[test]
    fn blocks_below_the_cap_keep_their_slots() {
        let w = window();
        assert_eq!(w.lookup(5), Lookup::Slot(5));
        assert_eq!(w.lookup(0x5_1234), Lookup::Slot(0x5_1234));
        assert_eq!(w.mapped(0x5_1234), Some(0x5_1234));
        assert_eq!(w.title_of(0x5_1234), 0x5_1234);
        // 737,855 = 45 full blocks and a part of one: the part has no title slots.
        assert_eq!(w.below(), 45);
    }

    #[test]
    fn a_block_past_the_cap_borrows_the_lowest_untouched_block_from_the_floor() {
        let w = window();
        // The library is below the floor; 0x20000 is the first lendable.
        let Lookup::Lent(m, b, h) = w.lookup(0xb_c010) else { panic!("not lent") };
        assert_eq!((b, h), (0xb_c000 >> SHIFT, 0x2_0000 >> SHIFT));
        assert_eq!(m, 0x2_0010);
        // Then it is found, both ways.
        assert_eq!(w.lookup(0xb_c011), Lookup::Slot(0x2_0011));
        assert_eq!(w.title_of(0x2_0011), 0xb_c011);
        assert_eq!(w.lent_blocks(), vec![(0xb_c000 >> SHIFT, 0x2_0000 >> SHIFT)]);
    }

    #[test]
    fn neighbouring_blocks_past_the_cap_stay_contiguous() {
        let w = window();
        // A used block in between: the next lendable after 0x20000 is 0x28000.
        assert_eq!(w.lookup(0x2_4000), Lookup::Slot(0x2_4000));
        assert!(matches!(w.lookup(0xc_0000), Lookup::Lent(0x2_0000, ..)));
        // Block 0xc4000's left neighbour shows at 0x20000: 0x24000 is used, so not contiguous.
        assert!(matches!(w.lookup(0xc_4000), Lookup::Lent(0x2_8000, ..)));
        // 0xc8000 follows 0xc4000 at 0x2c000.
        assert!(matches!(w.lookup(0xc_8000), Lookup::Lent(0x2_c000, ..)));
        // A block whose right neighbour is lent takes the host block before
        // that one if it is free.
        let w = window();
        assert!(matches!(w.lookup(0xe_8000), Lookup::Lent(0x2_0000, ..)));
        assert!(matches!(w.lookup(0xf_0000), Lookup::Lent(0x2_4000, ..)));
        // 0xec000 sits between: after 0x20000 (left neighbour's next is 0x24000, taken)...
        assert!(matches!(w.lookup(0xe_c000), Lookup::Lent(0x2_8000, ..)));
        // ...and 0xe4000, right neighbour at 0x20000, whose block before is below the floor.
        assert!(matches!(w.lookup(0xe_4000), Lookup::Lent(0x2_c000, ..)));
    }

    #[test]
    fn a_lent_block_the_title_uses_later_has_no_host_slot() {
        let w = window();
        assert!(matches!(w.lookup(0xb_c000), Lookup::Lent(0x2_0000, ..)));
        assert_eq!(w.lookup(0x2_0005), Lookup::Past);
        assert_eq!(w.mapped(0x2_0005), None);
        // Named past the cap, and told back.
        let p = w.past(0x2_0005);
        assert!(p >= CAP);
        assert_eq!(w.title_of(p), 0x2_0005);
        assert_eq!(w.title_of(w.past(0xf_0000)), 0xf_0000);
        // The borrower keeps its slots.
        assert_eq!(w.lookup(0xb_c005), Lookup::Slot(0x2_0005));
    }

    #[test]
    fn no_block_is_lent_when_none_is_free() {
        // Floor at the cap: nothing to lend.
        let w = Window::new(TITLE, CAP, CAP);
        assert_eq!(w.lookup(0xc_0000), Lookup::Past);
        assert_eq!(w.lookup(TITLE), Lookup::Past);
        // Twelve free blocks at 0x20000-0x4ffff: the thirteenth block past the cap gets none.
        let w = Window::new(TITLE, CAP, 0x20000);
        for b in 0x50000..0xb4000u32 {
            if b % BLOCK == 0 {
                let _ = w.lookup(b);
            }
        }
        for k in 0..12 {
            assert!(matches!(w.lookup(0xb_4000 + k * BLOCK), Lookup::Lent(..)), "block {k}");
        }
        assert_eq!(w.lookup(0xb_4000 + 12 * BLOCK), Lookup::Past);
    }

    #[test]
    fn ranges_name_runs_of_used_blocks() {
        let r = ranges([true, true, false, true].into_iter());
        assert_eq!(r, vec!["0x0-0x7fff".to_owned(), "0xc000-0xffff".to_owned()]);
    }
}
