//! Runs of the title's indirect executions that one host `ExecuteIndirect`
//! can take (`VICTORY_EI_STATS=1` counts them, `VICTORY_EI_MERGE=1` merges
//! them; both off by default).
//!
//! On the console an indirect execution is cheap, so the title issues
//! thousands in a row with the same pipeline and state, each naming a few
//! records. With batched validation (`VICTORY_INDIRECT_BATCH=1`,
//! `crate::draw`) each one's records are clamped by a batch into a place of
//! their own in the list's batch buffer, handed out one after another; two
//! executions in a row whose places touch are then one execution of the
//! records of both, as long as nothing else was recorded between them.
//!
//! A run is open from a batched execution until anything else reaches the
//! list ([`End`]): any other title command (`crate::list` ends it before the
//! command does anything), or an execution that cannot join ([`rule`]).
//! With merging, the run's host execution is recorded only when it ends,
//! with the records of all its calls, and the calls after the first skip
//! what the first did for the draw (binding, tables, refreshes of what the
//! draw reads): the state they would bind is the same, since no title
//! command came between. Their own records are still clamped and their
//! argument copies still brought up to date, each by itself.

use std::sync::atomic::{AtomicU64, Ordering};

/// `VICTORY_EI_MERGE=1`: merge runs (and count them, as [`stats`]).
pub(crate) fn merge() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_EI_MERGE").is_some_and(|v| v == "1"))
}

/// `VICTORY_EI_STATS=1` (or merging): runs are followed and counted.
pub(crate) fn stats() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| merge() || std::env::var_os("VICTORY_EI_STATS").is_some_and(|v| v == "1"))
}

/// Why a run ended: the next execution could not join it (the first
/// group), or another title command came (the second).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    /// Another kind of execution or another record stride (another host
    /// command signature).
    Kind,
    /// Another title pipeline.
    Pipeline,
    /// An execution no batch takes (an indirect dispatch, more than the
    /// batch's records, a layout a job cannot hold): clamped alone.
    Alone,
    /// Its records' place in the batch buffer does not follow the run's
    /// (a bigger buffer, or another host list).
    Place,
    /// No open batch of its copies has room: one would be opened, its clamp
    /// dispatch recorded.
    Batch,
    /// Its shaders store to buffers (they end the batches).
    Stores,
    /// `VICTORY_INDIRECT_BATCH=check`: every execution is clamped alone.
    Check,
    /// More records than one host execution is given.
    Records,
    /// Title commands: root constants, root views, tables, a pipeline,
    /// other state (targets, viewports, heaps, buffers...), work
    /// (a draw or dispatch that is not indirect, or work of ours in its
    /// place), barriers, pipeline syncs, copies (clears and resolves too),
    /// queries, the list's close or reset, memory writes and waits.
    Constants,
    Views,
    Tables,
    SetPipeline,
    State,
    Work,
    Barrier,
    Sync,
    Copy,
    Query,
    Close,
    Memory,
}

const ENDS: usize = End::Memory as usize + 1;

/// What [`rule`] compares: an open run, or the next execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shape {
    /// Kind (PC argument numbering) and record stride.
    pub kind: u32,
    pub stride: u32,
    /// The title pipeline bound.
    pub pipeline: usize,
    /// The host list and the batch buffer (interface pointers).
    pub list: usize,
    pub buffer: usize,
    /// For a run: where in the batch buffer its records end, and how many
    /// it has. For the next execution: where its records would go, and
    /// how many.
    pub at: u64,
    pub records: u32,
}

/// What else decides whether the next execution can join: whether a batch
/// takes it, whether an open batch of its copies has room, whether its
/// shaders store to buffers, `check`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Next {
    pub shape: Shape,
    pub batched: bool,
    pub batch_open: bool,
    pub stores: bool,
    pub check: bool,
}

/// Whether execution `next` can be taken by the run `run`: the same host
/// signature and title pipeline, on the same host list, its records placed
/// in the batch buffer right where the run's end, with nothing to record
/// before it (an open batch of its copies has room), shaders that store to
/// no buffer, and a count of records that fits.
pub(crate) fn rule(run: &Shape, next: &Next) -> Result<(), End> {
    let n = &next.shape;
    if next.check {
        return Err(End::Check);
    }
    if !next.batched {
        return Err(End::Alone);
    }
    if (run.kind, run.stride) != (n.kind, n.stride) {
        return Err(End::Kind);
    }
    if run.pipeline != n.pipeline {
        return Err(End::Pipeline);
    }
    if next.stores {
        return Err(End::Stores);
    }
    if run.list != n.list || run.buffer != n.buffer || run.at != n.at {
        return Err(End::Place);
    }
    if !next.batch_open {
        return Err(End::Batch);
    }
    if run.records.checked_add(n.records).is_none_or(|r| r > MOST_RECORDS) {
        return Err(End::Records);
    }
    Ok(())
}

/// Whether an execution can begin a run: batched, its shaders store to no
/// buffer, not `check`.
pub(crate) fn starts(next: &Next) -> bool {
    next.batched && !next.stores && !next.check
}

/// The most records one merged host execution names.
pub(crate) const MOST_RECORDS: u32 = 1 << 20;

/// The run, extended by `next`'s records.
pub(crate) fn extend(run: &mut Shape, next: &Shape) {
    run.at += u64::from(next.stride) * u64::from(next.records);
    run.records += next.records;
}

/// Run lengths in calls, by bucket: 1, 2, 3-4, 5-8, 9-16, 17-32, 33-64,
/// 65 and more.
const BUCKETS: usize = 8;

pub(crate) fn bucket(calls: u32) -> usize {
    match calls {
        0 | 1 => 0,
        2 => 1,
        n => ((32 - (n - 1).leading_zeros()) as usize).min(BUCKETS - 1),
    }
}

/// Counters since the last frame line: executions that began a run or
/// joined one, ends by why, run lengths, and the time of the first call's
/// work for its draw (nanoseconds, calls) and of the calls that joined.
static STARTED: AtomicU64 = AtomicU64::new(0);
static JOINED: AtomicU64 = AtomicU64::new(0);
static ENDED: [AtomicU64; ENDS] = [const { AtomicU64::new(0) }; ENDS];
static LENGTHS: [AtomicU64; BUCKETS] = [const { AtomicU64::new(0) }; BUCKETS];
static FIRST_NS: AtomicU64 = AtomicU64::new(0);
static FIRST_CALLS: AtomicU64 = AtomicU64::new(0);
static JOIN_NS: AtomicU64 = AtomicU64::new(0);
/// Merged host executions recorded.
static RECORDED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn started() {
    STARTED.fetch_add(1, Ordering::Relaxed);
}
pub(crate) fn joined(ns: u64) {
    JOINED.fetch_add(1, Ordering::Relaxed);
    JOIN_NS.fetch_add(ns, Ordering::Relaxed);
}
pub(crate) fn first(ns: u64) {
    FIRST_NS.fetch_add(ns, Ordering::Relaxed);
    FIRST_CALLS.fetch_add(1, Ordering::Relaxed);
}
pub(crate) fn recorded() {
    RECORDED.fetch_add(1, Ordering::Relaxed);
}
pub(crate) fn ended(why: End, calls: u32) {
    ENDED[why as usize].fetch_add(1, Ordering::Relaxed);
    LENGTHS[bucket(calls)].fetch_add(1, Ordering::Relaxed);
}

/// Logs the counters per frame (over `frames`) and zeroes them.
pub(crate) fn log(frames: f64) {
    if !stats() {
        return;
    }
    let take = |a: &AtomicU64| a.swap(0, Ordering::Relaxed) as f64 / frames;
    let (started, joined) = (take(&STARTED), take(&JOINED));
    let ends: Vec<f64> = ENDED.iter().map(take).collect();
    let lengths: Vec<f64> = LENGTHS.iter().map(take).collect();
    let (first_ns, first_calls, join_ns) = (take(&FIRST_NS), take(&FIRST_CALLS), take(&JOIN_NS));
    let recorded = take(&RECORDED);
    let per_first = if first_calls > 0.0 { first_ns / first_calls } else { 0.0 };
    // What the calls that joined would have cost doing the first one's
    // work, less what joining cost them.
    let saved_ms = (joined * per_first - join_ns).max(0.0) / 1e6;
    let names = [
        "kind", "pipeline", "alone", "place", "batch", "stores", "check", "records", "constants", "views",
        "tables", "set pipeline", "state", "work", "barrier", "sync", "copy", "query", "close", "memory",
    ];
    let why: Vec<String> = names
        .iter()
        .zip(&ends)
        .filter(|(_, n)| **n >= 0.5)
        .map(|(name, n)| format!("{name} {n:.0}"))
        .collect();
    tracing::info!(
        "indirect runs per frame (VICTORY_EI_{}): {:.0} executions began a run, {:.0} joined one ({:.0} merged host \
         executions recorded); run lengths 1: {:.0}, 2: {:.0}, 3-4: {:.0}, 5-8: {:.0}, 9-16: {:.0}, 17-32: {:.0}, \
         33-64: {:.0}, 65+: {:.0}; ended by {}; first call's work {:.1} us, a joining call {:.1} us, ~{:.1} ms saved",
        if merge() { "MERGE" } else { "STATS" },
        started,
        joined,
        recorded,
        lengths[0],
        lengths[1],
        lengths[2],
        lengths[3],
        lengths[4],
        lengths[5],
        lengths[6],
        lengths[7],
        if why.is_empty() { "nothing".to_string() } else { why.join(", ") },
        per_first / 1e3,
        if joined > 0.0 { join_ns / joined / 1e3 } else { 0.0 },
        saved_ms,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> Shape {
        Shape { kind: 10, stride: 12, pipeline: 0x100, list: 1, buffer: 2, at: 0x60, records: 2 }
    }
    fn next() -> Next {
        Next {
            shape: Shape { at: 0x60, records: 3, ..run() },
            batched: true,
            batch_open: true,
            stores: false,
            check: false,
        }
    }

    #[test]
    fn a_following_execution_of_the_same_shape_joins() {
        assert_eq!(rule(&run(), &next()), Ok(()));
        let mut r = run();
        extend(&mut r, &next().shape);
        assert_eq!((r.at, r.records), (0x60 + 36, 5));
        // and the one after that, where the extended run ends
        let mut n = next();
        n.shape.at = r.at;
        assert_eq!(rule(&r, &n), Ok(()));
    }

    #[test]
    fn what_ends_a_run() {
        let with = |f: &dyn Fn(&mut Next)| {
            let mut n = next();
            f(&mut n);
            rule(&run(), &n)
        };
        assert_eq!(with(&|n| n.shape.kind = 0), Err(End::Kind));
        assert_eq!(with(&|n| n.shape.stride = 16), Err(End::Kind));
        assert_eq!(with(&|n| n.shape.pipeline = 0x200), Err(End::Pipeline));
        assert_eq!(with(&|n| n.batched = false), Err(End::Alone));
        assert_eq!(with(&|n| n.shape.at = 0x6c), Err(End::Place), "a gap");
        assert_eq!(with(&|n| n.shape.at = 0x54), Err(End::Place), "behind");
        assert_eq!(with(&|n| n.shape.buffer = 3), Err(End::Place), "a bigger buffer");
        assert_eq!(with(&|n| n.shape.list = 4), Err(End::Place), "another host list");
        assert_eq!(with(&|n| n.batch_open = false), Err(End::Batch));
        assert_eq!(with(&|n| n.stores = true), Err(End::Stores));
        assert_eq!(with(&|n| n.check = true), Err(End::Check));
        assert_eq!(with(&|n| n.shape.records = MOST_RECORDS), Err(End::Records));
    }

    #[test]
    fn what_begins_a_run() {
        assert!(starts(&next()));
        assert!(!starts(&Next { batched: false, ..next() }));
        assert!(!starts(&Next { stores: true, ..next() }));
        assert!(!starts(&Next { check: true, ..next() }));
    }

    #[test]
    fn run_lengths_by_bucket() {
        let b: Vec<usize> = [1, 2, 3, 4, 5, 8, 9, 16, 17, 32, 33, 64, 65, 4000].map(bucket).to_vec();
        assert_eq!(b, [0, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7]);
    }
}

/// Where the time of an indirect call goes (`VICTORY_EI_PHASES=1`, off by
/// default): the call is cut into phases by laps of the processor's
/// time-stamp counter, kept per thread and added up every 64 calls, and
/// logged per call with the frame line ([`phase_log`]). Only the calls of
/// `State::execute_indirect` are timed: a lap outside one does nothing.
pub(crate) fn phases() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_EI_PHASES").is_some_and(|v| v == "1"))
}

/// The phases of an indirect call, in the order they mostly come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Checks, pipeline and argument copy lookups, the host signature, the
    /// counters, up to the batch.
    Pre,
    /// The batch: its place in the batch buffer, a batch opened, the job.
    Slot,
    /// The argument and count copies brought up to date (deferred refresh).
    ArgRefresh,
    /// Bind before the tables: the host pipeline lookup, early textures,
    /// heaps, root signature, pipeline; per stage the spans.
    BindHead,
    /// Descriptor tables ([`Phase::TableHash`] to [`Phase::TableMake`] are
    /// its parts): which are made afresh, the title's own entries.
    Tables,
    /// A fresh table's key (its records hashed).
    TableHash,
    /// A table found in the list's memory of them (entries made readable).
    TableFound,
    /// A table made: dynamic slots, views, entries made readable, the
    /// title's own slots.
    TableMake,
    /// Title memory by address (`memory_ready`).
    Memory,
    /// Root constants (user data).
    RootConstants,
    /// Root constant and shader resource views.
    RootViews,
    /// Root unordered access views.
    RootUavs,
    /// The rest of the draw's preparation: vertex and index buffers,
    /// target and depth states.
    PrepareRest,
    /// Recording the execution (mesh scissor, the host call), what follows.
    Execute,
    /// An execution clamped alone (its clamp pass, windows), up to its bind.
    Alone,
}

pub(crate) const PHASES: usize = Phase::Alone as usize + 1;

#[cfg(target_arch = "x86_64")]
fn tsc() -> u64 {
    // SAFETY: every x86-64 processor has the time-stamp counter.
    unsafe { core::arch::x86_64::_rdtsc() }
}
#[cfg(not(target_arch = "x86_64"))]
fn tsc() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
}

thread_local! {
    /// Whether this thread times a call, the phase it is in, the counter
    /// at the phase's start.
    static CLOCK: std::cell::Cell<(bool, u8, u64)> = const { std::cell::Cell::new((false, 0, 0)) };
    /// Ticks by phase not yet added to [`PHASE_TICKS`], and calls.
    static PHASE_ACC: std::cell::RefCell<([u64; PHASES], u64)> = const { std::cell::RefCell::new(([0; PHASES], 0)) };
}

static PHASE_TICKS: [AtomicU64; PHASES] = [const { AtomicU64::new(0) }; PHASES];
static PHASE_CALLS: AtomicU64 = AtomicU64::new(0);
/// The counter and the clock at the first timed call, for ticks to time.
static PHASE_ORIGIN: std::sync::OnceLock<(u64, std::time::Instant)> = std::sync::OnceLock::new();

/// The time since the last lap goes to the phase the call was in; the call
/// is in `p` from here on.
#[inline]
pub(crate) fn lap(p: Phase) {
    // (`VICTORY_LIST_PROFILE=1`: the list method's phases too.)
    crate::listprof::lap(p as u8);
    if !phases() {
        return;
    }
    CLOCK.with(|c| {
        let (on, cur, last) = c.get();
        if !on {
            return;
        }
        let now = tsc();
        PHASE_ACC.with(|a| a.borrow_mut().0[usize::from(cur)] += now.wrapping_sub(last));
        c.set((true, p as u8, now));
    });
}

/// The timing of one indirect call, from [`Timed::start`] to its drop.
pub(crate) struct Timed(());

impl Timed {
    pub(crate) fn start() -> Option<Timed> {
        if !phases() {
            return None;
        }
        PHASE_ORIGIN.get_or_init(|| (tsc(), std::time::Instant::now()));
        CLOCK.with(|c| c.set((true, Phase::Pre as u8, tsc())));
        Some(Timed(()))
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        lap(Phase::Pre);
        CLOCK.with(|c| c.set((false, 0, 0)));
        PHASE_ACC.with(|a| {
            let a = &mut *a.borrow_mut();
            a.1 += 1;
            if a.1 < 64 {
                return;
            }
            PHASE_CALLS.fetch_add(std::mem::take(&mut a.1), Ordering::Relaxed);
            for (total, t) in PHASE_TICKS.iter().zip(a.0.iter_mut()) {
                total.fetch_add(std::mem::take(t), Ordering::Relaxed);
            }
        });
    }
}

/// Logs the phases' time per timed call and per frame (over `frames`),
/// and zeroes them.
pub(crate) fn phase_log(frames: f64) {
    if !phases() {
        return;
    }
    let Some(&(tsc0, t0)) = PHASE_ORIGIN.get() else {
        return;
    };
    let ns = t0.elapsed().as_nanos() as f64;
    if ns <= 0.0 {
        return;
    }
    let ns_per_tick = ns / tsc().wrapping_sub(tsc0).max(1) as f64;
    let calls = PHASE_CALLS.swap(0, Ordering::Relaxed) as f64;
    if calls == 0.0 {
        return;
    }
    let names = [
        "pre", "slot", "arg refresh", "bind head", "tables", "table hash", "table found", "table make", "memory",
        "root constants", "root views", "root uavs", "prepare rest", "execute", "alone",
    ];
    let us: Vec<f64> =
        PHASE_TICKS.iter().map(|t| t.swap(0, Ordering::Relaxed) as f64 * ns_per_tick / 1e3 / calls).collect();
    let total: f64 = us.iter().sum();
    let parts: Vec<String> = names.iter().zip(&us).map(|(n, u)| format!("{n} {u:.2}")).collect();
    tracing::info!(
        "indirect call phases (VICTORY_EI_PHASES=1): {:.0} calls timed per frame, {total:.2} us a call = {}; \
         ~{:.1} ms per frame (all recording threads)",
        calls / frames,
        parts.join(", "),
        total * calls / frames / 1e3,
    );
}
