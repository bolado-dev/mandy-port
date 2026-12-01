//! The dirty plane (`VICTORY_DIRTY_PLANE`; off by default): per host copy
//! of title memory (`crate::shadow::Shadow`) a bit per 4 KiB piece that
//! says "this piece may differ from title memory", and a count of the bits
//! set, so that the refresh of a range nothing wrote since the copy took
//! it costs a few loads, not a walk of the journal and of the copy's pages.
//!
//! Where the bits come from. Every write the journal (`crate::watch`) is
//! told of goes through its `note` (the kernel's write watch, the guards,
//! our own writes), under its lock: there [`mark`] sets the bits of the
//! pieces noted, in every copy that holds them (found by [`INDEX`], the
//! copies by 256 KiB bucket of title memory). A copy is born with all its
//! bits set. A refresh that went the journal's way clears ([`Plane::settle`],
//! under the journal's lock again) the bits of the pieces it holds whole
//! that the journal itself now holds current: noted written no later than
//! the asking the refresh copied after. So a bit is clear only where the
//! journal would copy nothing, and every note that comes later sets it.
//!
//! What a clear plane can say: only what the journal could, so only of a
//! range the journal holds every write of: "scanned". For write-watched
//! memory, a range inside the submission's standing asking
//! (`crate::watch::ask_once`, the journal's `ahead`); with mode 2 also view
//! memory whose blocks all have their bit of the light refresh
//! (`crate::watch` `PUBLISHED`). Scanned is looked at before the bits: a
//! block that is scanned again after a write was noted (and so marked)
//! before.
//!
//! Modes: `observe` computes the plane's verdict at every refresh and
//! compares it with what the journal's way did (what is copied stays the
//! same but for the rounding below), and before each copy the journal's
//! way makes of a range judged clean, compares the bytes (the line's
//! "differing", which must be 0); `1` answers a scanned clean range of
//! write-watched memory with nothing copied, and skips its refresh at
//! `Batch::add`; `2` view memory too; `3` as 2 and the dirty path from the
//! bits: a scanned range with set pieces copies those pieces, found a
//! word at a time, with no journal walk). In every mode a refresh is rounded out to 4 KiB
//! pieces inside the copy and outside the ranges shaders are writing.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{Arc, OnceLock, RwLock};

/// A piece: what the kernel's write watch answers by.
pub(crate) const PIECE: usize = 4096;
/// Buckets of [`INDEX`].
const BUCKET: usize = 256 << 10;
/// Pieces of a journal page (64 KiB).
const PER_PAGE: usize = crate::watch::PAGE / PIECE;

/// `VICTORY_DIRTY_PLANE`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Mode {
    Off,
    Observe,
    Fast,
    Views,
    Bits,
}

pub(crate) fn mode() -> Mode {
    #[cfg(test)]
    if let Some(m) = MODE_HERE.with(std::cell::Cell::get) {
        return m;
    }
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VICTORY_DIRTY_PLANE").as_deref() {
        Ok("observe") => Mode::Observe,
        Ok("1") => Mode::Fast,
        Ok("2") => Mode::Views,
        Ok("3") => Mode::Bits,
        _ => Mode::Off,
    })
}

#[cfg(test)]
thread_local! {
    pub(crate) static MODE_HERE: std::cell::Cell<Option<Mode>> = const { std::cell::Cell::new(None) };
}

/// Whether copies keep a plane at all.
pub(crate) fn on() -> bool {
    mode() != Mode::Off
}

/// `VICTORY_PLANE_RESCAN=1`: the asking ahead of a flush (after a step of
/// ours ended the submission's asking) scans for the plane too.
pub(crate) fn rescan() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on() && *ON.get_or_init(|| std::env::var_os("VICTORY_PLANE_RESCAN").is_some_and(|v| v == "1"))
}

/// `VICTORY_PLANE_ECHO=1` (with mode 3): pieces of a copy in the card's
/// memory that its own copy-back wrote into title memory are compared, not
/// copied, at their next refresh: the copy holds those bytes unless the
/// title wrote them since, and only what differs goes up to the card.
pub(crate) fn echo() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    mode() == Mode::Bits && *ON.get_or_init(|| std::env::var_os("VICTORY_PLANE_ECHO").is_some_and(|v| v == "1"))
}

/// `VICTORY_PLANE_UNDER=1` (with mode 3): the looks under flights
/// (`Shadow::stale_under_writes`, `Shadow::merge_under_writes`) take a
/// scanned clean range for unwritten by the title, from the bits.
pub(crate) fn under() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    mode() == Mode::Bits && *ON.get_or_init(|| std::env::var_os("VICTORY_PLANE_UNDER").is_some_and(|v| v == "1"))
}

/// Whether a scanned clean range is answered with nothing copied.
pub(crate) fn fast() -> bool {
    mode() >= Mode::Fast
}

/// The bits of one copy of `[start, end)`.
pub(crate) struct Plane {
    start: usize,
    end: usize,
    /// The first piece's number (`start / PIECE`).
    first: usize,
    /// One past the last piece's number.
    last: usize,
    bits: Box<[AtomicU64]>,
    dirty: AtomicU64,
    /// With [`echo`]: pieces the copy's own copy-back wrote into title
    /// memory since its last refresh of them (allocated at the first).
    echo: OnceLock<Box<[AtomicU64]>>,
}

impl Plane {
    /// A plane for `[start, end)`, all of it dirty.
    pub(crate) fn new(start: usize, end: usize) -> Plane {
        let first = start / PIECE;
        let pieces = end.div_ceil(PIECE).max(first + 1) - first;
        let words = pieces.div_ceil(64);
        let bits: Box<[AtomicU64]> = (0..words)
            .map(|w| {
                let n = (pieces - w * 64).min(64);
                AtomicU64::new(if n == 64 { u64::MAX } else { (1u64 << n) - 1 })
            })
            .collect();
        Plane {
            start,
            end,
            first,
            last: first + pieces,
            bits,
            dirty: AtomicU64::new(pieces as u64),
            echo: OnceLock::new(),
        }
    }

    /// With [`echo`]: the copy's copy-back wrote `[from, to)` of title
    /// memory with its own bytes. (Safe anywhere: an echo piece is only
    /// compared instead of copied.)
    pub(crate) fn echo_set(&self, from: usize, to: usize) {
        let echo = self.echo.get_or_init(|| (0..self.bits.len()).map(|_| AtomicU64::new(0)).collect());
        let mut n = 0;
        self.words(from / PIECE, to.div_ceil(PIECE), |w, mask| {
            let old = echo[w].fetch_or(mask, SeqCst);
            n += u64::from((mask & !old).count_ones());
            true
        });
        count(ECHO_SET, n);
    }

    /// `[from, to)` cut into stretches of echo pieces (`true`) and others,
    /// in order; the echo bits of the pieces wholly inside are cleared.
    pub(crate) fn echo_take(&self, from: usize, to: usize) -> Vec<(usize, usize, bool)> {
        let Some(echo) = self.echo.get() else {
            return vec![(from, to, false)];
        };
        let mut out: Vec<(usize, usize, bool)> = Vec::new();
        let mut at = from;
        while at < to {
            let piece = at / PIECE;
            let until = ((piece + 1) * PIECE).min(to);
            let i = piece.checked_sub(self.first).filter(|_| piece < self.last);
            let is = i.is_some_and(|i| echo[i / 64].load(SeqCst) & (1 << (i % 64)) != 0);
            match out.last_mut() {
                Some(last) if last.1 == at && last.2 == is => last.1 = until,
                _ => out.push((at, until, is)),
            }
            at = until;
        }
        let (a, b) = self.whole_in(from, to);
        self.words(a, b, |w, mask| {
            echo[w].fetch_and(!mask, SeqCst);
            true
        });
        out
    }

    /// Pieces set.
    pub(crate) fn dirty(&self) -> u64 {
        self.dirty.load(SeqCst)
    }

    /// Calls `f(word, mask)` for the words of pieces `[a, b)` (numbers).
    fn words(&self, a: usize, b: usize, mut f: impl FnMut(usize, u64) -> bool) -> bool {
        let (a, b) = (a.max(self.first) - self.first, b.min(self.last).saturating_sub(self.first));
        let mut i = a;
        while i < b {
            let w = i / 64;
            let until = ((w + 1) * 64).min(b);
            let mask = (u64::MAX >> (64 - (until - i))) << (i % 64);
            if !f(w, mask) {
                return false;
            }
            i = until;
        }
        true
    }

    /// Sets the bits of pieces `[a, b)` (numbers); counts the new ones.
    fn set(&self, a: usize, b: usize) -> u64 {
        let mut new = 0;
        self.words(a, b, |w, mask| {
            let old = self.bits[w].fetch_or(mask, SeqCst);
            new += u64::from((mask & !old).count_ones());
            true
        });
        if new != 0 {
            self.dirty.fetch_add(new, SeqCst);
        }
        new
    }

    /// Whether no piece touching `[from, to)` (title addresses) is set.
    pub(crate) fn clean(&self, from: usize, to: usize) -> bool {
        if self.dirty() == 0 {
            return true;
        }
        if from >= to {
            return true;
        }
        self.words(from / PIECE, to.div_ceil(PIECE), |w, mask| self.bits[w].load(SeqCst) & mask == 0)
    }

    /// The set pieces touching `[from, to)`, as byte ranges cut to it, in
    /// order, joined where they touch (found a word at a time).
    pub(crate) fn dirty_runs(&self, from: usize, to: usize) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        let first = self.first;
        self.words(from / PIECE, to.div_ceil(PIECE), |w, mask| {
            let mut s = self.bits[w].load(SeqCst) & mask;
            while s != 0 {
                let bit = s.trailing_zeros() as usize;
                // The run of set bits from `bit`.
                let run = (!(s >> bit)).trailing_zeros() as usize;
                let (a, b) = ((first + w * 64 + bit) * PIECE, (first + w * 64 + bit + run) * PIECE);
                let (a, b) = (a.max(from).max(self.start), b.min(to).min(self.end));
                if a < b {
                    match out.last_mut() {
                        Some(last) if last.1 == a => last.1 = b,
                        _ => out.push((a, b)),
                    }
                }
                s = if bit + run >= 64 { 0 } else { s & (u64::MAX << (bit + run)) };
            }
            true
        });
        out
    }

    /// The pieces the copy holds whole inside `[from, to)`: those whose
    /// part in the copy lies in the range.
    fn whole_in(&self, from: usize, to: usize) -> (usize, usize) {
        let a = if from <= self.start { self.start / PIECE } else { from.div_ceil(PIECE) };
        let b = if to >= self.end { self.end.div_ceil(PIECE) } else { to / PIECE };
        (a, b.max(a))
    }

    /// A refresh took `[from, to)` the journal's way: the set pieces it
    /// holds whole for which `current(page, k)` (the journal's lock held)
    /// are cleared. Returns how many.
    pub(crate) fn settle(&self, from: usize, to: usize, mut current: impl FnMut(usize, usize) -> bool) -> u64 {
        if self.dirty() == 0 {
            return 0;
        }
        let (a, b) = self.whole_in(from, to);
        let mut cleared = 0;
        let first = self.first;
        self.words(a, b, |w, mask| {
            let set = self.bits[w].load(SeqCst) & mask;
            let mut clear = 0u64;
            let mut s = set;
            while s != 0 {
                let bit = s.trailing_zeros() as usize;
                s &= s - 1;
                let piece = first + w * 64 + bit;
                let at = piece * PIECE;
                if current(at / crate::watch::PAGE, at % crate::watch::PAGE / PIECE) {
                    clear |= 1 << bit;
                }
            }
            if clear != 0 {
                let old = self.bits[w].fetch_and(!clear, SeqCst);
                cleared += u64::from((old & clear).count_ones());
            }
            true
        });
        if cleared != 0 {
            self.dirty.fetch_sub(cleared, SeqCst);
        }
        cleared
    }
}

/// Copies by bucket of title memory.
struct Index(RwLock<HashMap<usize, Vec<Arc<Plane>>, Quick>>);

/// A hasher for bucket numbers.
#[derive(Default, Clone, Copy)]
struct Quick;
struct QuickHasher(u64);
impl std::hash::BuildHasher for Quick {
    type Hasher = QuickHasher;
    fn build_hasher(&self) -> QuickHasher {
        QuickHasher(0)
    }
}
impl std::hash::Hasher for QuickHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }
    fn write_usize(&mut self, n: usize) {
        self.0 = (n as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

static INDEX: OnceLock<Index> = OnceLock::new();

fn index() -> &'static Index {
    INDEX.get_or_init(|| Index(RwLock::new(HashMap::with_hasher(Quick))))
}

/// A plane for a new copy of `[start, end)`, found by [`mark`] from now on
/// (and born dirty). `None` without the switch.
pub(crate) fn register(start: usize, end: usize) -> Option<Arc<Plane>> {
    if !on() || start >= end {
        return None;
    }
    let plane = Arc::new(Plane::new(start, end));
    let mut map = index().0.write().unwrap_or_else(|e| e.into_inner());
    for b in start / BUCKET..end.div_ceil(BUCKET) {
        map.entry(b).or_default().push(plane.clone());
    }
    LIVE.fetch_add(1, Relaxed);
    Some(plane)
}

/// The copy that had `plane` is gone.
pub(crate) fn unregister(plane: &Arc<Plane>) {
    let mut map = index().0.write().unwrap_or_else(|e| e.into_inner());
    for b in plane.start / BUCKET..plane.end.div_ceil(BUCKET) {
        if let Some(v) = map.get_mut(&b) {
            v.retain(|p| !Arc::ptr_eq(p, plane));
            if v.is_empty() {
                map.remove(&b);
            }
        }
    }
    LIVE.fetch_sub(1, Relaxed);
}

/// The journal noted the pieces of `mask` of 64 KiB page `page` written
/// (called with its lock held): their bits are set in every copy.
pub(crate) fn mark(page: usize, mask: u16) {
    if !on() || mask == 0 {
        return;
    }
    let t = crate::substats::tsc();
    let at = page * crate::watch::PAGE;
    let end = at + crate::watch::PAGE;
    let map = index().0.read().unwrap_or_else(|e| e.into_inner());
    // The page lies in one bucket (buckets are whole pages).
    if let Some(planes) = map.get(&(at / BUCKET)) {
        for plane in planes {
            if plane.end <= at || plane.start >= end {
                continue;
            }
            let base = at / PIECE;
            let mut k = 0;
            while k < PER_PAGE {
                if mask & (1 << k) == 0 {
                    k += 1;
                    continue;
                }
                let mut e = k + 1;
                while e < PER_PAGE && mask & (1 << e) != 0 {
                    e += 1;
                }
                plane.set(base + k, base + e);
                k = e;
            }
            COUNT[MARKS].fetch_add(1, Relaxed);
        }
    }
    drop(map);
    COUNT[MARK_TICKS].fetch_add(crate::substats::tsc().wrapping_sub(t), Relaxed);
}

/// Live planes.
static LIVE: AtomicU64 = AtomicU64::new(0);

/// Counters since the last line ([`line`]).
pub(crate) const MARKS: usize = 0;
pub(crate) const MARK_TICKS: usize = 1;
/// Refreshes the plane judged (write-watched or guarded copies).
pub(crate) const JUDGED: usize = 2;
/// Of those, judged clean and scanned; their bytes.
pub(crate) const CLEAN: usize = 3;
pub(crate) const CLEAN_BYTES: usize = 4;
/// Not scanned / scanned but dirty.
pub(crate) const NOT_SCANNED: usize = 5;
pub(crate) const DIRTY: usize = 6;
/// Observe: clean by the plane but the journal's way copied (refreshes,
/// bytes copied, bytes of those that differed from the copy: MUST be 0).
pub(crate) const X_REFRESHES: usize = 7;
pub(crate) const X_BYTES: usize = 8;
pub(crate) const X_DIFFERED: usize = 9;
/// Observe: dirty by the plane but nothing copied.
pub(crate) const Y_REFRESHES: usize = 10;
/// Fast path: answered with nothing copied; refreshes skipped at
/// `Batch::add`.
pub(crate) const HITS: usize = 11;
pub(crate) const ADD_SKIPS: usize = 12;
/// Pieces cleared by settles; settles.
pub(crate) const CLEARED: usize = 13;
pub(crate) const SETTLES: usize = 14;
/// Rounding to 4 KiB: bytes added.
pub(crate) const ROUNDED: usize = 15;
/// Of the judged clean, scanned by the light refresh's bits (views).
pub(crate) const BY_VIEW: usize = 16;
/// Mode 3: dirty refreshes copied from the bits alone; their bytes.
pub(crate) const BY_BITS: usize = 17;
pub(crate) const BY_BITS_BYTES: usize = 18;
/// Observe: differing bytes of clean pieces the title wrote after the
/// asking (not the plane's fault).
pub(crate) const X_LATE: usize = 19;
/// Not scanned, by cause ([`crate::watch::not_scanned_why`]).
pub(crate) const NS_NONE: usize = 20;
pub(crate) const NS_OUTSIDE: usize = 21;
pub(crate) const NS_VIEW: usize = 22;
/// [`echo`]: pieces set; bytes compared instead of copied.
pub(crate) const ECHO_SET: usize = 23;
pub(crate) const ECHO_BYTES: usize = 24;
/// [`under`]: ranges under flights answered from the bits, and those
/// that went to the journal.
pub(crate) const UNDER_BITS: usize = 25;
pub(crate) const UNDER_JOURNAL: usize = 26;
/// Rescans: flushes whose asking scanned for the plane.
pub(crate) const RESCANS: usize = 27;
/// [`crate::watch::pool_bits`]: ranges not scanned asked about and then
/// copied from the bits.
pub(crate) const SCANNED_NOW: usize = 28;
/// `VICTORY_COPY_AHEAD`: copies handed to workers, their bytes, jobs, and
/// the submitting thread's ticks waiting for them.
pub(crate) const AHEAD_COPIES: usize = 29;
pub(crate) const AHEAD_BYTES: usize = 30;
pub(crate) const AHEAD_JOBS: usize = 31;
pub(crate) const AHEAD_WAIT: usize = 32;
const COUNTS: usize = 33;
pub(crate) static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

pub(crate) fn count(at: usize, n: u64) {
    COUNT[at].fetch_add(n, Relaxed);
}

thread_local! {
    /// Observe: the plane of the copy whose scanned refresh goes the
    /// journal's way now; what it copies where the plane is clean is
    /// compared first ([`before_copy`]).
    static JUDGED_PLANE: std::cell::RefCell<Option<Arc<Plane>>> = const { std::cell::RefCell::new(None) };
}

/// Observe: a refresh judged scanned is about to go the journal's way
/// (`plane`), or `None`; ends with [`judged_done`].
pub(crate) fn judged(plane: Option<Arc<Plane>>) {
    JUDGED_PLANE.with(|j| *j.borrow_mut() = plane);
}

pub(crate) fn judged_done() {
    JUDGED_PLANE.with(|j| *j.borrow_mut() = None);
}

/// Observe, inside a scanned refresh: the journal's way copies title
/// memory `[from, from + held.len())` over `held` (the copy's bytes there,
/// before). The bytes of pieces the plane holds clean that differ are
/// counted: the plane would have left them stale (mode 1 for a range
/// clean whole, mode 3 for every piece).
pub(crate) fn before_copy(from: usize, held: &[u8]) {
    let Some(plane) = JUDGED_PLANE.with(|j| j.borrow().clone()) else {
        return;
    };
    let to = from + held.len();
    // The clean stretches: the range without its set pieces.
    let mut clean: Vec<(usize, usize)> = Vec::new();
    let mut at = from;
    for (a, b) in plane.dirty_runs(from, to) {
        if a > at {
            clean.push((at, a));
        }
        at = at.max(b);
    }
    if at < to {
        clean.push((at, to));
    }
    let (mut n, mut late) = (0, 0);
    for (a, b) in clean {
        let mut title = vec![0u8; b - a];
        if !crate::host::read_into(a as *const u8, &mut title) {
            continue;
        }
        // By piece: one the title wrote after the asking (the kernel or
        // the guards hold the write, not told yet) is no fault of the
        // plane's: the next asking marks it.
        let mut at = a;
        while at < b {
            let until = ((at / PIECE + 1) * PIECE).min(b);
            let differ = title[at - a..until - a].iter().zip(&held[at - from..until - from]).filter(|(x, y)| x != y).count();
            if differ != 0 {
                if crate::watch::written_unasked(at) {
                    late += differ;
                } else {
                    n += differ;
                }
            }
            at = until;
        }
    }
    count(X_LATE, late as u64);
    if n != 0 {
        count(X_DIFFERED, n as u64);
        static SAID: AtomicU64 = AtomicU64::new(0);
        let said = SAID.fetch_add(1, Relaxed) + 1;
        if said <= 32 || said.is_power_of_two() {
            tracing::warn!(
                said,
                address = format_args!("{from:#x}"),
                bytes = held.len(),
                differing = n,
                "the dirty plane holds clean pieces that differ from title memory (VICTORY_DIRTY_PLANE=observe)"
            );
        }
    }
}

/// `VICTORY_COPY_AHEAD=N` (N 1 to 8; off by default): during a flush of
/// refreshes the copies from title memory into host copies are not made
/// on the submitting thread as each refresh decides them but noted, and
/// at the end of the flush cut into jobs of at least 128 KiB (about
/// 1/N of the whole each, at most 1 MiB) for the worker threads, which
/// make them while the submitting thread waits ([`ahead_end`]). The
/// workers only copy bytes: what to copy, the bits, the journal and the
/// guards are all decided before, on the submitting thread, with their
/// locks; a copy only lands into its own host copy's memory, which nothing
/// reads before the flush returns.
pub(crate) fn ahead_n() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| std::env::var("VICTORY_COPY_AHEAD").ok().and_then(|v| v.trim().parse::<usize>().ok()).map_or(0, |n| n.min(8)))
}

thread_local! {
    /// The copies noted in the flush going on (dst, src, len).
    static AHEAD: std::cell::RefCell<Option<Vec<(usize, usize, usize)>>> = const { std::cell::RefCell::new(None) };
}

/// A flush begins: copies are noted from here to [`ahead_end`].
pub(crate) fn ahead_begin() {
    if ahead_n() != 0 {
        AHEAD.with(|a| *a.borrow_mut() = Some(Vec::new()));
    }
}

/// A copy of `len` bytes from title `src` to host `dst`: noted if a flush
/// is going on with the switch (true), else to be made by the caller.
pub(crate) fn ahead_push(dst: usize, src: usize, len: usize) -> bool {
    AHEAD.with(|a| match a.borrow_mut().as_mut() {
        Some(v) if len != 0 => {
            v.push((dst, src, len));
            true
        }
        _ => false,
    })
}

/// The copies noted so far are made; noting goes on.
pub(crate) fn ahead_join() {
    let copies = AHEAD.with(|a| a.borrow_mut().as_mut().map(std::mem::take));
    if let Some(copies) = copies {
        run_ahead(copies);
    }
}

/// The flush ends: every copy noted is made before this returns.
pub(crate) fn ahead_end() {
    if let Some(copies) = AHEAD.with(|a| a.borrow_mut().take()) {
        run_ahead(copies);
    }
}

/// `copies` as jobs for the workers ([`ahead_n`]), waited for.
fn run_ahead(copies: Vec<(usize, usize, usize)>) {
    if copies.is_empty() {
        return;
    }
    let t = crate::substats::tsc();
    let total: usize = copies.iter().map(|c| c.2).sum();
    count(AHEAD_COPIES, copies.len() as u64);
    count(AHEAD_BYTES, total as u64);
    let job = (total / ahead_n().max(1)).clamp(128 << 10, 1 << 20);
    let mut jobs: Vec<Box<dyn FnOnce() + Send>> = Vec::new();
    let mut group: Vec<(usize, usize, usize)> = Vec::new();
    let mut bytes = 0;
    for (dst, src, len) in copies {
        let mut at = 0;
        while at < len {
            let n = (job - bytes).min(len - at);
            group.push((dst + at, src + at, n));
            at += n;
            bytes += n;
            if bytes >= job {
                let g = std::mem::take(&mut group);
                jobs.push(Box::new(move || copy_group(g)));
                bytes = 0;
            }
        }
    }
    if !group.is_empty() {
        jobs.push(Box::new(move || copy_group(group)));
    }
    count(AHEAD_JOBS, jobs.len() as u64);
    crate::shadow::wide_run(jobs);
    count(AHEAD_WAIT, crate::substats::tsc().wrapping_sub(t));
}

fn copy_group(group: Vec<(usize, usize, usize)>) {
    for (dst, src, len) in group {
        crate::host::copy_mapped(dst as *mut u8, src as *const u8, len, false);
    }
}

/// The frame line's companion with the switch.
pub(crate) fn line(frames: f64) {
    if !on() || frames <= 0.0 {
        return;
    }
    let c = COUNT.each_ref().map(|a| a.swap(0, Relaxed));
    let n = |v: u64| v as f64 / frames;
    let mb = |v: u64| v as f64 / frames / (1 << 20) as f64;
    let mark_ms = if crate::substats::on() {
        format!("{:.2} ms", crate::substats::ticks_ms(c[MARK_TICKS]) / frames)
    } else {
        format!("{:.1} Mticks", c[MARK_TICKS] as f64 / frames / 1e6)
    };
    let name = match mode() {
        Mode::Observe => "observe",
        Mode::Fast => "1",
        Mode::Views => "2",
        Mode::Bits => "3",
        Mode::Off => "off",
    };
    if mode() == Mode::Observe {
        tracing::info!(
            "dirty plane (observe) per frame: {:.0} refreshes judged, {:.0} clean and scanned ({:.1} MB; {:.0} by view bits), \
             {:.0} not scanned (no asking {:.0}, outside it {:.0}, view blocks open {:.0}), {:.0} dirty; clean by the plane but the journal copied: {:.1} refreshes {:.3} MB, \
             bytes of clean pieces found differing when copied {:.0} (MUST be 0; written after the asking {:.0}); dirty by the plane but nothing copied: {:.0}; \
             marks {:.0} in {mark_ms}; settles {:.0} clearing {:.0} pieces; {} copies with planes (VICTORY_DIRTY_PLANE=observe)",
            n(c[JUDGED]),
            n(c[CLEAN]),
            mb(c[CLEAN_BYTES]),
            n(c[BY_VIEW]),
            n(c[NOT_SCANNED]),
            n(c[NS_NONE]),
            n(c[NS_OUTSIDE]),
            n(c[NS_VIEW]),
            n(c[DIRTY]),
            n(c[X_REFRESHES]),
            mb(c[X_BYTES]),
            n(c[X_DIFFERED]),
            n(c[X_LATE]),
            n(c[Y_REFRESHES]),
            n(c[MARKS]),
            n(c[SETTLES]),
            n(c[CLEARED]),
            LIVE.load(Relaxed),
        );
    } else {
        tracing::info!(
            "dirty plane per frame: {:.0} refreshes judged, fast path {:.0} ({:.1} MB not walked; {:.0} by view bits) + {:.0} skipped \
             at add; dirty from the bits {:.0} ({:.2} MB copied, of it {:.2} MB echo compared; {:.0} echo pieces set); \
             fallbacks: {:.0} not scanned (no asking {:.0}, outside it {:.0}, view blocks open {:.0}; {:.0} flushes rescanned), \
             {:.0} dirty; under flights from the bits {:.0}, from the journal {:.0}; marks {:.0} in {mark_ms}; settles {:.0} clearing {:.0} pieces; \
             rounding to 4 KiB added {:.3} MB; {} copies with planes; not scanned asked then from the bits \
             (VICTORY_POOL_BITS=1) {:.0}; copied ahead (VICTORY_COPY_AHEAD) {:.0} copies {:.1} MB in {:.0} jobs, waited {} \
             (VICTORY_DIRTY_PLANE={name})",
            n(c[JUDGED]),
            n(c[HITS]),
            mb(c[CLEAN_BYTES]),
            n(c[BY_VIEW]),
            n(c[ADD_SKIPS]),
            n(c[BY_BITS]),
            mb(c[BY_BITS_BYTES]),
            mb(c[ECHO_BYTES]),
            n(c[ECHO_SET]),
            n(c[NOT_SCANNED]),
            n(c[NS_NONE]),
            n(c[NS_OUTSIDE]),
            n(c[NS_VIEW]),
            n(c[RESCANS]),
            n(c[DIRTY]),
            n(c[UNDER_BITS]),
            n(c[UNDER_JOURNAL]),
            n(c[MARKS]),
            n(c[SETTLES]),
            n(c[CLEARED]),
            mb(c[ROUNDED]),
            LIVE.load(Relaxed),
            n(c[SCANNED_NOW]),
            n(c[AHEAD_COPIES]),
            mb(c[AHEAD_BYTES]),
            n(c[AHEAD_JOBS]),
            if crate::substats::on() {
                format!("{:.2} ms", crate::substats::ticks_ms(c[AHEAD_WAIT]) / frames)
            } else {
                format!("{:.1} Mticks", c[AHEAD_WAIT] as f64 / frames / 1e6)
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_plane_is_all_dirty_and_counts_its_pieces() {
        let p = Plane::new(0x1_0800, 0x1_0800 + 3 * PIECE);
        // 0x10800.. touches pieces 0x10, 0x11, 0x12, 0x13.
        assert_eq!(p.dirty(), 4);
        assert!(!p.clean(0x1_0800, 0x1_0900));
        let q = Plane::new(0, 64 * PIECE * 2 + 5);
        assert_eq!(q.dirty(), 129);
    }

    #[test]
    fn settle_clears_only_pieces_held_whole_and_current() {
        let start = 0x10_0000 + 100;
        let end = start + 8 * PIECE;
        let p = Plane::new(start, end);
        assert_eq!(p.dirty(), 9);
        // A range not 4 KiB aligned inside the copy: its edge pieces stay.
        let cleared = p.settle(start + PIECE, start + 3 * PIECE, |_, _| true);
        // Wholly in [0x101064, 0x103064): piece 0x102 alone.
        assert_eq!(cleared, 1);
        assert_eq!(p.dirty(), 8);
        assert!(p.clean(0x10_2000, 0x10_3000));
        // From the copy's start: the first piece is held whole (the copy
        // has only its part from `start`).
        p.settle(start, 0x10_0000 + PIECE, |_, _| true);
        assert_eq!(p.dirty(), 7);
        assert!(p.clean(start, 0x10_1000));
        assert!(!p.clean(start, 0x10_1001));
        // Not current: kept (piece 0x105).
        assert_eq!(p.settle(start, end, |_, k| k != 5), 6);
        assert_eq!(p.dirty(), 1);
        assert!(!p.clean(0x10_0000 + 5 * PIECE, 0x10_0000 + 5 * PIECE + 1));
        assert!(p.clean(0x10_0000 + 6 * PIECE, end));
    }

    #[test]
    fn dirty_runs_are_the_set_pieces_cut_to_the_range() {
        let start = 0x20_0000 + 10;
        let p = Plane::new(start, start + 130 * PIECE);
        p.settle(0, usize::MAX, |_, _| true);
        assert_eq!(p.dirty(), 0);
        assert!(p.dirty_runs(0, usize::MAX).is_empty());
        let base = 0x20_0000 / PIECE;
        p.set(base, base + 1);
        p.set(base + 62, base + 66);
        p.set(base + 130, base + 131);
        assert_eq!(
            p.dirty_runs(0, usize::MAX),
            vec![(start, 0x20_1000), (0x20_0000 + 62 * PIECE, 0x20_0000 + 66 * PIECE), (0x20_0000 + 130 * PIECE, start + 130 * PIECE)]
        );
        assert_eq!(p.dirty_runs(0x20_0000 + 63 * PIECE + 7, 0x20_0000 + 64 * PIECE), vec![(0x20_0000 + 63 * PIECE + 7, 0x20_0000 + 64 * PIECE)]);
    }

    #[test]
    fn echo_pieces_are_cut_out_and_taken_once() {
        let p = Plane::new(0x30_0000, 0x30_0000 + 8 * PIECE);
        assert_eq!(p.echo_take(0x30_0000, 0x30_2000), vec![(0x30_0000, 0x30_2000, false)]);
        p.echo_set(0x30_1000 + 5, 0x30_3000);
        assert_eq!(
            p.echo_take(0x30_0800, 0x30_4000),
            vec![(0x30_0800, 0x30_1000, false), (0x30_1000, 0x30_3000, true), (0x30_3000, 0x30_4000, false)]
        );
        // Taken: no echo left in the pieces held whole.
        assert_eq!(p.echo_take(0x30_0000, 0x30_8000), vec![(0x30_0000, 0x30_8000, false)]);
    }

    #[test]
    fn marks_reach_every_copy_that_holds_the_pieces_and_no_other() {
        MODE_HERE.with(|m| m.set(Some(Mode::Observe)));
        let page = 0x7_1234_0000usize / crate::watch::PAGE;
        let at = page * crate::watch::PAGE;
        let a = register(at, at + crate::watch::PAGE).unwrap();
        let b = register(at + 2 * PIECE, at + 3 * PIECE).unwrap();
        let c = register(at + crate::watch::PAGE, at + 2 * crate::watch::PAGE).unwrap();
        for p in [&a, &b, &c] {
            p.settle(0, usize::MAX, |_, _| true);
            assert_eq!(p.dirty(), 0);
        }
        mark(page, 1 << 2 | 1 << 3);
        assert_eq!(a.dirty(), 2);
        assert_eq!(b.dirty(), 1);
        assert_eq!(c.dirty(), 0);
        assert!(!a.clean(at + 3 * PIECE, at + 3 * PIECE + 1));
        assert!(a.clean(at + 4 * PIECE, at + crate::watch::PAGE));
        // A mark again of a set bit counts nothing new.
        mark(page, 1 << 2);
        assert_eq!(a.dirty(), 2);
        unregister(&b);
        mark(page, u16::MAX);
        assert_eq!(a.dirty(), 16);
        assert_eq!(b.dirty(), 1);
        for p in [&a, &c] {
            unregister(p);
        }
        MODE_HERE.with(|m| m.set(None));
    }
}
