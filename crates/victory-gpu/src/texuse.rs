//! Texture-use feedback (`VICTORY_TEXTURE_USE`; off by default): shaders
//! say which view-heap slots they sample.
//!
//! The title's shaders pick textures from the view heap by an index they
//! compute, so the layer does not know which of the slots the title wrote
//! are sampled: it uploaded every texture the title registered (916,000
//! slots written and 76,500 textures uploaded, 32 GB, in five minutes, for
//! some 3 GB that fit). With the switch on, the translator
//! (`victory_shader::emit::set_texture_use`) makes every shader that picks
//! a texture by index store, at dword `index` of a raw unordered view at a
//! fixed view-heap slot (`texture_use_slot`, the one before the null
//! slot), the stamp it reads from the last dword of that view
//! (`texture_use_stamp`). Here:
//!
//! - the buffer is made (card memory, zeros) and its view written into
//!   every host view heap ([`buffer`], `descriptor::host::HostHeap::new`);
//! - each present writes the next stamp into it on the direct queue, in
//!   order with the title's lists ([`stamp_present`]);
//! - the texture pass of each frame ([`pass`]) brings a copy of it down
//!   through the copy queue (`crate::queue2`'s down lane; it is only
//!   read there) into one of a few read-back buffers, and takes the
//!   copies that have landed: for every slot, the stamp of the last frame
//!   a shader sampled it ([`last_stamp`]). Nothing is cleared: a copy
//!   that runs while shaders write only finds some marks a frame late.
//! - every five seconds a line, "texture use:", says how many slots were
//!   sampled in a frame and in the last five seconds, what of those has
//!   its texture on the card, waits or was held back for lack of room,
//!   and how many host copies alive were not sampled for 5 and 30 s.
//!
//! `VICTORY_TEXTURE_USE=observe`: marks and the line only. `=1`: the queue
//! of textures picked by index also serves what is sampled first
//! (`descriptor::host::TextureQueue`), and the eviction by age lets go
//! first what was not sampled the longest.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

/// What the switch asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    /// Marks, read-backs and the line; nothing else changes.
    Observe,
    /// Also the order of uploads and evictions.
    On,
}

/// `VICTORY_TEXTURE_USE`: `observe`, or `1`/`on`; anything else off.
pub(crate) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| parse_mode(std::env::var("VICTORY_TEXTURE_USE").ok().as_deref()))
}

/// [`mode`]'s parse; pure, for testing.
fn parse_mode(value: Option<&str>) -> Mode {
    match value.map(str::trim) {
        Some("observe" | "2") => Mode::Observe,
        Some("1" | "on") => Mode::On,
        _ => Mode::Off,
    }
}

/// In pixel shaders, 1 lane in this many marks (and the wave's first):
/// `VICTORY_TEXTURE_USE_EVERY` (1 unless set; a power of two, 32 and more
/// the first active lane alone). Part of the translation.
pub(crate) fn every() -> u32 {
    std::env::var("VICTORY_TEXTURE_USE_EVERY").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(1)
}

/// Whether shaders mark (observe or on).
pub(crate) fn marks() -> bool {
    mode() != Mode::Off
}

/// Whether the queue and the eviction act on the marks.
pub(crate) fn acts() -> bool {
    mode() == Mode::On
}

/// Read-back buffers: a copy may be in the air for a frame or two.
const BACKS: usize = 3;

struct Back {
    buffer: ID3D12Resource,
    data: *const u32,
    /// The down lane's job that fills it (0: free).
    job: u64,
}

struct Feedback {
    buffer: ID3D12Resource,
    gpu: u64,
    /// Dwords of the buffer: every slot, then the stamp.
    dwords: u32,
    backs: Vec<Back>,
    /// Stamps and when each was written (`crate::host::now_ms`), the last
    /// minute or so.
    stamps: std::collections::VecDeque<(u32, u64)>,
    /// The frame of the last copy sent.
    sent_frame: u64,
}

// SAFETY: the mappings are of read-back buffers the struct owns; touched
// under the mutex only.
unsafe impl Send for Feedback {}

static FEEDBACK: Mutex<Option<Feedback>> = Mutex::new(None);
/// Made (or not) once.
static MADE: OnceLock<Option<(ID3D12Resource, u32)>> = OnceLock::new();
/// For every slot, the stamp of the last frame it was sampled in, as the
/// newest copy that landed says (0: never).
static LAST: OnceLock<Box<[AtomicU32]>> = OnceLock::new();
/// For every host slot past the title's that a draw made afresh from a
/// table of title slots: that title slot, plus one (0: none). A shader
/// reading the table marks the dynamic slot; the mark is the title slot's
/// too ([`take`]).
static TABLED: OnceLock<Box<[AtomicU32]>> = OnceLock::new();

/// Host slot `index` (a dynamic one) was made from title slot `title`.
pub(crate) fn note_tabled(index: u32, title: u32) {
    if let Some(cell) = TABLED.get().and_then(|t| t.get(index as usize)) {
        cell.store(title.wrapping_add(1), Ordering::Relaxed);
    }
}

/// The stamp written at the last present; the stamp in the newest copy
/// that landed (the frame that was marking when it was taken).
static STAMP: AtomicU32 = AtomicU32::new(0);
static NEWEST: AtomicU32 = AtomicU32::new(0);

/// Counts since the last line: copies sent, landed, slots found newly
/// sampled, microseconds of taking the copies, copies not sent for want of
/// the copy queue.
static STATS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

fn lock() -> std::sync::MutexGuard<'static, Option<Feedback>> {
    FEEDBACK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The buffer the marks go to and its dwords, made the first time it is
/// asked for with the switch on and a view heap limit known (after
/// `descriptor::host::probe_view_limit`).
pub(crate) fn buffer() -> Option<(ID3D12Resource, u32)> {
    if !victory_shader::emit::texture_use() {
        return None;
    }
    MADE.get_or_init(|| {
        let host = crate::host::host()?;
        let dwords = victory_shader::emit::texture_use_stamp() + 1;
        let bytes = u64::from(dwords) * 4;
        let buffer = host.uav_buffer(bytes)?;
        crate::host::name(&buffer, || "texture-use marks".to_owned());
        let mut backs = Vec::new();
        for _ in 0..BACKS {
            let back = host.read_back_buffer(bytes)?;
            let mut data = std::ptr::null_mut();
            // SAFETY: a read-back buffer of ours, mapped for as long as it lives.
            unsafe { back.Map(0, None, Some(&mut data)) }.ok()?;
            backs.push(Back { buffer: back, data: data.cast::<u32>().cast_const(), job: 0 });
        }
        // SAFETY: a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        let _ = LAST.set((0..dwords).map(|_| AtomicU32::new(0)).collect());
        let _ = TABLED.set((0..dwords).map(|_| AtomicU32::new(0)).collect());
        *lock() = Some(Feedback {
            buffer: buffer.clone(),
            gpu,
            dwords,
            backs,
            stamps: Default::default(),
            sent_frame: u64::MAX,
        });
        tracing::info!(
            slot = victory_shader::emit::texture_use_slot(),
            mb = bytes >> 20,
            mode = ?mode(),
            "texture use: shaders mark the view-heap slots they sample (VICTORY_TEXTURE_USE)"
        );
        Some((buffer, dwords))
    })
    .clone()
}

/// Writes the view of the marks' buffer at `at` (a slot of a host view
/// heap).
pub(crate) fn write_view(at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    let (Some(host), Some((buffer, dwords))) = (crate::host::host(), buffer()) else {
        return;
    };
    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: 0,
                NumElements: dwords,
                StructureByteStride: 0,
                CounterOffsetInBytes: 0,
                Flags: D3D12_BUFFER_UAV_FLAG_RAW,
            },
        },
    };
    // SAFETY: a live buffer and a slot of a live heap of ours.
    unsafe { host.device.CreateUnorderedAccessView(&buffer, None, Some(&desc), at) };
}

/// At a present, in its list on the direct queue: the next stamp, which
/// the shaders of the frames after it store.
pub(crate) fn stamp_present(list: &ID3D12GraphicsCommandList) {
    if !marks() {
        return;
    }
    let mut guard = lock();
    let Some(f) = guard.as_mut() else { return };
    let Ok(list2) = list.cast::<ID3D12GraphicsCommandList2>() else {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("texture use: no WriteBufferImmediate; the stamp stays"));
        return;
    };
    let stamp = STAMP.fetch_add(1, Ordering::Relaxed) + 1;
    let param = D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
        Dest: f.gpu + u64::from(f.dwords - 1) * 4,
        Value: stamp,
    };
    // SAFETY: an open list; the address is inside the live buffer.
    unsafe { list2.WriteBufferImmediate(1, &param, None) };
    let now = crate::host::now_ms();
    f.stamps.push_back((stamp, now));
    while f.stamps.front().is_some_and(|&(_, at)| now.saturating_sub(at) > 120_000) {
        f.stamps.pop_front();
    }
}

/// The stamp of the last frame slot `index` was sampled in (0: never, or
/// not known yet).
pub(crate) fn last_stamp(index: u32) -> u32 {
    LAST.get().and_then(|l| l.get(index as usize)).map_or(0, |v| v.load(Ordering::Relaxed))
}

/// The stamp in the newest copy that landed: the frame that was marking.
pub(crate) fn newest() -> u32 {
    NEWEST.load(Ordering::Relaxed)
}

/// The oldest stamp of the frames that began within the last `ms`
/// milliseconds (the newest stamp if none did).
pub(crate) fn stamp_since(ms: u64) -> u32 {
    let guard = lock();
    let Some(f) = guard.as_ref() else { return u32::MAX };
    let now = crate::host::now_ms();
    f.stamps
        .iter()
        .find(|&&(_, at)| now.saturating_sub(at) <= ms)
        .map_or(STAMP.load(Ordering::Relaxed), |&(s, _)| s)
}

/// Whether slot `index` was sampled in the frames of about the last `ms`
/// milliseconds.
#[allow(dead_code)] // (T2)
pub(crate) fn sampled_within(index: u32, since: u32) -> bool {
    let s = last_stamp(index);
    s != 0 && s >= since
}

/// Once a frame (the texture pass): takes the copies that have landed and
/// sends the next one down the copy queue. Returns the slots found newly
/// sampled since the copy before (for the eviction's ages).
pub(crate) fn take(frame: u64) -> Vec<u32> {
    let mut fresh = Vec::new();
    if !marks() {
        return fresh;
    }
    let mut guard = lock();
    let Some(f) = guard.as_mut() else { return fresh };
    let began = std::time::Instant::now();
    let Some(second) = crate::queue2::second() else {
        STATS[4].fetch_add(1, Ordering::Relaxed);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("texture use: no copy queue (VICTORY_QUEUE2=1): the marks are not read back"));
        return fresh;
    };
    let Some(last) = LAST.get() else { return fresh };
    // The newest landed copy (by its job) first; older landed ones are
    // just freed.
    let mut landed: Vec<usize> = (0..f.backs.len()).filter(|&i| f.backs[i].job != 0 && second.down.done(f.backs[i].job)).collect();
    landed.sort_by_key(|&i| std::cmp::Reverse(f.backs[i].job));
    if let Some(&i) = landed.first() {
        let n = f.dwords as usize;
        // SAFETY: the read-back's mapping holds `dwords` dwords; the copy into it has run.
        let data = unsafe { std::slice::from_raw_parts(f.backs[i].data, n) };
        let stamp_now = data[n - 1];
        for (index, (&v, cell)) in data[..n - 1].iter().zip(last.iter()).enumerate() {
            if v != 0 && v > cell.load(Ordering::Relaxed) {
                cell.store(v, Ordering::Relaxed);
                fresh.push(index as u32);
            }
        }
        // A dynamic slot's mark is the title slot's it was made from.
        if let Some(tabled) = TABLED.get() {
            let mut also = Vec::new();
            for &index in &fresh {
                let title = tabled[index as usize].load(Ordering::Relaxed);
                if title == 0 {
                    continue;
                }
                let title = title - 1;
                let v = last[index as usize].load(Ordering::Relaxed);
                if let Some(cell) = last.get(title as usize)
                    && v > cell.load(Ordering::Relaxed)
                {
                    cell.store(v, Ordering::Relaxed);
                    also.push(title);
                }
            }
            fresh.extend(also);
        }
        NEWEST.fetch_max(stamp_now, Ordering::Relaxed);
        STATS[1].fetch_add(1, Ordering::Relaxed);
        STATS[2].fetch_add(fresh.len() as u64, Ordering::Relaxed);
        // Uploads sampled for the first time since.
        let now = crate::host::now_ms();
        let mut up = UPLOADED_AT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(up) = up.as_mut().filter(|m| !m.is_empty()) {
            let mut lat = TO_SAMPLED.lock().unwrap_or_else(|e| e.into_inner());
            for index in &fresh {
                if let Some(at) = up.remove(index) {
                    lat.push(now.saturating_sub(at).min(u64::from(u32::MAX)) as u32);
                    AFTER[0].fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        drop(up);
        // What counts as lately for the pass's uploads.
        let newest = NEWEST.load(Ordering::Relaxed);
        let since = f.stamps.iter().find(|&&(_, at)| now.saturating_sub(at) <= recent_ms()).map_or(newest, |&(s, _)| s);
        RECENT.store(since.min(newest.saturating_sub(2)).max(1), Ordering::Relaxed);
    }
    for i in landed {
        f.backs[i].job = 0;
    }
    // One copy a frame.
    if f.sent_frame != frame
        && let Some(i) = f.backs.iter().position(|b| b.job == 0)
    {
        let bytes = u64::from(f.dwords) * 4;
        let sent = (|| -> windows::core::Result<u64> {
            let list = second.down.list()?;
            // SAFETY: an open copy list; live buffers of that size (the
            // marks' buffer is only read here).
            unsafe { list.1.CopyBufferRegion(&f.backs[i].buffer, 0, &f.buffer, 0, bytes) };
            second.down.send(list, &[], bytes)
        })();
        match sent {
            Ok(job) => {
                f.backs[i].job = job;
                f.sent_frame = frame;
                STATS[0].fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| tracing::warn!(error = %e, "texture use: the marks' copy was not sent"));
            }
        }
    }
    STATS[3].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
    fresh
}

/// What counts as sampled "lately" for the queue's order and budgets:
/// `VICTORY_TEXTURE_USE_RECENT_MS` (3000 unless set).
fn recent_ms() -> u64 {
    static MS: OnceLock<u64> = OnceLock::new();
    *MS.get_or_init(|| std::env::var("VICTORY_TEXTURE_USE_RECENT_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(3000))
}

/// The oldest stamp that counts as sampled lately ([`recent_ms`]): at
/// least two frames back from the newest copy, so a slow frame does not
/// leave everything out.
pub(crate) fn recent_since() -> u32 {
    stamp_since(recent_ms()).min(newest().saturating_sub(2)).max(1)
}

/// Bytes a frame may upload of slots not sampled lately, and only with
/// room on the card (`VICTORY_TEXTURE_USE_IDLE_MB`, 4 unless set).
///
/// With `VICTORY_TEXTURE_QUEUE_FAST=1`: doubled at each pass while due
/// slots of the queue have a null host slot (what shows black now:
/// [`queue_null_due`]) and the card has room, halved at each pass
/// without; at most `VICTORY_TEXTURE_QUEUE_FAST_MB` (64 unless set), and
/// at most what the texture work's rate so far uploads in
/// `VICTORY_TEXTURE_QUEUE_FAST_MS` (8 unless set) on the thread that runs
/// the pass. Called once a pass.
#[allow(dead_code)] // (T2)
pub(crate) fn idle_budget() -> u64 {
    let base = idle_base();
    if !queue_fast() {
        return base;
    }
    let (most_mb, most_ms) = fast_limits();
    let grow = NULL_DUE.load(Ordering::Relaxed) > 0 && crate::resource::room();
    let level = FAST_LEVEL.load(Ordering::Relaxed);
    let level = if grow { (level + 1).min(16) } else { level.saturating_sub(1) };
    FAST_LEVEL.store(level, Ordering::Relaxed);
    // Bytes the texture work made per millisecond since the frame-rate
    // line (microseconds and bytes of `PREPARING`); none known: no bound
    // but the megabytes.
    let us = crate::host::PREPARING[2].load(Ordering::Relaxed);
    let bytes = crate::host::PREPARING[3].load(Ordering::Relaxed);
    let by_time = if us >= 1000 && bytes > 0 { bytes.saturating_mul(1000) / us * most_ms } else { u64::MAX };
    let budget = base.saturating_mul(1u64 << level).min(most_mb << 20).min(by_time).max(base);
    BUDGET_NOW.store(budget, Ordering::Relaxed);
    budget
}

/// The plain budget of [`idle_budget`].
fn idle_base() -> u64 {
    static MB: OnceLock<u64> = OnceLock::new();
    *MB.get_or_init(|| std::env::var("VICTORY_TEXTURE_USE_IDLE_MB").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(4)) << 20
}

/// `VICTORY_TEXTURE_QUEUE_FAST=1` (off by default): the queue serves the
/// slots whose host slot is null first after those sampled lately, and
/// the budget of the unsampled grows while such slots are due
/// ([`idle_budget`]).
pub(crate) fn queue_fast() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_TEXTURE_QUEUE_FAST").is_some_and(|v| v == "1"))
}

/// `VICTORY_TEXTURE_QUEUE_FAST_MB` and `_MS`: the most [`idle_budget`]
/// grows to.
fn fast_limits() -> (u64, u64) {
    static LIMITS: OnceLock<(u64, u64)> = OnceLock::new();
    *LIMITS.get_or_init(|| {
        let num = |name: &str, or: u64| std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(or);
        (num("VICTORY_TEXTURE_QUEUE_FAST_MB", 64).max(1), num("VICTORY_TEXTURE_QUEUE_FAST_MS", 8).max(1))
    })
}

/// Due slots with a null host slot at the last pass ([`queue_fast`]).
static NULL_DUE: AtomicU64 = AtomicU64::new(0);
/// Doublings of [`idle_budget`] now.
static FAST_LEVEL: AtomicU32 = AtomicU32::new(0);
/// [`idle_budget`] at the last pass (with [`queue_fast`]).
static BUDGET_NOW: AtomicU64 = AtomicU64::new(0);

/// The pass found `n` due slots of the queue with a null host slot.
pub(crate) fn queue_null_due(n: u64) {
    NULL_DUE.store(n, Ordering::Relaxed);
}

/// See [`queue_null_due`].
#[allow(dead_code)]
pub(crate) fn null_due() -> u64 {
    NULL_DUE.load(Ordering::Relaxed)
}

/// The budget of the unsampled at the last pass, for the log.
#[allow(dead_code)]
pub(crate) fn idle_budget_now() -> u64 {
    if queue_fast() { BUDGET_NOW.load(Ordering::Relaxed) } else { idle_base() }
}

/// Counts since the start (not reset by the line): uploads of slots
/// sampled lately and their bytes, of others and their bytes.
static UPLOADS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// The queue's sampled slots due at the last pass, and the most since the
/// line before.
static WANTED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The queue's sampled slots due at the last pass.
pub(crate) fn wanted_now() -> u64 {
    WANTED[0].load(Ordering::Relaxed)
}

/// The pass found `n` slots sampled lately waiting in the queue.
pub(crate) fn queue_wanted(n: u64) {
    WANTED[0].store(n, Ordering::Relaxed);
    WANTED[1].fetch_max(n, Ordering::Relaxed);
}

/// When slots in the queue were first seen sampled (`crate::host::now_ms`),
/// until their texture is uploaded: the latency from first sampled to
/// shown. And the latencies (ms) since the line before.
static FIRST_SEEN: Mutex<Option<std::collections::HashMap<u32, u64>>> = Mutex::new(None);
static LATENCIES: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Slots of the queue (waiting or held) seen sampled at `now`.
pub(crate) fn seen_waiting(slots: impl Iterator<Item = u32>, now: u64) {
    let mut seen = FIRST_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(Default::default);
    for index in slots {
        seen.entry(index).or_insert(now);
    }
}

/// [`recent_since`] as the last [`take`] worked it out (for the pass's
/// uploads, which must not take the lock per slot).
static RECENT: AtomicU32 = AtomicU32::new(u32::MAX);

/// Slots uploaded by the pass not seen sampled since, with when
/// (`crate::host::now_ms`); the latencies (ms) from upload to the first
/// sampling since the line before; since the start: uploads seen sampled
/// afterwards, and not within a minute.
static UPLOADED_AT: Mutex<Option<std::collections::HashMap<u32, u64>>> = Mutex::new(None);
static TO_SAMPLED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static AFTER: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Slot `index`'s texture was uploaded by the pass (`bytes`): counted by
/// whether it was sampled lately, and watched for its first sampling.
pub(crate) fn uploaded(index: u32, bytes: u64) {
    if !marks() {
        return;
    }
    let s = last_stamp(index);
    let sampled = s != 0 && s >= RECENT.load(Ordering::Relaxed);
    UPLOADED_AT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(index, crate::host::now_ms());
    let k = if sampled { 0 } else { 2 };
    UPLOADS[k].fetch_add(1, Ordering::Relaxed);
    UPLOADS[k + 1].fetch_add(bytes, Ordering::Relaxed);
    let first = FIRST_SEEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.remove(&index));
    if let Some(at) = first {
        let ms = crate::host::now_ms().saturating_sub(at).min(u64::from(u32::MAX)) as u32;
        LATENCIES.lock().unwrap_or_else(|e| e.into_inner()).push(ms);
    }
}

/// Microseconds of the frame's upkeep of the marks besides [`take`]
/// (noting the textures of the slots newly sampled), for the line.
pub(crate) fn upkeep_us(us: u64) {
    STATS[3].fetch_add(us, Ordering::Relaxed);
}

/// What the line says of the slots sampled in a window: by where their
/// texture is.
#[derive(Default, Debug, Clone, Copy)]
pub(crate) struct Census {
    /// Sampled in the newest frame (about: that frame and the one marking
    /// when the copy was taken).
    pub(crate) frame: u64,
    /// Sampled in the last five seconds; of them
    pub(crate) window: u64,
    /// with a host copy of their texture alive,
    pub(crate) on_card: u64,
    /// waiting in the queue (not held),
    pub(crate) waiting: u64,
    /// held back for lack of room,
    pub(crate) held: u64,
    /// with a texture that has no host copy and is not in the queue,
    pub(crate) without: u64,
    /// not a texture the title fills (render targets, buffers, null).
    pub(crate) other: u64,
    /// past the title's slots (tables made afresh per draw, ours).
    pub(crate) dynamic: u64,
}

/// Every five seconds (`due`): the slots sampled in the newest frame and
/// in the last five seconds, each as `classify` places it (0 on the card,
/// 1 waiting, 2 held, 3 without a copy, 4 other), and the line. Returns
/// the census if it ran.
pub(crate) fn census(classify: impl FnOnce(&[u32]) -> Vec<u8>, alive: impl FnOnce(u64) -> [u64; 4]) -> Option<Census> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if !marks() {
        return None;
    }
    let now = crate::host::now_ms();
    let next = NEXT.load(Ordering::Relaxed);
    if now < next || NEXT.compare_exchange(next, now + 5000, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return None;
    }
    if next == 0 {
        return None;
    }
    let last = LAST.get()?;
    let began = std::time::Instant::now();
    let newest = newest();
    let since = stamp_since(5000);
    let mut c = Census::default();
    let mut window = Vec::new();
    // (The last dword is the stamp.)
    for (index, cell) in last.iter().enumerate().take(last.len().saturating_sub(1)) {
        let v = cell.load(Ordering::Relaxed);
        if v == 0 || v < since.min(newest.saturating_sub(1)) {
            continue;
        }
        c.window += 1;
        c.frame += u64::from(v + 1 >= newest);
        window.push(index as u32);
    }
    for state in classify(&window) {
        match state {
            0 => c.on_card += 1,
            1 => c.waiting += 1,
            2 => c.held += 1,
            3 => c.without += 1,
            5 => c.dynamic += 1,
            _ => c.other += 1,
        }
    }
    let [copies, idle5, idle30, never] = alive(now);
    let take = |a: &AtomicU64| a.swap(0, Ordering::Relaxed);
    let (sent, landed, fresh, us, no_queue) = (take(&STATS[0]), take(&STATS[1]), take(&STATS[2]), take(&STATS[3]), take(&STATS[4]));
    let [shaders, marked, early, late] = victory_shader::emit::texture_use_counts();
    let up = UPLOADS.each_ref().map(|a| a.load(Ordering::Relaxed));
    let (wanted_now, wanted_most) = (WANTED[0].load(Ordering::Relaxed), WANTED[1].swap(0, Ordering::Relaxed));
    let mut lat = std::mem::take(&mut *LATENCIES.lock().unwrap_or_else(|e| e.into_inner()));
    lat.sort_unstable();
    let pct = |p: usize| lat.get(lat.len().saturating_sub(1) * p / 100).copied().unwrap_or(0);
    let waiting_seen = {
        let mut seen = FIRST_SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let seen = seen.get_or_insert_with(Default::default);
        // (Ones that left the queue some other way.)
        seen.retain(|_, at| now.saturating_sub(*at) < 120_000);
        seen.len()
    };
    // Uploads not sampled within a minute leave the watch, counted.
    let (watched, mut to) = {
        let mut up = UPLOADED_AT.lock().unwrap_or_else(|e| e.into_inner());
        let up = up.get_or_insert_with(Default::default);
        let before = up.len();
        up.retain(|_, at| now.saturating_sub(*at) < 60_000);
        AFTER[1].fetch_add((before - up.len()) as u64, Ordering::Relaxed);
        (up.len(), std::mem::take(&mut *TO_SAMPLED.lock().unwrap_or_else(|e| e.into_inner())))
    };
    to.sort_unstable();
    let tpct = |p: usize| to.get(to.len().saturating_sub(1) * p / 100).copied().unwrap_or(0);
    tracing::info!(
        "texture use, after upload: since the start {} uploads sampled afterwards, {} not within 60 s, {watched} uploaded under 60 s ago not sampled yet; upload to first sampled: {} in 5 s, p50 {} ms, p90 {} ms",
        AFTER[0].load(Ordering::Relaxed),
        AFTER[1].load(Ordering::Relaxed),
        to.len(),
        tpct(50),
        tpct(90),
    );
    tracing::info!(
        "texture use, uploads: sampled lately {} ({} MB), others {} ({} MB) since the start; sampled slots due in the queue {wanted_now} (most {wanted_most}); first sampled to uploaded: {} in 5 s, p50 {} ms, p90 {} ms, max {} ms; {waiting_seen} seen sampled still waiting",
        up[0],
        up[1] >> 20,
        up[2],
        up[3] >> 20,
        lat.len(),
        pct(50),
        pct(90),
        lat.last().copied().unwrap_or(0),
    );
    tracing::info!(
        "texture use: {} slots sampled in the newest frame, {} in the last 5 s (stamp {newest}, from {since}); of those: {} with their texture on the card, {} waiting, {} held for lack of room, {} with no copy and not queued, {} not a texture the title fills ({} of them past the title's slots); host copies alive {copies}: not sampled for >5 s {idle5}, >30 s {idle30} (never {never}); read-backs sent {sent}, landed {landed}, slots newly sampled {fresh}, {:.1} ms taking them, {no_queue} without a copy queue; this census {} ms; translated with marks: {shaders} shaders, {marked} marks, pixel shaders with early depth {early}, without {late}",
        c.frame,
        c.window,
        c.on_card,
        c.waiting,
        c.held,
        c.without,
        c.other + c.dynamic,
        c.dynamic,
        us as f64 / 1000.0,
        began.elapsed().as_millis(),
    );
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_observe_and_on_and_nothing_else() {
        assert_eq!(parse_mode(None), Mode::Off);
        assert_eq!(parse_mode(Some("0")), Mode::Off);
        assert_eq!(parse_mode(Some("observe")), Mode::Observe);
        assert_eq!(parse_mode(Some(" 1 ")), Mode::On);
        assert_eq!(parse_mode(Some("on")), Mode::On);
        assert_eq!(parse_mode(Some("yes")), Mode::Off);
    }
}
