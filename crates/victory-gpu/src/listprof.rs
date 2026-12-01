//! Where the title's list calls spend their time, by method
//! (`VICTORY_LIST_PROFILE=1`, off by default; diagnostics builds only).
//!
//! Every command-list entry point opens a [`Guard`]: the time-stamp
//! counter at its start and end gives the method's inclusive ticks, and
//! laps ([`lap`]) between them cut the call into phases (the wrapper's
//! lock and bookkeeping, and the phases `crate::eimerge` already names for
//! draws, dispatches and indirect executions: pipeline, tables, memory,
//! roots, the host call). A call made inside another (one entry point
//! calling another) is part of the outer one only.
//!
//! Each thread adds to its own counters (relaxed load and store, no
//! read-modify-write: one writer each); the frame line adds every
//! thread's counters up and logs what changed since the last line
//! ([`line`]). Off, an entry point costs one load of a cached flag.

use std::cell::Cell;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

macro_rules! methods {
    ($($v:ident $name:literal,)*) => {
        /// The list's entry points (by D3D12 name; console ones with X).
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub(crate) enum M { $($v,)* }
        const NAMES: &[&str] = &[$($name,)*];
    };
}

methods! {
    Close "Close",
    Reset "Reset",
    ResetX "ResetX",
    Draw "DrawInstanced",
    DrawIndexed "DrawIndexedInstanced",
    Dispatch "Dispatch",
    DispatchX "DispatchX",
    DispatchMesh "DispatchMesh",
    DispatchMeshX "DispatchMeshX",
    ExecuteIndirect "ExecuteIndirect",
    CopyBufferRegion "CopyBufferRegion",
    CopyTextureRegion "CopyTextureRegion",
    CopyTextureRegionX "CopyTextureRegionX",
    CopyResource "CopyResource",
    CopyResourceX "CopyResourceX",
    Resolve "ResolveSubresource",
    Topology "IASetPrimitiveTopology",
    Viewports "RSSetViewports",
    Scissors "RSSetScissorRects",
    BlendFactor "OMSetBlendFactor",
    StencilRef "OMSetStencilRef",
    DepthBounds "OMSetDepthBounds",
    SetPipeline "SetPipelineState",
    Barrier "ResourceBarrier",
    BarrierGroups "Barrier(groups)",
    BeginQuery "BeginQuery",
    EndQuery "EndQuery",
    ResolveQueries "ResolveQueryData",
    Heaps "SetDescriptorHeaps",
    ComputeSignature "SetComputeRootSignature",
    GraphicsSignature "SetGraphicsRootSignature",
    ComputeTable "SetComputeRootDescriptorTable",
    GraphicsTable "SetGraphicsRootDescriptorTable",
    ComputeConstant "SetComputeRoot32BitConstant",
    GraphicsConstant "SetGraphicsRoot32BitConstant",
    ComputeConstants "SetComputeRoot32BitConstants",
    GraphicsConstants "SetGraphicsRoot32BitConstants",
    ComputeCbv "SetComputeRootConstantBufferView",
    GraphicsCbv "SetGraphicsRootConstantBufferView",
    ComputeSrv "SetComputeRootShaderResourceView",
    GraphicsSrv "SetGraphicsRootShaderResourceView",
    ComputeUav "SetComputeRootUnorderedAccessView",
    GraphicsUav "SetGraphicsRootUnorderedAccessView",
    IndexBuffer "IASetIndexBuffer",
    VertexBuffers "IASetVertexBuffers",
    Targets "OMSetRenderTargets",
    ClearDsv "ClearDepthStencilView",
    ClearRtv "ClearRenderTargetView",
    CopyMemory "CopyMemoryX",
    Write32 "WriteValue32",
    Write64 "WriteValue64",
    Wait32 "WaitOnMemory32",
    Wait64 "WaitOnMemory64",
    DriverHint "DriverHintX",
    SyncTop "PipelineSyncTop",
    SyncBottom "PipelineSyncBottom",
    AllocateUpload "AllocateUploadX",
    DepthOrder "SetPixelShaderDepthOrder",
    ShadingRate "RSSetShadingRate",
    Unknown470 "Method0x470",
}

/// Entry points.
const METHODS: usize = NAMES.len();

/// Phases of a call: first those of `crate::eimerge::Phase` by number,
/// then ours ([`P`]).
const PHASE_NAMES: [&str; PHASES] = [
    "body",
    "ei-slot",
    "arg-refresh",
    "bind-head",
    "tables",
    "table-hash",
    "table-found",
    "table-make",
    "memory",
    "root-constants",
    "root-views",
    "root-uavs",
    "prepare-rest",
    "host-call",
    "ei-alone",
    "entry",
    "lock",
    "stats",
    "pipeline-lookup",
    "table-cache",
];
const PHASES: usize = 20;
const _: () = assert!(crate::eimerge::PHASES == P::Entry as usize);

/// Our phases, after `crate::eimerge`'s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum P {
    /// From the entry to the draw state's lock (arguments, counters).
    Entry = 15,
    /// The draw state's lock and the end of an open run of indirect
    /// executions (`crate::list::with_state_as`).
    Lock,
    /// After the body: our own statistics (`copystat::recorded`, the
    /// profile), up to the return.
    Stats,
    /// The host pipeline looked up for a draw or dispatch.
    Pipeline,
    /// A descriptor table looked up in, or made for, the tables kept
    /// across lists (`crate::tablecache`, `VICTORY_TABLE_CACHE=1`).
    TableCache,
}

/// Counters: calls by method, ticks by method, ticks by method and phase.
const SLOTS: usize = 2 * METHODS + METHODS * PHASES;

fn calls_at(m: usize) -> usize {
    m
}
fn ticks_at(m: usize) -> usize {
    METHODS + m
}
fn phase_at(m: usize, p: usize) -> usize {
    2 * METHODS + m * PHASES + p
}

/// One thread's counters, written by that thread only.
pub(crate) struct Slots(Box<[AtomicU64]>);

impl Slots {
    fn new() -> Self {
        Slots((0..SLOTS).map(|_| AtomicU64::new(0)).collect())
    }

    /// `v` added at `at` (the owning thread only: load and store).
    #[inline]
    fn add(&self, at: usize, v: u64) {
        let a = &self.0[at];
        a.store(a.load(Relaxed).wrapping_add(v), Relaxed);
    }
}

/// Every thread's counters, and their sum at the last line.
static ALL: Mutex<Vec<Arc<Slots>>> = Mutex::new(Vec::new());
static LAST: Mutex<Vec<u64>> = Mutex::new(Vec::new());

thread_local! {
    static MINE: Arc<Slots> = {
        let s = Arc::new(Slots::new());
        ALL.lock().unwrap_or_else(|e| e.into_inner()).push(s.clone());
        s
    };
    /// The call being timed: its method plus one (0: none), its phase, the
    /// counter at the phase's start.
    static CLOCK: Cell<(u8, u8, u64)> = const { Cell::new((0, 0, 0)) };
}

/// 0 off, 1 on, 2 not asked yet.
static ON: AtomicU8 = AtomicU8::new(2);
/// The clock and the counter when profiling began, for ticks to time.
static ORIGIN: OnceLock<(std::time::Instant, u64)> = OnceLock::new();

/// Whether `VICTORY_LIST_PROFILE=1` (and a diagnostics build).
#[inline]
pub(crate) fn on() -> bool {
    if !cfg!(feature = "diagnostics") {
        return false;
    }
    match ON.load(Relaxed) {
        0 => false,
        1 => true,
        _ => ask(),
    }
}

#[cold]
fn ask() -> bool {
    let on = std::env::var_os("VICTORY_LIST_PROFILE").is_some_and(|v| v == "1");
    if on {
        ORIGIN.get_or_init(|| (std::time::Instant::now(), crate::substats::tsc()));
    }
    ON.store(u8::from(on), Relaxed);
    on
}

/// An entry point's call being timed, till it is dropped.
pub(crate) struct Guard(Option<(u8, u64)>);

impl Guard {
    #[inline]
    pub(crate) fn start(m: M) -> Guard {
        if !on() {
            return Guard(None);
        }
        start(m)
    }
}

fn start(m: M) -> Guard {
    CLOCK.with(|c| {
        if c.get().0 != 0 {
            // Inside another entry point: part of it.
            return Guard(None);
        }
        let now = crate::substats::tsc();
        c.set((m as u8 + 1, P::Entry as u8, now));
        Guard(Some((m as u8, now)))
    })
}

impl Drop for Guard {
    #[inline]
    fn drop(&mut self) {
        if let Some((m, began)) = self.0 {
            end(m, began);
        }
    }
}

fn end(m: u8, began: u64) {
    let now = crate::substats::tsc();
    let (_, phase, last) = CLOCK.with(|c| c.replace((0, 0, 0)));
    let m = usize::from(m);
    MINE.with(|s| {
        s.add(phase_at(m, usize::from(phase)), now.wrapping_sub(last));
        s.add(calls_at(m), 1);
        s.add(ticks_at(m), now.wrapping_sub(began));
    });
}

/// The timed call (if any) is in phase `p` (an `eimerge::Phase` or a
/// [`P`] as a number) from here on; the time since the last lap goes to
/// the phase it was in.
#[inline]
pub(crate) fn lap(p: u8) {
    if on() {
        lap_on(p);
    }
}

/// [`lap`] with one of ours.
#[inline]
pub(crate) fn lap_ours(p: P) {
    lap(p as u8);
}

fn lap_on(p: u8) {
    CLOCK.with(|c| {
        let (m, phase, last) = c.get();
        if m == 0 || usize::from(p) >= PHASES {
            return;
        }
        let now = crate::substats::tsc();
        MINE.with(|s| s.add(phase_at(usize::from(m - 1), usize::from(phase)), now.wrapping_sub(last)));
        c.set((m, p, now));
    });
}

/// The sum of `all` threads' counters, and what changed since `last`
/// (which becomes the sum).
fn merge(all: &[Arc<Slots>], last: &mut Vec<u64>) -> Vec<u64> {
    let mut sum = vec![0u64; SLOTS];
    for s in all {
        for (t, a) in sum.iter_mut().zip(s.0.iter()) {
            *t = t.wrapping_add(a.load(Relaxed));
        }
    }
    last.resize(SLOTS, 0);
    let delta = sum.iter().zip(last.iter()).map(|(s, l)| s.wrapping_sub(*l)).collect();
    *last = sum;
    delta
}

/// The two lines for counters `d` (changes over `frames` frames), ticks
/// at `per_ms` a millisecond, against `recorded_ms` a frame of "list calls
/// by thread".
fn text(d: &[u64], frames: f64, per_ms: f64, recorded_ms: f64) -> (String, String) {
    let frames = frames.max(1.0);
    let ms = |t: u64| t as f64 / per_ms / frames;
    let mut by: Vec<usize> = (0..METHODS).filter(|&m| d[calls_at(m)] > 0).collect();
    by.sort_by(|&a, &b| d[ticks_at(b)].cmp(&d[ticks_at(a)]));
    let total_ticks: u64 = (0..METHODS).map(|m| d[ticks_at(m)]).sum();
    let total_calls: u64 = (0..METHODS).map(|m| d[calls_at(m)]).sum();
    let each = |ticks: u64, calls: u64| ticks as f64 / per_ms * 1e3 / calls.max(1) as f64;
    let methods: Vec<String> = by
        .iter()
        .take(25)
        .map(|&m| {
            let (n, t) = (d[calls_at(m)], d[ticks_at(m)]);
            format!("{} {:.0} calls {:.2} ms ({:.2} us each)", NAMES[m], n as f64 / frames, ms(t), each(t, n))
        })
        .collect();
    let total = ms(total_ticks);
    let share = if recorded_ms > 0.0 { format!("{:.0}%", total / recorded_ms * 100.0) } else { "-".to_owned() };
    let first = format!(
        "list methods per frame (VICTORY_LIST_PROFILE): total {:.0} calls {:.2} ms ({:.2} us each; {share} of \
         the {recorded_ms:.2} ms of list calls by thread); {}",
        total_calls as f64 / frames,
        total,
        each(total_ticks, total_calls),
        methods.join("; ")
    );
    let mut phases: Vec<(usize, usize)> =
        (0..METHODS).flat_map(|m| (0..PHASES).map(move |p| (m, p))).filter(|&(m, p)| d[phase_at(m, p)] > 0).collect();
    phases.sort_by(|a, b| d[phase_at(b.0, b.1)].cmp(&d[phase_at(a.0, a.1)]));
    let parts: Vec<String> = phases
        .iter()
        .take(25)
        .map(|&(m, p)| {
            let t = d[phase_at(m, p)];
            format!("{}/{} {:.2} ms ({:.2} us a call)", NAMES[m], PHASE_NAMES[p], ms(t), each(t, d[calls_at(m)]))
        })
        .collect();
    #[cfg(windows)]
    let cache = crate::tablecache::summary(frames, per_ms);
    #[cfg(not(windows))]
    let cache = String::new();
    let second = format!("list method phases per frame (VICTORY_LIST_PROFILE): {}{cache}", parts.join("; "));
    (first, second)
}

/// With the frame line: the methods' time over `frames` frames, against
/// `recorded_ns` of list calls by thread (nanoseconds, all threads).
/// Logged about every five seconds.
pub(crate) fn line(frames: f64, recorded_ns: u64) {
    static SINCE: Mutex<(Option<std::time::Instant>, f64, u64)> = Mutex::new((None, 0.0, 0));
    if !on() {
        return;
    }
    let mut since = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    since.1 += frames;
    since.2 += recorded_ns;
    let began = *since.0.get_or_insert_with(std::time::Instant::now);
    if began.elapsed().as_secs_f64() < 5.0 {
        return;
    }
    let (frames, recorded_ns) = (since.1, since.2);
    *since = (Some(std::time::Instant::now()), 0.0, 0);
    drop(since);
    let all: Vec<Arc<Slots>> = ALL.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let d = merge(&all, &mut LAST.lock().unwrap_or_else(|e| e.into_inner()));
    let Some(&(at, ticks)) = ORIGIN.get() else { return };
    let us = at.elapsed().as_secs_f64() * 1e6;
    let per_ms = (crate::substats::tsc().saturating_sub(ticks) as f64 / us.max(1.0)).max(1.0) * 1e3;
    let (first, second) = text(&d, frames, per_ms, recorded_ns as f64 / 1e6 / frames.max(1.0));
    tracing::info!("{first}");
    tracing::info!("{second}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_phases_line_up() {
        assert_eq!(NAMES.len(), M::Unknown470 as usize + 1);
        assert_eq!(PHASE_NAMES.len(), P::TableCache as usize + 1);
        assert!(METHODS < 255);
    }

    #[test]
    fn slots_add_and_merge_by_difference() {
        let a = Arc::new(Slots::new());
        let b = Arc::new(Slots::new());
        a.add(calls_at(M::Draw as usize), 2);
        a.add(ticks_at(M::Draw as usize), 300);
        b.add(calls_at(M::Draw as usize), 1);
        b.add(ticks_at(M::Draw as usize), 100);
        b.add(phase_at(M::Draw as usize, P::Lock as usize), 40);
        let all = [a.clone(), b.clone()];
        let mut last = Vec::new();
        let d = merge(&all, &mut last);
        assert_eq!(d[calls_at(M::Draw as usize)], 3);
        assert_eq!(d[ticks_at(M::Draw as usize)], 400);
        assert_eq!(d[phase_at(M::Draw as usize, P::Lock as usize)], 40);
        // Only what changed since the last merge.
        a.add(calls_at(M::Draw as usize), 5);
        let d = merge(&all, &mut last);
        assert_eq!(d[calls_at(M::Draw as usize)], 5);
        assert_eq!(d[ticks_at(M::Draw as usize)], 0);
        assert_eq!(merge(&all, &mut last).iter().sum::<u64>(), 0);
    }

    #[test]
    fn a_guard_times_its_call_and_phases_on_this_thread() {
        // As if asked: the flag and the origin set.
        ORIGIN.get_or_init(|| (std::time::Instant::now(), crate::substats::tsc()));
        ON.store(1, Relaxed);
        let before = MINE.with(|s| s.0[calls_at(M::GraphicsTable as usize)].load(Relaxed));
        {
            let _g = Guard::start(M::GraphicsTable);
            lap_ours(P::Lock);
            // A call inside the first is part of it.
            let inner = Guard::start(M::Draw);
            assert!(inner.0.is_none());
            drop(inner);
            lap(0);
            lap_ours(P::Stats);
        }
        lap_ours(P::Lock); // outside a call: nothing
        MINE.with(|s| {
            let m = M::GraphicsTable as usize;
            assert_eq!(s.0[calls_at(m)].load(Relaxed), before + 1);
            let phases: u64 = (0..PHASES).map(|p| s.0[phase_at(m, p)].load(Relaxed)).sum();
            assert!(phases <= s.0[ticks_at(m)].load(Relaxed));
        });
        assert_eq!(CLOCK.with(|c| c.get().0), 0);
    }

    #[test]
    fn the_line_sorts_by_time_and_shares_the_total() {
        let mut d = vec![0u64; SLOTS];
        d[calls_at(M::Draw as usize)] = 200;
        d[ticks_at(M::Draw as usize)] = 2_000_000;
        d[calls_at(M::GraphicsTable as usize)] = 1000;
        d[ticks_at(M::GraphicsTable as usize)] = 6_000_000;
        d[phase_at(M::GraphicsTable as usize, P::Lock as usize)] = 3_000_000;
        // 1e6 ticks a millisecond, two frames.
        let (first, second) = text(&d, 2.0, 1e6, 8.0);
        assert!(first.contains("total 600 calls 4.00 ms"), "{first}");
        assert!(first.contains("50% of"), "{first}");
        let table = first.find("SetGraphicsRootDescriptorTable 500 calls 3.00 ms (6.00 us each)").unwrap();
        let draw = first.find("DrawInstanced 100 calls 1.00 ms (10.00 us each)").unwrap();
        assert!(table < draw);
        assert!(second.contains("SetGraphicsRootDescriptorTable/lock 1.50 ms (3.00 us a call)"), "{second}");
    }
}
