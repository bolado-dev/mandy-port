//! Descriptor tables read in place in the host mirror of the title's heap
//! (`VICTORY_TABLE_DIRECT=1`, off by default).
//!
//! Translated shaders index the whole host view heap: a table reaches
//! them as a byte offset in a root constant (`State::tables` returns the
//! tables it made afresh with their dynamic offsets; every other table
//! goes as the title's own offset, which is the same slot in the mirror).
//! A table holding a constant buffer view is made afresh for every draw
//! that has not met it in its list: the console takes constant buffers
//! 16-byte aligned, the host 256, so its constant data is copied to upload
//! memory at submission and the table's other views are made again around
//! it in dynamic slots (7,430 tables, 56,171 slots a frame, 63 ms of
//! making views on the profile of 2026-11-30).
//!
//! Where every constant view of such a table already lies 256-byte aligned
//! in its host copy, the mirror's own slot is the view the dynamic slot
//! would hold: the table is bound at the title's offset, the mirror's slots
//! of the range are brought up to date (made once per record the title
//! writes, at the first draw that reads it, as heap sync does for buffer
//! views), and the constant ranges are refreshed in their host copies at
//! submission as aligned root constant views are. Tables that cannot are
//! made as before, counted by [`Why`].

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether `VICTORY_TABLE_DIRECT=1`.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("VICTORY_TABLE_DIRECT").is_some_and(|v| v == "1");
        if on {
            tracing::info!("VICTORY_TABLE_DIRECT=1: descriptor tables with constant views read the heap mirror in place where they can");
        }
        on
    })
}

/// What one slot of a table range is, as far as reading it in place goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    /// A view the mirror makes as a dynamic slot would (texture, buffer,
    /// unordered access), or no view (null either way).
    Plain,
    /// A constant buffer view: the host GPU address of its first byte in
    /// its host copy, `None` if no host copy covers it.
    Constant(Option<u64>),
}

/// Why a table is made afresh rather than read in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Why {
    /// It reaches past the host heap (NVIDIA's 1,000,000 views): those
    /// title slots have no host slot.
    PastHeap,
    /// A constant view not 256-byte aligned in its host copy.
    Unaligned,
    /// A constant view no host copy covers (yet).
    NoCopy,
    /// The mirror's slot shows another host copy than the one brought up
    /// to date for it (the copy was made again since the slot was).
    Moved,
}

const WHYS: usize = 4;
const WHY_NAMES: [&str; WHYS] = ["past the host heap", "constant view not aligned (256 bytes, 16 with VICTORY_CBV_RAW=1)", "constant view without a host copy", "slot shows an older host copy"];

/// The alignment a constant view's host copy must have for its slot to be
/// read in place: 256 for a constant buffer view, 16 for the raw view
/// `VICTORY_CBV_RAW=1` makes instead (translated shaders then read table
/// constant buffers as raw bytes).
pub(crate) fn constant_align() -> u64 {
    if victory_shader::emit::cbv_raw() { 16 } else { 256 }
}

/// Whether a range of `n` slots from title slot `first` (`None`: not in
/// the heap) of a host heap of `count` slots can be read in place, its
/// slots being `slots` in order. Pure: what the caller found of each slot.
pub(crate) fn range(first: Option<u32>, n: u32, count: u32, align: u64, slots: impl IntoIterator<Item = Slot>) -> Result<(), Why> {
    let Some(first) = first else {
        return Err(Why::PastHeap);
    };
    if u64::from(first) + u64::from(n) > u64::from(count) {
        return Err(Why::PastHeap);
    }
    for slot in slots {
        match slot {
            Slot::Plain => {}
            Slot::Constant(None) => return Err(Why::NoCopy),
            Slot::Constant(Some(gpu)) if gpu % align != 0 => return Err(Why::Unaligned),
            Slot::Constant(Some(_)) => {}
        }
    }
    Ok(())
}

/// A table verified in place (`State::table_in_place`), by host heap,
/// table handle and slots: the title records and host slot generations
/// it was verified with, and what was found of each slot then.
pub(crate) struct Verified {
    pub(crate) records: Vec<[u32; 3]>,
    pub(crate) gens: Vec<u32>,
    pub(crate) views: Vec<Option<crate::descriptor::View>>,
    pub(crate) copies: Vec<Option<std::sync::Arc<crate::shadow::Shadow>>>,
}

thread_local! {
    /// This recording thread's tables verified in place.
    pub(crate) static VERIFIED: std::cell::RefCell<std::collections::HashMap<(u64, u64, u32), Verified>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Counters since the last line: 0 tables read in place, 1.. made by
/// [`Why`], then nanoseconds and counts of sampled tables of either kind
/// (in place: ns, n; made: ns, n), then tables read in place found
/// verified before.
const DIRECT: usize = 0;
const NS_DIRECT: usize = 1 + WHYS;
const N_DIRECT: usize = NS_DIRECT + 1;
const NS_MADE: usize = N_DIRECT + 1;
const N_MADE: usize = NS_MADE + 1;
const FOUND: usize = N_MADE + 1;
const COUNTERS: usize = FOUND + 1;

/// A table about to be read in place was found verified (`true`) or was
/// verified now.
pub(crate) fn found(fast: bool) {
    if fast {
        add(FOUND, 1);
    }
}

static COUNTS: [AtomicU64; COUNTERS] = [const { AtomicU64::new(0) }; COUNTERS];

thread_local! {
    /// This thread's counts not yet added, and its tables since.
    static MINE: std::cell::RefCell<([u64; COUNTERS], u32)> = const { std::cell::RefCell::new(([0; COUNTERS], 0)) };
}

fn add(at: usize, v: u64) {
    MINE.with(|m| {
        let m = &mut *m.borrow_mut();
        m.0[at] += v;
        m.1 += 1;
        // Every 256 notes of a thread: into the shared counters.
        if m.1 >= 256 {
            m.1 = 0;
            for (total, v) in COUNTS.iter().zip(m.0.iter_mut()) {
                if *v != 0 {
                    total.fetch_add(std::mem::take(v), Relaxed);
                }
            }
        }
    });
}

/// A table read in place.
pub(crate) fn direct() {
    add(DIRECT, 1);
}

/// A table made afresh for `why`.
pub(crate) fn made(why: Why) {
    add(1 + why as usize, 1);
}

/// The clock of one table in 32 of a thread (`None` for the others):
/// dropped, its time goes to the tables read in place ([`Clock::in_place`])
/// or to those made.
pub(crate) struct Clock(Option<std::time::Instant>, bool);

impl Clock {
    pub(crate) fn start() -> Clock {
        thread_local! {
            static N: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        }
        let timed = N.with(|n| {
            n.set(n.get().wrapping_add(1));
            n.get().is_multiple_of(32)
        });
        Clock(timed.then(std::time::Instant::now), false)
    }

    /// The table was read in place.
    pub(crate) fn in_place(&mut self) {
        self.1 = true;
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        if let Some(t) = self.0 {
            let ns = t.elapsed().as_nanos() as u64;
            let (at, n) = if self.1 { (NS_DIRECT, N_DIRECT) } else { (NS_MADE, N_MADE) };
            add(at, ns);
            add(n, 1);
        }
    }
}

/// Logs the counts per frame over `frames` and zeroes them (with the
/// indirect calls' line).
pub(crate) fn log(frames: f64) {
    if !on() {
        return;
    }
    let frames = frames.max(1.0);
    let c: Vec<u64> = COUNTS.iter().map(|a| a.swap(0, Relaxed)).collect();
    let per = |v: u64| v as f64 / frames;
    let made: u64 = c[1..=WHYS].iter().sum();
    let mean = |ns: u64, n: u64| if n > 0 { ns as f64 / n as f64 / 1e3 } else { 0.0 };
    let (us_direct, us_made) = (mean(c[NS_DIRECT], c[N_DIRECT]), mean(c[NS_MADE], c[N_MADE]));
    // What the tables read in place would have cost made (at the mean of
    // those still made, which includes the ones found in the list's memory
    // of its tables), less what they cost.
    let saved_ms = per(c[DIRECT]) * (us_made - us_direct) / 1e3;
    let whys: Vec<String> = WHY_NAMES.iter().zip(&c[1..=WHYS]).map(|(n, &v)| format!("{:.0} {n}", per(v))).collect();
    tracing::info!(
        "descriptor tables with constant views per frame (VICTORY_TABLE_DIRECT=1; counts of a thread join after 256 of its notes): \
         {:.0} read in place in the heap mirror ({:.0} found verified before), {:.0} made afresh ({}); one table in 32 timed: {us_direct:.2} us in place, \
         {us_made:.2} us made or found; ~{saved_ms:.1} ms per frame saved (all recording threads, estimate)",
        per(c[DIRECT]),
        per(c[FOUND]),
        per(made),
        whys.join(", "),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_of_plain_and_aligned_constant_views_is_read_in_place() {
        let slots = [Slot::Plain, Slot::Constant(Some(0x1_0000_0100)), Slot::Plain];
        assert_eq!(range(Some(10), 3, 100, 256, slots), Ok(()));
        // No slots at all (nothing to check) at the heap's very end.
        assert_eq!(range(Some(100), 0, 100, 256, []), Ok(()));
        // Up to the last slot of the heap.
        assert_eq!(range(Some(97), 3, 100, 256, [Slot::Plain; 3]), Ok(()));
    }

    #[test]
    fn a_range_past_the_host_heap_is_made() {
        assert_eq!(range(Some(98), 3, 100, 256, [Slot::Plain; 3]), Err(Why::PastHeap));
        assert_eq!(range(None, 1, 100, 256, [Slot::Plain]), Err(Why::PastHeap));
        // No overflow at the top of the index space.
        assert_eq!(range(Some(u32::MAX), 2, u32::MAX, 256, [Slot::Plain; 2]), Err(Why::PastHeap));
    }

    #[test]
    fn a_constant_view_off_256_bytes_or_without_a_copy_makes_the_table() {
        let unaligned = [Slot::Plain, Slot::Constant(Some(0x1_0000_0110))];
        assert_eq!(range(Some(0), 2, 100, 256, unaligned), Err(Why::Unaligned));
        let uncopied = [Slot::Constant(Some(0x200)), Slot::Constant(None)];
        assert_eq!(range(Some(0), 2, 100, 256, uncopied), Err(Why::NoCopy));
    }

    #[test]
    fn raw_constant_views_need_16_bytes_only() {
        // The console's 16-byte constant buffers, read raw (`VICTORY_CBV_RAW`).
        let console = [Slot::Plain, Slot::Constant(Some(0x1_0000_0110))];
        assert_eq!(range(Some(0), 2, 100, 16, console), Ok(()));
        let off = [Slot::Constant(Some(0x1_0000_0118))];
        assert_eq!(range(Some(0), 1, 100, 16, off), Err(Why::Unaligned));
    }

    #[test]
    fn the_heap_bound_is_checked_before_the_slots() {
        let unaligned = [Slot::Constant(Some(0x10))];
        assert_eq!(range(Some(100), 1, 100, 256, unaligned), Err(Why::PastHeap));
    }
}
