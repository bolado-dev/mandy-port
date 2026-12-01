//! Descriptor tables with constant views kept across lists and frames
//! (`VICTORY_TABLE_CACHE=1`, off by default).
//!
//! A table holding a constant buffer view is made afresh in every list
//! that reads it (`State::tables`): dynamic slots taken from the list's
//! ring, its views made again, its constant data copied to the list's
//! scratch at submission. The world makes ~20,000 such tables a frame,
//! largely the same ones every frame (TableMake 78 ms a frame over the
//! five recording threads on the profile of 2026-11-30).
//!
//! Here such a table is made once in dynamic slots taken for as long as
//! it is kept (not the list's), with its constant views viewing upload
//! memory of its own, 256-byte aligned. A list that binds it again, in
//! any frame, finds it by the same key as the list's own memory of tables
//! (heap, table, slot count, a hash of the records) and reuses it if it
//! still holds: the same title records, and the host mirror's slots of the
//! range at the same generations (`HostHeap::slot_gen`: a slot made again,
//! because its record or the host resource it views changed, counts up),
//! the texture views the same as the title's records name now. The
//! constant data goes on being copied at each list's submission into the
//! table's own memory (one fill per constant view, as before, without the
//! slots, the views and the scratch): the title writes constants between
//! frames. With `VICTORY_CBV_RAW=1` the constant views are raw views of
//! the host copies of title memory instead, refreshed at submission, and
//! the copy found must be the same one.
//!
//! Only tables whose other views are textures (or nothing) are kept: a
//! buffer view's slot shows a host copy that may be made again elsewhere.
//!
//! Lists hold the tables they used until their submission ran (as their
//! own dynamic slots); a table that went stale or was evicted gives its
//! slots and memory back when the last list holding it is done. The
//! tables live in 16 shards (map and room each behind a lock) so the five
//! recording threads rarely meet; each shard keeps a share of a budget of
//! slots and constant memory and evicts the least recently used tables
//! not bound for [`AGE`] frames when full.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use crate::descriptor::View;

/// Whether `VICTORY_TABLE_CACHE=1`.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("VICTORY_TABLE_CACHE").is_some_and(|v| v == "1");
        if on {
            tracing::info!(
                slots = budget().0,
                constant_bytes = budget().1,
                "VICTORY_TABLE_CACHE=1: descriptor tables with constant views are kept across lists and frames"
            );
        }
        on
    })
}

/// The budget over all shards: dynamic slots (`VICTORY_TABLE_CACHE_SLOTS`,
/// 32,768 by default, of the heap's 262,144) and bytes of constant memory
/// (`VICTORY_TABLE_CACHE_MB`, 16 by default).
fn budget() -> (u32, u64) {
    static B: OnceLock<(u32, u64)> = OnceLock::new();
    *B.get_or_init(|| {
        let var = |name: &str, default: u64| {
            std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok()).filter(|&v| v > 0).unwrap_or(default)
        };
        let slots = var("VICTORY_TABLE_CACHE_SLOTS", 32_768).min(u64::from(crate::descriptor::host::DYNAMIC / 2)) as u32;
        (slots, var("VICTORY_TABLE_CACHE_MB", 16).min(1024) << 20)
    })
}

const SHARDS: usize = 16;
/// Constant memory is handed out in steps of this many bytes (a constant
/// buffer view's alignment).
const UNIT: u64 = 256;
/// Frames a table must have gone unbound before it is evicted: the lists
/// that bound it ran by then (the title runs at most a frame ahead).
pub(crate) const AGE: u64 = 4;

/// What a kept table is found by: host heap (address and number), table
/// handle, slot count, hash of its records.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Key {
    pub(crate) heap: usize,
    pub(crate) heap_id: u64,
    pub(crate) table: u64,
    pub(crate) n: u32,
    pub(crate) hash: u64,
}

impl Key {
    fn shard(&self) -> usize {
        ((self.hash ^ (self.table >> 5)) as usize) % SHARDS
    }
}

/// One kept table.
pub(crate) struct Entry {
    pub(crate) key: Key,
    /// Its first dynamic slot (held until the entry is dropped).
    pub(crate) first: u32,
    /// The title records it was made from.
    pub(crate) records: Vec<[u32; 3]>,
    /// The views they named.
    pub(crate) views: Vec<Option<View>>,
    /// The generations of the mirror's slots of the range after it was made.
    pub(crate) gens: Vec<u32>,
    /// Per slot: where its constant data goes (offset into the table's
    /// constant block), or with `VICTORY_CBV_RAW=1` the host copy viewed.
    pub(crate) constants: Vec<Option<Constant>>,
    /// Its constant block: first unit, units; mapped at `cpu`.
    block: (usize, usize),
    pub(crate) cpu: usize,
    /// The frame it was last bound in.
    last: AtomicU64,
}

/// A constant view of a kept table.
pub(crate) enum Constant {
    /// Copied at each submission to `cpu + offset` of the table's block.
    Own(u64),
    /// A raw view of this host copy of title memory.
    Raw(Arc<crate::shadow::Shadow>),
}

impl Entry {
    pub(crate) fn touch(&self, frame: u64) {
        self.last.store(frame, Relaxed);
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        // Every list that bound it ran: its slots and memory go back.
        crate::descriptor::release_dynamic_of(self.key.heap, self.key.heap_id, self.first, self.key.n);
        let mut room = SHARD_ROOM[self.key.shard()].lock().unwrap_or_else(|e| e.into_inner());
        room.slots = room.slots.saturating_sub(self.key.n);
        if self.block.1 > 0 {
            room.units[self.block.0..self.block.0 + self.block.1].fill(false);
            room.used = room.used.saturating_sub(self.block.1);
        }
    }
}

/// What a shard has taken: slots, and its constant memory (made on first use).
struct Room {
    slots: u32,
    arena: Option<Arena>,
    units: Vec<bool>,
    next: usize,
    used: usize,
}

struct Arena {
    _buffer: windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    gpu: u64,
    cpu: usize,
}

static SHARD_ROOM: [Mutex<Room>; SHARDS] =
    [const { Mutex::new(Room { slots: 0, arena: None, units: Vec::new(), next: 0, used: 0 }) }; SHARDS];

type Map = HashMap<Key, Arc<Entry>, std::hash::BuildHasherDefault<crate::draw::FastHash>>;
static SHARD_MAP: [OnceLock<Mutex<Map>>; SHARDS] = [const { OnceLock::new() }; SHARDS];

fn map(shard: usize) -> std::sync::MutexGuard<'static, Map> {
    SHARD_MAP[shard].get_or_init(|| Mutex::new(Map::default())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Why a found table is not reused (pure: what the caller found now).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stale {
    /// The title's records of the range differ (a hash that met another's).
    Records,
    /// A view the records name is another now (its entry freed, or the
    /// texture view made again).
    View,
    /// A slot of the mirror's range was made again since.
    Generation,
}

/// Whether a kept table made from `records` with mirror generations `gens`
/// holds for a draw that finds `now_records`, `now_gens` and, per slot it
/// checked, whether the view the record names is still the kept one.
pub(crate) fn holds(
    records: &[[u32; 3]],
    gens: &[u32],
    now_records: &[[u32; 3]],
    views_same: impl IntoIterator<Item = bool>,
    now_gens: impl IntoIterator<Item = u32>,
) -> Result<(), Stale> {
    if records != now_records {
        return Err(Stale::Records);
    }
    if !views_same.into_iter().all(|same| same) {
        return Err(Stale::View);
    }
    let mut now = now_gens.into_iter();
    if gens.iter().any(|&g| now.next() != Some(g)) || now.next().is_some() {
        return Err(Stale::Generation);
    }
    Ok(())
}

/// Whether a table last bound in frame `last` may be evicted at `now`.
pub(crate) fn evictable(last: u64, now: u64) -> bool {
    last.saturating_add(AGE) <= now
}

/// The kept table with `key`, if any.
pub(crate) fn find(key: &Key) -> Option<Arc<Entry>> {
    map(key.shard()).get(key).cloned()
}

/// Forgets `entry` (stale): dropped once the lists holding it ran.
pub(crate) fn forget(entry: &Arc<Entry>) {
    let mut m = map(entry.key.shard());
    if m.get(&entry.key).is_some_and(|e| Arc::ptr_eq(e, entry)) {
        m.remove(&entry.key);
    }
    drop(m);
    count(STALE, 1);
}

/// Room for a table of `n` slots with `bytes` of constant data in `key`'s
/// shard: its constant block (first unit, units, gpu, cpu), evicting the
/// least recently used tables if needed. `None`: no room (nothing old
/// enough to evict) or no memory.
pub(crate) fn reserve(key: &Key, n: u32, bytes: u64) -> Option<((usize, usize), u64, usize)> {
    let shard = key.shard();
    let (slot_budget, byte_budget) = budget();
    let (slot_share, unit_share) = (slot_budget / SHARDS as u32, (byte_budget / UNIT) as usize / SHARDS);
    let units = bytes.div_ceil(UNIT) as usize;
    if n > slot_share || units > unit_share {
        return None;
    }
    let now = crate::queue::frames_presented();
    for attempt in 0..2 {
        {
            let mut room = SHARD_ROOM[shard].lock().unwrap_or_else(|e| e.into_inner());
            if room.arena.is_none() {
                let host = crate::host::host()?;
                let (buffer, data) = host.upload_buffer(unit_share as u64 * UNIT)?;
                crate::host::name(&buffer, || format!("kept descriptor tables' constants (shard {shard})"));
                // SAFETY: a live buffer.
                let gpu = unsafe { buffer.GetGPUVirtualAddress() };
                room.arena = Some(Arena { _buffer: buffer, gpu, cpu: data as usize });
                room.units = vec![false; unit_share];
            }
            if room.slots + n <= slot_share
                && let Some(at) = take(&mut room, units)
            {
                room.slots += n;
                room.used += units;
                let arena = room.arena.as_ref().expect("made above");
                return Some(((at, units), arena.gpu + at as u64 * UNIT, arena.cpu + at as usize * UNIT as usize));
            }
        }
        if attempt == 1 {
            break;
        }
        // Evict the oldest tables not bound for a while: enough for this
        // one and an eighth of the shard's share more, so that a full shard
        // is not walked for every table. (Their room comes back as the last
        // list holding each is done; most ran long ago.)
        let mut gone = Vec::new();
        {
            let mut m = map(shard);
            let mut old: Vec<(u64, Key, u32, usize)> = m
                .values()
                .filter_map(|e| {
                    let last = e.last.load(Relaxed);
                    evictable(last, now).then_some((last, e.key, e.key.n, e.block.1))
                })
                .collect();
            old.sort_unstable_by_key(|o| o.0);
            let (mut slots, mut freed) = (0u32, 0usize);
            for (_, k, s, u) in old {
                if slots >= n + slot_share / 8 && freed >= units + unit_share / 8 {
                    break;
                }
                if let Some(e) = m.remove(&k) {
                    gone.push(e);
                }
                slots += s;
                freed += u;
            }
        }
        count(EVICTED, gone.len() as u64);
        if gone.is_empty() {
            break;
        }
        drop(gone);
    }
    count(FULL, 1);
    None
}

/// `units` free units in a row (next fit), taken.
fn take(room: &mut Room, units: usize) -> Option<usize> {
    let len = room.units.len();
    if units == 0 {
        return Some(0);
    }
    if units > len {
        return None;
    }
    let mut at = if room.next + units > len { 0 } else { room.next };
    let mut wrapped = false;
    loop {
        if at + units > len {
            if wrapped {
                return None;
            }
            wrapped = true;
            at = 0;
        }
        match room.units[at..at + units].iter().rposition(|&taken| taken) {
            None => {
                room.units[at..at + units].fill(true);
                room.next = at + units;
                return Some(at);
            }
            Some(busy) => {
                at += busy + 1;
                if wrapped && at >= room.next {
                    return None;
                }
            }
        }
    }
}

/// A table made: kept from now on (a table of the same key replaced).
#[allow(clippy::too_many_arguments)]
pub(crate) fn keep(
    key: Key,
    first: u32,
    records: Vec<[u32; 3]>,
    views: Vec<Option<View>>,
    gens: Vec<u32>,
    constants: Vec<Option<Constant>>,
    block: (usize, usize),
    cpu: usize,
) -> Arc<Entry> {
    let entry = Arc::new(Entry {
        key,
        first,
        records,
        views,
        gens,
        constants,
        block,
        cpu,
        last: AtomicU64::new(crate::queue::frames_presented()),
    });
    let old = map(key.shard()).insert(key, entry.clone());
    drop(old);
    entry
}

/// Gives back room reserved for a table that was not made after all.
pub(crate) fn unreserve(key: &Key, n: u32, block: (usize, usize)) {
    let mut room = SHARD_ROOM[key.shard()].lock().unwrap_or_else(|e| e.into_inner());
    room.slots = room.slots.saturating_sub(n);
    if block.1 > 0 {
        room.units[block.0..block.0 + block.1].fill(false);
        room.used = room.used.saturating_sub(block.1);
    }
}

// Counters since the last line.
pub(crate) const HIT: usize = 0;
pub(crate) const MADE: usize = 1;
pub(crate) const STALE: usize = 2;
pub(crate) const EVICTED: usize = 3;
pub(crate) const FULL: usize = 4;
pub(crate) const UNKEPT: usize = 5;
pub(crate) const TICKS: usize = 6;
const COUNTERS: usize = 7;

static COUNTS: [AtomicU64; COUNTERS] = [const { AtomicU64::new(0) }; COUNTERS];

thread_local! {
    static MINE: std::cell::RefCell<([u64; COUNTERS], u32)> = const { std::cell::RefCell::new(([0; COUNTERS], 0)) };
}

/// Adds `v` to counter `at` (a thread's counts join every 256 notes).
pub(crate) fn count(at: usize, v: u64) {
    MINE.with(|m| {
        let m = &mut *m.borrow_mut();
        m.0[at] += v;
        m.1 += 1;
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

/// The counts per frame over `frames`, for the list method phases line
/// (`per_ms`: time-stamp ticks a millisecond); zeroes them.
pub(crate) fn summary(frames: f64, per_ms: f64) -> String {
    if !on() {
        return String::new();
    }
    let frames = frames.max(1.0);
    let c: Vec<u64> = COUNTS.iter().map(|a| a.swap(0, Relaxed)).collect();
    let per = |v: u64| v as f64 / frames;
    let (mut tables, mut slots, mut units) = (0usize, 0u32, 0usize);
    for shard in 0..SHARDS {
        tables += map(shard).len();
        let room = SHARD_ROOM[shard].lock().unwrap_or_else(|e| e.into_inner());
        slots += room.slots;
        units += room.used;
    }
    format!(
        "; table cache (VICTORY_TABLE_CACHE=1) per frame: {:.0} hits, {:.0} misses ({:.0} made and kept, {:.0} stale, \
         {:.0} not keepable, {:.0} without room), {:.0} evictions, {:.2} ms in it; {tables} kept in {slots} slots and {} KiB",
        per(c[HIT]),
        per(c[MADE] + c[UNKEPT] + c[FULL]),
        per(c[MADE]),
        per(c[STALE]),
        per(c[UNKEPT]),
        per(c[FULL]),
        per(c[EVICTED]),
        c[TICKS] as f64 / per_ms / frames,
        units as u64 * UNIT / 1024,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_table_holds_while_records_views_and_generations_stay() {
        let records = [[1, 2, 3], [1, 5, 6]];
        let gens = [7, 9];
        assert_eq!(holds(&records, &gens, &records, [true, true], [7, 9]), Ok(()));
        // The title wrote another record into the range.
        assert_eq!(holds(&records, &gens, &[[1, 2, 3], [1, 5, 7]], [true, true], [7, 9]), Err(Stale::Records));
        // A record names a view that is not the kept one any more.
        assert_eq!(holds(&records, &gens, &records, [true, false], [7, 9]), Err(Stale::View));
        // The mirror made a slot of the range again (its texture changed).
        assert_eq!(holds(&records, &gens, &records, [true, true], [7, 10]), Err(Stale::Generation));
        assert_eq!(holds(&records, &gens, &records, [true, true], [7]), Err(Stale::Generation));
        assert_eq!(holds(&records, &gens, &records, [true, true], [7, 9, 1]), Err(Stale::Generation));
        // Evicted only once unbound for `AGE` frames.
        assert!(!evictable(10, 10 + AGE - 1));
        assert!(evictable(10, 10 + AGE));
        assert!(!evictable(u64::MAX, 3));
    }

    #[test]
    fn constant_units_are_taken_next_fit_and_given_back() {
        let mut room = Room { slots: 0, arena: None, units: vec![false; 8], next: 0, used: 0 };
        assert_eq!(take(&mut room, 3), Some(0));
        assert_eq!(take(&mut room, 3), Some(3));
        assert_eq!(take(&mut room, 3), None);
        room.units[0..3].fill(false);
        assert_eq!(take(&mut room, 2), Some(6));
        assert_eq!(take(&mut room, 3), Some(0));
        assert_eq!(take(&mut room, 1), None);
    }
}
