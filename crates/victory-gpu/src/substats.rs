//! The submitting thread's preparing in parts that add up
//! (`VICTORY_SUBMIT_STATS=1`; off by default). Counting only: what is done
//! and in which order is the same with the switch.
//!
//! The frame line's "preparing" is split by `host::PREP_PARTS` into six
//! numbers; the lists' steps and `card_before` are one number each there.
//! With the switch, per frame:
//!
//! - the lists' steps by kind (title copies, fills, refreshes noted, runs,
//!   host work, shader writes, textures), each without the flushes of
//!   refreshes it caused, which are counted by cause (a title copy, a run,
//!   the end of the submission, a copy given to shaders);
//! - the pages the refreshes visit (`Shadow::copy_stale`,
//!   `Shadow::copy_stale_fine`), the guards' blocks (`watch::guard_at`) and
//!   the journal's entries handed out for a range (`watch::writes`);
//! - the distinct host copies refreshed per submission;
//! - `card_before` in parts (gathering what changed, recording the copies
//!   up, recording the hash passes, closing and executing the sync list,
//!   the compare and the rest);
//! - the thread's processor cycles while preparing (`QueryThreadCycleTime`).
//!
//! One line, `submit parts per frame: ...`, whose parts add up to the
//! preparing (a part that is not timed on its own is the rest of the timed
//! part around it). The steps are timed with the processor's time stamp
//! counter (one read per step, some 34,000 a frame), not with the clock.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether `VICTORY_SUBMIT_STATS=1`.
#[inline]
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("VICTORY_SUBMIT_STATS").is_some_and(|v| v == "1");
        if on {
            let _ = BASE.get_or_init(|| (std::time::Instant::now(), tsc()));
        }
        on
    })
}

/// The clock and the time stamp counter when counting began: the counter's
/// ticks per microsecond, measured over the whole run.
static BASE: OnceLock<(std::time::Instant, u64)> = OnceLock::new();

/// The processor's time stamp counter (nanoseconds since the first call
/// where there is none).
#[inline]
pub(crate) fn tsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: reads a counter; no memory is touched.
        unsafe { core::arch::x86_64::_rdtsc() }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        static T0: OnceLock<std::time::Instant> = OnceLock::new();
        T0.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
    }
}

/// Ticks of [`tsc`] per microsecond.
fn ticks_per_us() -> f64 {
    let Some(&(at, ticks)) = BASE.get() else {
        return 1000.0;
    };
    let us = at.elapsed().as_secs_f64() * 1e6;
    if us < 1000.0 {
        return 1000.0;
    }
    (tsc().saturating_sub(ticks) as f64 / us).max(1.0)
}

/// Milliseconds of `ticks` of [`tsc`].
pub(crate) fn ticks_ms(ticks: u64) -> f64 {
    ticks as f64 / ticks_per_us() / 1e3
}

/// Kinds of a list's steps ([`step`]).
pub(crate) const COPY: usize = 0;
pub(crate) const FILL: usize = 1;
pub(crate) const REFRESH: usize = 2;
pub(crate) const RUN: usize = 3;
pub(crate) const HOST: usize = 4;
pub(crate) const GPU_WRITE: usize = 5;
pub(crate) const TEXTURE: usize = 6;
/// `VICTORY_STEPS_COMPACT`: a list's table of refreshes (one per run of
/// steps between title writes), and a list's fills in one step.
pub(crate) const REFRESHES: usize = 7;
pub(crate) const FILLS: usize = 8;
const KINDS: usize = 9;
const KIND_NAMES: [&str; KINDS] = [
    "title copies",
    "fills",
    "refreshes noted",
    "runs",
    "host work",
    "shader writes",
    "textures",
    "refresh tables",
    "fill groups",
];

/// Per kind: steps, items in them (a table's copies, a group's fills),
/// ticks without the flushes inside.
static STEPS: [[AtomicU64; 3]; KINDS] = [const { [const { AtomicU64::new(0) }; 3] }; KINDS];

/// A step of `kind` with `items` items took `ticks` (flushes it caused
/// not included).
#[inline]
pub(crate) fn step(kind: usize, items: u64, ticks: u64) {
    let s = &STEPS[kind];
    s[0].fetch_add(1, Relaxed);
    s[1].fetch_add(items, Relaxed);
    s[2].fetch_add(ticks, Relaxed);
}

/// Causes of a flush of refreshes ([`flush`]).
pub(crate) const BY_COPY: usize = 0;
pub(crate) const BY_RUN: usize = 1;
pub(crate) const BY_END: usize = 2;
pub(crate) const BY_ONE: usize = 3;
const CAUSES: usize = 4;
const CAUSE_NAMES: [&str; CAUSES] = ["title copy", "run", "final", "flush_one"];

/// Per cause: flushes, copies refreshed, copies left pending (a title
/// copy with `VICTORY_STEPS_COMPACT` flushes only the copies its
/// destination touches), ticks.
static FLUSHES: [[AtomicU64; 4]; CAUSES] = [const { [const { AtomicU64::new(0) }; 4] }; CAUSES];

/// A flush for `cause` refreshed `copies` copies, left `kept` pending, and
/// took `ticks`.
pub(crate) fn flush(cause: usize, copies: usize, kept: usize, ticks: u64) {
    let f = &FLUSHES[cause];
    f[0].fetch_add(1, Relaxed);
    f[1].fetch_add(copies as u64, Relaxed);
    f[2].fetch_add(kept as u64, Relaxed);
    f[3].fetch_add(ticks, Relaxed);
}

/// Walks over pages ([`pages`]).
pub(crate) const COPY_STALE: usize = 0;
pub(crate) const COPY_STALE_FINE: usize = 1;
pub(crate) const GUARD_AT: usize = 2;
pub(crate) const JOURNAL: usize = 3;
const WALKS: usize = 4;
const WALK_NAMES: [&str; WALKS] = [
    "copy_stale pages",
    "copy_stale_fine pages",
    "guard_at blocks",
    "journal entries handed out",
];

/// Per walk: calls, pages (blocks, entries) visited.
static PAGES: [[AtomicU64; 2]; WALKS] = [const { [const { AtomicU64::new(0) }; 2] }; WALKS];

/// A walk of kind `walk` over `n` pages; nothing without the switch.
#[inline]
pub(crate) fn pages(walk: usize, n: usize) {
    if on() {
        PAGES[walk][0].fetch_add(1, Relaxed);
        PAGES[walk][1].fetch_add(n as u64, Relaxed);
    }
}

/// Submissions, refreshes of copies done (`Shadow::update` calls),
/// distinct copies refreshed (summed over submissions), thread cycles
/// while preparing, microseconds of preparing.
static SUBMITS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// A submission's preparing ended: it took `us` (as the frame line counts
/// it) and `cycles` of the thread; its refreshes were `updates` calls over
/// `distinct` copies.
pub(crate) fn submitted(us: u64, cycles: u64, updates: usize, distinct: usize) {
    SUBMITS[0].fetch_add(1, Relaxed);
    SUBMITS[1].fetch_add(updates as u64, Relaxed);
    SUBMITS[2].fetch_add(distinct as u64, Relaxed);
    SUBMITS[3].fetch_add(cycles, Relaxed);
    SUBMITS[4].fetch_add(us, Relaxed);
}

/// Microseconds of `host::PREP_PARTS` (kept apart, the frame line takes
/// those), and the settles inside parts 0 and 3 (not in the preparing).
static PARTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
pub(crate) const SETTLED_ASKING: usize = 6;
pub(crate) const SETTLED_SNAPSHOTS: usize = 7;

/// Part `i` of the preparing took `us`.
#[inline]
pub(crate) fn part(i: usize, us: u64) {
    PARTS[i].fetch_add(us, Relaxed);
}

/// `card_before`'s parts, ticks.
pub(crate) const CARD_GATHER: usize = 0;
pub(crate) const CARD_COPIES: usize = 1;
pub(crate) const CARD_HASH: usize = 2;
pub(crate) const CARD_EXECUTE: usize = 3;
static CARD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

#[inline]
pub(crate) fn card(i: usize, ticks: u64) {
    CARD[i].fetch_add(ticks, Relaxed);
}

/// Recording (`VICTORY_STEPS_COMPACT`): refreshes noted into a list's
/// table, shader writes declared again in a list and dropped, the title's
/// memory-to-memory copies recorded as title copies.
pub(crate) const RECORDED_REFRESHES: usize = 0;
pub(crate) const DROPPED_GPU_WRITES: usize = 1;
pub(crate) const MEMORY_COPIES: usize = 2;
static RECORDED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

#[inline]
pub(crate) fn recorded(i: usize) {
    if on() {
        RECORDED[i].fetch_add(1, Relaxed);
    }
}

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn QueryThreadCycleTime(thread: windows_sys::Win32::Foundation::HANDLE, cycles: *mut u64) -> i32;
}

/// The calling thread's processor cycles so far.
pub(crate) fn thread_cycles() -> u64 {
    let mut cycles = 0u64;
    // SAFETY: the pseudo-handle of this thread and a local out value.
    unsafe { QueryThreadCycleTime(windows_sys::Win32::System::Threading::GetCurrentThread(), &mut cycles) };
    cycles
}

/// The frame line's companion with the switch: everything above per frame.
pub(crate) fn line(frames: f64) {
    if !on() || frames <= 0.0 {
        return;
    }
    let per_us = ticks_per_us();
    let ms_t = |ticks: u64| ticks as f64 / per_us / 1e3 / frames;
    let ms_u = |us: u64| us as f64 / 1e3 / frames;
    let n = |v: u64| v as f64 / frames;
    let parts = PARTS.each_ref().map(|a| a.swap(0, Relaxed));
    let steps = STEPS.each_ref().map(|s| s.each_ref().map(|a| a.swap(0, Relaxed)));
    let flushes = FLUSHES.each_ref().map(|f| f.each_ref().map(|a| a.swap(0, Relaxed)));
    let walks = PAGES.each_ref().map(|p| p.each_ref().map(|a| a.swap(0, Relaxed)));
    let [subs, updates, distinct, cycles, prep_us] = SUBMITS.each_ref().map(|a| a.swap(0, Relaxed));
    let card = CARD.each_ref().map(|a| a.swap(0, Relaxed));
    let rec = RECORDED.each_ref().map(|a| a.swap(0, Relaxed));

    let preparing = ms_u(prep_us);
    let asking = ms_u(parts[0].saturating_sub(parts[SETTLED_ASKING]));
    let snapshots = ms_u(parts[3].saturating_sub(parts[SETTLED_SNAPSHOTS]));
    // The lists' steps: by kind, the flushes inside, the loop's rest.
    let kinds_ms: f64 = steps.iter().map(|s| ms_t(s[2])).sum();
    let inside = [BY_COPY, BY_RUN, BY_ONE].map(|c| ms_t(flushes[c][3]));
    let inside_ms: f64 = inside.iter().sum();
    let steps_part = ms_u(parts[1]);
    let loop_rest = steps_part - kinds_ms - inside_ms;
    let final_flush = ms_t(flushes[BY_END][3]);
    let final_part = ms_u(parts[2]);
    let card_part = ms_u(parts[4]);
    let [gather, copies, hash, execute] = card.map(ms_t);
    let compare = card_part - gather - copies - hash - execute;
    let sum = asking + steps_part + final_part + snapshots + card_part;

    let mut kinds = String::new();
    for (k, name) in KIND_NAMES.iter().enumerate() {
        let [count, items, ticks] = steps[k];
        if count > 0 {
            kinds += &format!("{name} {:.0}x", n(count));
            if items != count {
                kinds += &format!(" ({:.0} items)", n(items));
            }
            kinds += &format!(" {:.2}; ", ms_t(ticks));
        }
    }
    let mut causes = String::new();
    for (c, name) in CAUSE_NAMES.iter().enumerate() {
        let [count, copies, kept, ticks] = flushes[c];
        if count > 0 {
            causes += &format!("{name} {:.0}x {:.0} copies", n(count), n(copies));
            if kept > 0 {
                causes += &format!(" ({:.0} left pending)", n(kept));
            }
            causes += &format!(" {:.2}; ", ms_t(ticks));
        }
    }
    let mut pages = String::new();
    for (w, name) in WALK_NAMES.iter().enumerate() {
        let [calls, visited] = walks[w];
        if calls > 0 {
            pages += &format!("{name} {:.0} in {:.0} calls; ", n(visited), n(calls));
        }
    }
    let per_sub = |v: u64| if subs > 0 { v as f64 / subs as f64 } else { 0.0 };
    let (zero_n, zero_mb) = crate::zerocopy::take_served(frames);
    tracing::info!(
        "submit parts per frame: preparing {preparing:.2} ms = asking and look under flights {asking:.2} + steps {steps_part:.2} \
         [by kind: {kinds}flushes inside: {causes}loop rest {loop_rest:.2}] + final flush {final_part:.2} (refreshes {final_flush:.2}) \
         + snapshots and card results {snapshots:.2} + card_before {card_part:.2} [gather {gather:.2}, record copies {copies:.2}, \
         record hash {hash:.2}, close and execute {execute:.2}, compare and rest {compare:.2}]; parts sum {sum:.2} ms ({:+.1} %); \
         settles left out {:.2} ms; pages: {pages}copies refreshed {:.0} per frame, {:.1} distinct and {:.1} refreshes per \
         submission, {:.1} submissions; thread {:.1} Mcycles per submission, {:.2} GHz while preparing; recorded: {:.0} refreshes \
         into tables, {:.0} repeated shader writes dropped, {:.0} memory copies as title copies; zero copy: {zero_mb:.1} MB \
         served without copies in {zero_n:.0} refreshes (VICTORY_SUBMIT_STATS=1)",
        if preparing > 0.0 { (sum / preparing - 1.0) * 100.0 } else { 0.0 },
        ms_u(parts[SETTLED_ASKING] + parts[SETTLED_SNAPSHOTS]),
        n(updates),
        per_sub(distinct),
        per_sub(updates),
        n(subs),
        per_sub(cycles) / 1e6,
        if prep_us > 0 { cycles as f64 / prep_us as f64 / 1e3 } else { 0.0 },
        n(rec[RECORDED_REFRESHES]),
        n(rec[DROPPED_GPU_WRITES]),
        n(rec[MEMORY_COPIES]),
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_counter_moves_and_cycles_are_read() {
        let a = super::tsc();
        let mut x = 0u64;
        for i in 0..10_000u64 {
            x = x.wrapping_add(std::hint::black_box(i));
        }
        std::hint::black_box(x);
        assert!(super::tsc() > a);
        assert!(super::thread_cycles() > 0);
    }
}
