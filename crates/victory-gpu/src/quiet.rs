//! `VICTORY_RESERVE_QUIET`: refreshes of host copies of the title's two
//! 16 GiB reserves that nothing can have written since they last found
//! nothing cost nothing (off by default).
//!
//! The title reserves its resource memory twice (`research_notes`
//! `re-readback-ring.md` §3.2, `f+0x1e1cf60`): a view the CPU writes
//! (loading) and a view the GPU reads (prot 0x801, no CPU access), over the
//! same physical pages; by their order and size the reserves #0
//! (`0x1_0000_0000`) and #1 (`0x5_0000_0000`) of `crate::zerocopy`'s names.
//! Host copies are made of what the GPU reads: in run exp-wc-rb some 925
//! refreshes a frame of windows in reserve #1 took 10.7 ms of the final
//! flush to copy some 4 MB, nearly all of them asking the guards about
//! blocks nobody had written.
//!
//! Here every way title memory there can change marks the 64 KiB grains it
//! touches with a new tick of one clock ([`touched`]): a guarded block
//! opened (a fault, our own or the kernel's writes, `crate::watch` `open`),
//! a block made read-only by its alias or one that will not be, a page
//! noted in the write journal (our writes through views of our own, the
//! title buffer copies, what a guard found written), the pages shaders
//! wrote put back, a mapping or commit there, the runtime telling of a
//! write behind the guards. A copy whose full refresh of a range found
//! nothing to copy keeps the clock's reading from before that refresh
//! ([`Taken`]); a later refresh inside that range whose grains carry no
//! later tick returns at once: the full one would have found nothing
//! either (every block was clean or noted uncommitted then, and none of
//! them can have changed state without a mark).
//!
//! `VICTORY_RESERVE_QUIET=check` does the full refresh anyway and counts
//! those that copied something where the switch would have skipped
//! (should stay 0; `VICTORY_REFRESH_CHECK=1` checks the skipped ones too).

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Bytes per mark.
pub(crate) const GRAIN: usize = 64 << 10;

/// Grains past which a mark is put on the whole reserve instead.
const WIDE: usize = 4096;

/// Where the reserves begin (`crate::zerocopy` `NAMES_AT`).
const STARTS: [u64; 2] = [0x1_0000_0000, 0x5_0000_0000];

/// One reserve: its range, a mark for all of it, and a mark per grain.
struct Reserve {
    start: usize,
    end: usize,
    all: AtomicU64,
    marks: Box<[AtomicU64]>,
}

static RESERVES: [OnceLock<Reserve>; 2] = [OnceLock::new(), OnceLock::new()];

/// The clock: a mark takes a new tick, a refresh reads it.
static CLOCK: AtomicU64 = AtomicU64::new(1);

/// Per frame: refreshes skipped (or that would be, with `check`), marks
/// put, full refreshes of reserve memory, of them those that copied
/// nothing and their nanoseconds, those that copied
/// something where the switch would have skipped (`check`).
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
const SKIPPED: usize = 0;
const MARKS: usize = 1;
const FULL: usize = 2;
const EMPTY: usize = 3;
const EMPTY_TICKS: usize = 4;
const MISSED: usize = 5;

/// 0 off, 1 on, 2 check.
pub(crate) fn mode() -> u8 {
    #[cfg(test)]
    if let Some(m) = HERE.with(std::cell::Cell::get) {
        return m;
    }
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VICTORY_RESERVE_QUIET").as_deref().map(str::trim) {
        Ok("1") => 1,
        Ok("check") => 2,
        _ => 0,
    })
}

#[cfg(test)]
thread_local! {
    pub(crate) static HERE: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) };
}

/// The title has `size` bytes at `at` (`crate::zerocopy::title_alloc`):
/// one of the reserves is noted if it begins at one of theirs.
pub(crate) fn reserve_seen(at: u64, size: u64, how: &str) {
    if mode() == 0 {
        return;
    }
    let Some(k) = STARTS.iter().position(|&s| s == at) else {
        return;
    };
    if size < 1 << 30 {
        return;
    }
    if note_reserve(k, at as usize, size as usize) {
        tracing::info!(
            "reserve #{k} at {at:#x}, {} MB ({how}): its host copies skip refreshes while nothing marks it (VICTORY_RESERVE_QUIET)",
            size >> 20
        );
    }
}

/// Notes reserve `k` as `[start, start + size)`; false if it was noted.
fn note_reserve(k: usize, start: usize, size: usize) -> bool {
    let mut made = false;
    RESERVES[k].get_or_init(|| {
        made = true;
        Reserve {
            start,
            end: start + size,
            all: AtomicU64::new(0),
            marks: (0..size.div_ceil(GRAIN)).map(|_| AtomicU64::new(0)).collect(),
        }
    });
    made
}

fn reserves() -> impl Iterator<Item = &'static Reserve> {
    RESERVES.iter().filter_map(OnceLock::get)
}

/// Title memory `[at, at + len)` may have changed (or is about to): the
/// grains of the reserves it meets are marked with a new tick. Before the
/// write can land where it can (a guard opened), else as soon as it has.
pub(crate) fn touched(at: usize, len: usize) {
    if mode() == 0 || len == 0 {
        return;
    }
    let end = at.saturating_add(len);
    for r in reserves() {
        let (a, b) = (at.max(r.start), end.min(r.end));
        if a >= b {
            continue;
        }
        let tick = CLOCK.fetch_add(1, Ordering::SeqCst) + 1;
        let (first, last) = ((a - r.start) / GRAIN, (b - r.start).div_ceil(GRAIN));
        if last - first > WIDE {
            r.all.fetch_max(tick, Ordering::SeqCst);
        } else {
            for g in &r.marks[first..last] {
                g.fetch_max(tick, Ordering::SeqCst);
            }
        }
        COUNTS[MARKS].fetch_add(1, Ordering::Relaxed);
    }
}

/// For the runtime: the title's own call may have changed title memory
/// `[at, at + len)` (a commit or allocation at an address it names), told
/// whether or not the guards' notices are on.
pub fn title_memory_touched(at: usize, len: usize) {
    touched(at, len);
}

/// [`touched`] for all of the reserve holding `at` (a release of unknown
/// length).
pub(crate) fn touched_around(at: usize) {
    if mode() == 0 {
        return;
    }
    for r in reserves() {
        if (r.start..r.end).contains(&at) {
            touched(r.start, r.end - r.start);
        }
    }
}

/// The reserve holding all of `[from, to)`, if one does.
fn holding(from: usize, to: usize) -> Option<&'static Reserve> {
    reserves().find(|r| r.start <= from && to <= r.end && from < to)
}

/// For a refresh of `[from, to)`, before it asks anything: the clock's
/// reading, if the switch is on and the range lies in a reserve.
pub(crate) fn now(from: usize, to: usize) -> Option<u64> {
    if mode() == 0 {
        return None;
    }
    holding(from, to)?;
    Some(CLOCK.load(Ordering::SeqCst))
}

/// Whether no grain of `[from, to)` was marked after `since`.
fn quiet_since(from: usize, to: usize, since: u64) -> bool {
    let Some(r) = holding(from, to) else {
        return false;
    };
    if r.all.load(Ordering::SeqCst) > since {
        return false;
    }
    let (first, last) = ((from - r.start) / GRAIN, (to - r.start).div_ceil(GRAIN));
    r.marks[first..last].iter().all(|g| g.load(Ordering::SeqCst) <= since)
}

/// A copy's knowledge: the range its last full refreshes found nothing to
/// copy in, and the clock's reading from before them (of the oldest).
#[derive(Default)]
pub(crate) struct Taken(Mutex<Option<(u64, usize, usize)>>);

impl Taken {
    /// Whether a refresh of `[from, to)` can find nothing: inside the
    /// range known, nothing marked there since.
    pub(crate) fn current(&self, from: usize, to: usize) -> bool {
        let known = *self.0.lock().unwrap_or_else(|e| e.into_inner());
        known.is_some_and(|(since, a, b)| a <= from && to <= b && quiet_since(from, to, since))
    }

    /// A full refresh of `[from, to)` that read the clock at `since` before
    /// it began found nothing to copy. Joined with the range known if they
    /// meet (at the older reading: what is current since the newer is
    /// current since the older too, as far as marks after it go).
    pub(crate) fn found_nothing(&self, from: usize, to: usize, since: u64) {
        let mut known = self.0.lock().unwrap_or_else(|e| e.into_inner());
        *known = match *known {
            Some((s, a, b)) if a <= to && from <= b && quiet_since(a, b, s) => Some((s.min(since), a.min(from), b.max(to))),
            _ => Some((since, from, to)),
        };
    }
}

/// Times a full refresh of reserve memory: `copied` bytes in `ns`;
/// `skippable`: the switch would have skipped it (`check`).
pub(crate) fn full(copied: usize, ns: u64, skippable: bool) {
    COUNTS[FULL].fetch_add(1, Ordering::Relaxed);
    if copied == 0 {
        COUNTS[EMPTY].fetch_add(1, Ordering::Relaxed);
        COUNTS[EMPTY_TICKS].fetch_add(ns, Ordering::Relaxed);
    } else if skippable {
        COUNTS[MISSED].fetch_add(1, Ordering::Relaxed);
    }
}

/// A refresh skipped (or, with `check`, that would have been).
pub(crate) fn skipped() {
    COUNTS[SKIPPED].fetch_add(1, Ordering::Relaxed);
}

/// The per-frame line, with the switch on.
pub(crate) fn line(frames: f64) {
    if mode() == 0 || frames <= 0.0 {
        return;
    }
    let [skipped, marks, full, empty, empty_ticks, missed] = std::array::from_fn(|k| COUNTS[k].swap(0, Ordering::Relaxed));
    let each_ms = if empty == 0 { 0.0 } else { empty_ticks as f64 / 1e6 / empty as f64 };
    tracing::info!(
        "reserve copies per frame (VICTORY_RESERVE_QUIET={}): {:.0} refreshes skipped, ~{:.2} ms saved (at {:.1} us a full refresh that found nothing); {:.0} full refreshes, {:.0} of them found nothing; {:.0} marks put; {:.0} copied something where the switch would have skipped (check)",
        if mode() == 2 { "check" } else { "1" },
        skipped as f64 / frames,
        if mode() == 2 { 0.0 } else { skipped as f64 * each_ms / frames },
        each_ms * 1e3,
        full as f64 / frames,
        empty as f64 / frames,
        marks as f64 / frames,
        missed as f64 / frames,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reserve of the tests' own (slot 1 stands for the title's #1; no
    /// memory is touched, only the marks), on this thread's switch.
    fn setup() -> usize {
        HERE.with(|h| h.set(Some(1)));
        let start = STARTS[1] as usize;
        note_reserve(1, start, 16 << 30);
        start
    }

    #[test]
    fn nothing_known_is_not_current() {
        let s = setup();
        let taken = Taken::default();
        assert!(!taken.current(s, s + GRAIN));
    }

    #[test]
    fn current_until_marked() {
        let s = setup() + (1 << 30);
        let taken = Taken::default();
        let since = now(s, s + 4 * GRAIN).unwrap();
        taken.found_nothing(s, s + 4 * GRAIN, since);
        assert!(taken.current(s, s + 4 * GRAIN));
        assert!(taken.current(s + GRAIN, s + 2 * GRAIN));
        // Outside the range known: not current.
        assert!(!taken.current(s, s + 5 * GRAIN));
        // A mark elsewhere changes nothing.
        touched(s + 8 * GRAIN, 1);
        assert!(taken.current(s, s + 4 * GRAIN));
        // A mark inside (one byte of the last grain) does.
        touched(s + 4 * GRAIN - 1, 1);
        assert!(!taken.current(s, s + 4 * GRAIN));
        assert!(taken.current(s, s + 3 * GRAIN));
    }

    #[test]
    fn a_mark_during_the_full_refresh_counts() {
        let s = setup() + (2 << 30);
        let taken = Taken::default();
        // Read before the refresh; a write lands while it runs.
        let since = now(s, s + GRAIN).unwrap();
        touched(s, 16);
        taken.found_nothing(s, s + GRAIN, since);
        assert!(!taken.current(s, s + GRAIN));
        // The next full refresh reads the clock after the mark.
        let since = now(s, s + GRAIN).unwrap();
        taken.found_nothing(s, s + GRAIN, since);
        assert!(taken.current(s, s + GRAIN));
    }

    #[test]
    fn ranges_join_at_the_older_reading() {
        let s = setup() + (3 << 30);
        let taken = Taken::default();
        let first = now(s, s + 2 * GRAIN).unwrap();
        taken.found_nothing(s, s + 2 * GRAIN, first);
        touched(s + 4 * GRAIN, 1);
        let second = now(s + 2 * GRAIN, s + 6 * GRAIN).unwrap();
        // The mark at grain 4 came before the second reading.
        taken.found_nothing(s + 2 * GRAIN, s + 6 * GRAIN, second);
        // Joined at the first reading, after which grain 4 was marked.
        assert!(!taken.current(s + 4 * GRAIN, s + 5 * GRAIN));
        assert!(taken.current(s, s + 4 * GRAIN));
        // A range apart replaces what was known.
        let third = now(s + 10 * GRAIN, s + 11 * GRAIN).unwrap();
        taken.found_nothing(s + 10 * GRAIN, s + 11 * GRAIN, third);
        assert!(!taken.current(s, s + GRAIN));
        assert!(taken.current(s + 10 * GRAIN, s + 11 * GRAIN));
    }

    #[test]
    fn wide_marks_and_whole_reserve() {
        // Reserve #0's slot alone: its marks for all of it would spoil the
        // other tests' (they run at once).
        HERE.with(|h| h.set(Some(1)));
        let s = STARTS[0] as usize;
        note_reserve(0, s, 16 << 30);
        let taken = Taken::default();
        let since = now(s, s + GRAIN).unwrap();
        taken.found_nothing(s, s + GRAIN, since);
        // A length past the reserve's grains (an `fread`'s saturated one)
        // from below it marks it whole.
        touched(s - 0x1000, 16 << 30);
        assert!(!taken.current(s, s + GRAIN));
        let since = now(s, s + GRAIN).unwrap();
        taken.found_nothing(s, s + GRAIN, since);
        assert!(taken.current(s, s + GRAIN));
        touched_around(s + 123);
        assert!(!taken.current(s, s + GRAIN));
    }

    #[test]
    fn off_and_outside_ask_nothing() {
        let s = setup();
        assert!(now(0x1000, 0x2000).is_none());
        assert!(now(s - GRAIN, s + GRAIN).is_none());
        HERE.with(|h| h.set(Some(0)));
        assert!(now(s, s + GRAIN).is_none());
    }
}
