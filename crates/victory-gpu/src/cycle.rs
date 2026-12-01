//! The chain of a frame's waits for flights (`VICTORY_CYCLE_STATS=1`, off by
//! default; counters only, nothing is done differently).
//!
//! Each wait of the submitting thread for flights in the air is an event:
//! because preparing reads title memory a flight may write (a fill of
//! upload memory, a title buffer copy, a texture: `WHY_READ`), or because
//! the title wrote memory a flight may write and the put-in under the
//! flights' writes gave up (`WHY_STALE`). The event holds what was waited
//! for (title address ranges), the flights in the line when it began (which
//! declared those ranges, which the card had already run) and its time.
//! The landings then tell, byte-exact, which flight's shaders changed those
//! bytes ([`wrote`], from the bytes a landing is about to put into title
//! memory): the producer. Put-ins under flights' writes that did not give
//! up are events too, without a wait, for how many of the pages the title
//! changed under flights are pages shaders then change as well.
//!
//! What it answers: whether a wait for the producer alone (its fence and a
//! copy of those bytes) would have been shorter than the wait for every
//! flight that declared the range, how many distinct things are waited for
//! a frame, and whether they are the same few every frame.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Whether the counters run (`VICTORY_CYCLE_STATS=1`).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_CYCLE_STATS").is_some_and(|v| v == "1"))
}

/// What an event waited for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Kind {
    Fill = 0,
    Copy = 1,
    Texture = 2,
    /// Title bytes under flights' writes, the put-in gave up: a settle.
    Stale = 3,
    /// Title bytes under flights' writes, put in: no wait.
    Merge = 4,
}

const KINDS: usize = 5;
const NAMES: [&str; KINDS] = ["fill", "copy", "texture", "stale", "merge"];

/// A flight in the line when an event began.
#[derive(Clone, Copy, Debug)]
pub(crate) struct InLine {
    pub(crate) number: u64,
    /// Its place among its frame's flights.
    pub(crate) place: u32,
    /// Its shaders may write a range of the event (it was waited for).
    pub(crate) declares: bool,
    /// The card had run it already.
    pub(crate) done: bool,
}

struct Event {
    id: u64,
    kind: Kind,
    /// Title address ranges, in order.
    ranges: Vec<(usize, usize)>,
    /// Which of `ranges` a landing changed.
    hit: Vec<bool>,
    begun: Instant,
    /// Flights sent in the frame before it.
    place: u32,
    flights: Vec<InLine>,
    /// Declaring flights not landed yet.
    open: HashSet<u64>,
    /// Declaring flights whose landing changed bytes of `ranges`, and when
    /// that landing began.
    producers: Vec<(u64, Instant)>,
    /// The wait's end (a put-in: its start).
    ended: Option<Instant>,
    /// For put-ins: the title's changed runs and bytes.
    runs: u64,
    bytes: u64,
}

/// Sums since the last line.
#[derive(Default)]
struct Sums {
    events: [u64; KINDS],
    wait_us: [u64; KINDS],
    /// Over waits: flights in the line, declaring, declaring and run.
    in_line: u64,
    declaring: u64,
    declaring_done: u64,
    /// Waits no landing changed a byte of: the bytes were the same.
    nobody: u64,
    nobody_us: u64,
    /// Waits whose producer the card had run when they began.
    ran: u64,
    ran_us: u64,
    /// Waits whose producer was still on the card, and from their start
    /// to the producer's landing.
    running: u64,
    running_us: u64,
    running_until_us: u64,
    /// A wait for the producer alone (the fetch of its bytes not counted).
    targeted_us: u64,
    /// Flights between the producer and the wait, summed over waits with one.
    between: u64,
    /// Stale settles: pages the title changed, of them changed by shaders.
    stale_pages: u64,
    stale_hit: u64,
    /// Put-ins that did not wait: events, pages, of them changed by shaders
    /// too; the title's runs and bytes.
    merge_pages: u64,
    merge_hit: u64,
    merge_runs: u64,
    merge_bytes: u64,
    /// Frames, distinct things waited for, and of them waited for in the
    /// frame before too.
    frames: u64,
    distinct: u64,
    same: u64,
}

/// A thing waited for: kind, first address, bytes.
type Key = (Kind, usize, usize);

#[derive(Default)]
struct Top {
    n: u64,
    us: u64,
    with_producer: u64,
    producer_place: u64,
    wait_place: u64,
    nobody: u64,
}

#[derive(Default)]
struct State {
    next: u64,
    open: Vec<Event>,
    /// The declaring flights of the landing now, when it began.
    landing: Vec<u64>,
    landing_at: Option<Instant>,
    sums: Sums,
    frame: u64,
    this_frame: HashSet<Key>,
    last_frame: HashSet<Key>,
    top: HashMap<Key, Top>,
    /// The longest wait finished since the last line, told.
    longest: Option<(u64, String)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Events open, for [`wrote`] to leave at once when none is.
static OPEN: AtomicUsize = AtomicUsize::new(0);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// An event begins: `ranges` waited for (or put in), `place` the flights
/// sent in the frame `frame` so far, `flights` the line. Its number, for
/// [`end`].
pub(crate) fn begin(kind: Kind, mut ranges: Vec<(usize, usize)>, place: u32, frame: u64, flights: Vec<InLine>, runs: u64, bytes: u64) -> u64 {
    ranges.retain(|r| r.0 < r.1);
    ranges.sort_unstable();
    let now = Instant::now();
    let mut s = state();
    let s = s.get_or_insert_with(State::default);
    s.next += 1;
    let id = s.next;
    let total: usize = ranges.iter().map(|r| r.1 - r.0).sum();
    let key: Key = (kind, ranges.first().map_or(0, |r| if kind == Kind::Merge || kind == Kind::Stale { r.0 & !0xffff } else { r.0 }), total);
    if frame != s.frame {
        let same = s.this_frame.intersection(&s.last_frame).count() as u64;
        if !s.this_frame.is_empty() {
            s.sums.frames += 1;
            s.sums.distinct += s.this_frame.len() as u64;
            s.sums.same += same;
        }
        s.last_frame = std::mem::take(&mut s.this_frame);
        s.frame = frame;
    }
    if kind != Kind::Merge {
        s.this_frame.insert(key);
    }
    let open: HashSet<u64> = flights.iter().filter(|f| f.declares).map(|f| f.number).collect();
    if s.open.len() >= 256 {
        s.open.remove(0);
    }
    s.open.push(Event {
        id,
        kind,
        hit: vec![false; ranges.len()],
        ranges,
        begun: now,
        place,
        flights,
        open,
        producers: Vec::new(),
        ended: (kind == Kind::Merge).then_some(now),
        runs,
        bytes,
    });
    OPEN.store(s.open.len(), Relaxed);
    finish_ready(s);
    id
}

/// The wait of event `id` ended.
pub(crate) fn end(id: u64) {
    let now = Instant::now();
    let mut s = state();
    let Some(s) = s.as_mut() else { return };
    if let Some(e) = s.open.iter_mut().find(|e| e.id == id) {
        e.ended = Some(now);
    }
    finish_ready(s);
}

/// A landing of the flights `numbers` begins.
pub(crate) fn landing(numbers: &[u64]) {
    if OPEN.load(Relaxed) == 0 {
        return;
    }
    let mut s = state();
    let Some(s) = s.as_mut() else { return };
    s.landing = numbers.to_vec();
    s.landing_at = Some(Instant::now());
}

/// The landing told by [`landing`] has put its bytes into title memory.
pub(crate) fn landed() {
    let mut s = state();
    let Some(s) = s.as_mut() else { return };
    let landing = std::mem::take(&mut s.landing);
    s.landing_at = None;
    for e in &mut s.open {
        for n in &landing {
            e.open.remove(n);
        }
    }
    finish_ready(s);
}

/// A landing is about to put `new` into title memory at `at` (bytes shaders
/// wrote, merged into the title's).
pub(crate) fn wrote(at: usize, new: &[u8]) {
    if OPEN.load(Relaxed) == 0 || new.is_empty() {
        return;
    }
    let end = at + new.len();
    // (event, range index, producer, from, to), looked at without the lock.
    let mut look: Vec<(u64, usize, u64, usize, usize)> = Vec::new();
    let landing_at;
    {
        let s = state();
        let Some(s) = s.as_ref() else { return };
        let Some(when) = s.landing_at else { return };
        landing_at = when;
        for e in &s.open {
            // The latest flight of this landing that declared the event.
            let Some(producer) = s.landing.iter().copied().filter(|n| e.open.contains(n)).max() else {
                continue;
            };
            let first = e.ranges.partition_point(|r| r.1 <= at);
            for (i, r) in e.ranges.iter().enumerate().skip(first) {
                if r.0 >= end {
                    break;
                }
                if !e.hit[i] {
                    look.push((e.id, i, producer, r.0.max(at), r.1.min(end)));
                }
            }
        }
    }
    if look.is_empty() {
        return;
    }
    let mut now = Vec::new();
    let changed: Vec<(u64, usize, u64)> = look
        .into_iter()
        .filter(|&(_, _, _, from, to)| {
            now.clear();
            now.resize(to - from, 0);
            !crate::host::read_into(from as *const u8, &mut now) || now[..] != new[from - at..to - at]
        })
        .map(|(id, i, producer, _, _)| (id, i, producer))
        .collect();
    if changed.is_empty() {
        return;
    }
    let mut s = state();
    let Some(s) = s.as_mut() else { return };
    for (id, i, producer) in changed {
        if let Some(e) = s.open.iter_mut().find(|e| e.id == id) {
            e.hit[i] = true;
            if !e.producers.iter().any(|p| p.0 == producer) {
                e.producers.push((producer, landing_at));
            }
        }
    }
}

/// Events whose wait ended and whose declaring flights all landed are
/// counted and dropped.
fn finish_ready(s: &mut State) {
    let mut i = 0;
    while i < s.open.len() {
        if s.open[i].ended.is_some() && s.open[i].open.is_empty() {
            let e = s.open.swap_remove(i);
            finish(s, e);
        } else {
            i += 1;
        }
    }
    OPEN.store(s.open.len(), Relaxed);
}

fn finish(s: &mut State, e: Event) {
    let k = e.kind as usize;
    let sums = &mut s.sums;
    sums.events[k] += 1;
    let hits = e.hit.iter().filter(|&&h| h).count() as u64;
    if e.kind == Kind::Merge {
        sums.merge_pages += e.ranges.len() as u64;
        sums.merge_hit += hits;
        sums.merge_runs += e.runs;
        sums.merge_bytes += e.bytes;
        return;
    }
    let wait_us = e.ended.map_or(0, |end| end.saturating_duration_since(e.begun).as_micros() as u64);
    sums.wait_us[k] += wait_us;
    sums.in_line += e.flights.len() as u64;
    sums.declaring += e.flights.iter().filter(|f| f.declares).count() as u64;
    sums.declaring_done += e.flights.iter().filter(|f| f.declares && f.done).count() as u64;
    if e.kind == Kind::Stale {
        sums.stale_pages += e.ranges.len() as u64;
        sums.stale_hit += hits;
    }
    let producer = e.producers.iter().max_by_key(|p| p.0).copied();
    let flight = producer.and_then(|p| e.flights.iter().find(|f| f.number == p.0).copied());
    let (targeted, told) = match (producer, flight) {
        (None, _) | (_, None) => {
            sums.nobody += 1;
            sums.nobody_us += wait_us;
            (0, "no flight changed those bytes".to_string())
        }
        (Some(_), Some(f)) if f.done => {
            sums.ran += 1;
            sums.ran_us += wait_us;
            sums.between += u64::from(e.place.saturating_sub(f.place));
            (0, format!("the producer (flight {} of the frame) had run on the card when the wait began", f.place))
        }
        (Some(p), Some(f)) => {
            let until = p.1.saturating_duration_since(e.begun).as_micros() as u64;
            sums.running += 1;
            sums.running_us += wait_us;
            sums.running_until_us += until;
            sums.between += u64::from(e.place.saturating_sub(f.place));
            (
                until.min(wait_us),
                format!("the producer (flight {} of the frame) was still on the card, landed {:.1} ms into the wait", f.place, until as f64 / 1000.0),
            )
        }
    };
    sums.targeted_us += targeted;
    let total: usize = e.ranges.iter().map(|r| r.1 - r.0).sum();
    let key: Key = (e.kind, e.ranges.first().map_or(0, |r| if e.kind == Kind::Stale { r.0 & !0xffff } else { r.0 }), total);
    let top = s.top.entry(key).or_default();
    top.n += 1;
    top.us += wait_us;
    top.wait_place += u64::from(e.place);
    match flight {
        Some(f) => {
            top.with_producer += 1;
            top.producer_place += u64::from(f.place);
        }
        None => top.nobody += 1,
    }
    if s.longest.as_ref().is_none_or(|l| wait_us > l.0) {
        let ranges: Vec<String> = e.ranges.iter().take(4).map(|r| format!("{:#x}+{:#x}", r.0, r.1 - r.0)).collect();
        let declaring: Vec<String> = e
            .flights
            .iter()
            .filter(|f| f.declares)
            .map(|f| format!("{}{}", f.place, if f.done { "r" } else { "" }))
            .collect();
        s.longest = Some((
            wait_us,
            format!(
                "{} wait of {:.1} ms at flight {} of its frame for {}{} ({} bytes{}); {} flights in the line, declaring it (place, r: run): [{}]; {}; {} of {} ranges changed by shaders",
                NAMES[k],
                wait_us as f64 / 1000.0,
                e.place,
                ranges.join(", "),
                if e.ranges.len() > 4 { ", ..." } else { "" },
                total,
                if e.kind == Kind::Stale { format!(", {} changed runs", e.runs) } else { String::new() },
                e.flights.len(),
                declaring.join(" "),
                told,
                hits,
                e.ranges.len(),
            ),
        ));
    }
}

/// With the frame-rate line, over `frames` frames.
pub(crate) fn line(frames: f64) {
    if !on() {
        return;
    }
    let (sums, top, longest) = {
        let mut s = state();
        let s = s.get_or_insert_with(State::default);
        (std::mem::take(&mut s.sums), std::mem::take(&mut s.top), s.longest.take())
    };
    let n = |v: u64| v as f64 / frames;
    let ms = |us: u64| us as f64 / 1000.0 / frames;
    let waits: u64 = sums.events[..4].iter().sum();
    let wait_us: u64 = sums.wait_us[..4].iter().sum();
    let per = |v: u64| if waits > 0 { v as f64 / waits as f64 } else { 0.0 };
    tracing::info!(
        "cycle chain per frame (VICTORY_CYCLE_STATS=1): {:.1} waits for flights, {:.1} ms: read by a fill {:.1} ({:.1} ms), a buffer copy {:.1} ({:.1} ms), \
         a texture {:.1} ({:.1} ms), title bytes under shader writes (put-in gave up) {:.1} ({:.1} ms); per wait {:.1} flights in the line, {:.1} declaring \
         what was waited for, {:.1} of those run by the card already; the producer (the last declaring flight whose landing changed those bytes): none, \
         the bytes stayed the same, {:.1} waits ({:.1} ms), run by the card when the wait began {:.1} ({:.1} ms), still on the card {:.1} ({:.1} ms; its \
         landing {:.1} ms into the wait on average); {:.1} flights between producer and wait on average; a wait for the producer alone {:.1} ms of {:.1} \
         (the fetch of its bytes not counted); stale settles: {:.1} pages the title changed, {:.1} of them changed by shaders too; put-ins that did not \
         wait: {:.1} ({:.1} pages, {:.1} of them changed by shaders too, {:.0} runs, {:.3} MB); distinct things waited for a frame {:.1}, {:.1} of them \
         waited for in the frame before too",
        n(waits),
        ms(wait_us),
        n(sums.events[0]),
        ms(sums.wait_us[0]),
        n(sums.events[1]),
        ms(sums.wait_us[1]),
        n(sums.events[2]),
        ms(sums.wait_us[2]),
        n(sums.events[3]),
        ms(sums.wait_us[3]),
        per(sums.in_line),
        per(sums.declaring),
        per(sums.declaring_done),
        n(sums.nobody),
        ms(sums.nobody_us),
        n(sums.ran),
        ms(sums.ran_us),
        n(sums.running),
        ms(sums.running_us),
        if sums.running > 0 { sums.running_until_us as f64 / 1000.0 / sums.running as f64 } else { 0.0 },
        if sums.ran + sums.running > 0 { sums.between as f64 / (sums.ran + sums.running) as f64 } else { 0.0 },
        ms(sums.targeted_us),
        ms(wait_us),
        n(sums.stale_pages),
        n(sums.stale_hit),
        n(sums.events[4]),
        n(sums.merge_pages),
        n(sums.merge_hit),
        n(sums.merge_runs),
        sums.merge_bytes as f64 / frames / (1 << 20) as f64,
        if sums.frames > 0 { sums.distinct as f64 / sums.frames as f64 } else { 0.0 },
        if sums.frames > 0 { sums.same as f64 / sums.frames as f64 } else { 0.0 },
    );
    let mut top: Vec<(Key, Top)> = top.into_iter().collect();
    top.sort_by(|a, b| b.1.us.cmp(&a.1.us));
    let told: Vec<String> = top
        .iter()
        .take(8)
        .map(|(k, t)| {
            format!(
                "{} {:#x}+{:#x} {}x {:.1} ms/frame (wait at flight {:.1}, producer {}{})",
                NAMES[k.0 as usize],
                k.1,
                k.2,
                t.n,
                t.us as f64 / 1000.0 / frames,
                t.wait_place as f64 / t.n as f64,
                if t.with_producer > 0 { format!("at flight {:.1}", t.producer_place as f64 / t.with_producer as f64) } else { "none".into() },
                if t.nobody > 0 && t.with_producer > 0 { format!(", {} none", t.nobody) } else { String::new() },
            )
        })
        .collect();
    tracing::info!("cycle chain, most waited for since the last line: {}", told.join("; "));
    if let Some((_, l)) = longest {
        tracing::info!("cycle chain, the longest wait since the last line: {l}");
    }
}

thread_local! {
    /// Pages the title changed that a put-in under flights' writes looked
    /// at (title address, end, runs, bytes), for [`take_pages`].
    static PAGES: std::cell::RefCell<Vec<(usize, usize, u64, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A put-in under flights' writes found `runs` changed runs (`bytes`
/// bytes) of the title's in `[from, to)`.
pub(crate) fn page(from: usize, to: usize, runs: usize, bytes: usize) {
    if runs > 0 && on() {
        PAGES.with(|p| p.borrow_mut().push((from, to, runs as u64, bytes as u64)));
    }
}

/// The pages told by [`page`] on this thread since the last call: ranges,
/// runs, bytes.
pub(crate) fn take_pages() -> (Vec<(usize, usize)>, u64, u64) {
    PAGES.with(|p| {
        let pages = std::mem::take(&mut *p.borrow_mut());
        let runs = pages.iter().map(|p| p.2).sum();
        let bytes = pages.iter().map(|p| p.3).sum();
        let mut ranges: Vec<(usize, usize)> = pages.into_iter().map(|p| (p.0, p.1)).collect();
        ranges.sort_unstable();
        ranges.dedup();
        (ranges, runs, bytes)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An event finishes once its wait ended and its declaring flights
    /// landed; the producer is the declaring flight of the landing that
    /// changed its bytes.
    #[test]
    fn a_wait_finds_its_producer() {
        let flights = vec![
            InLine { number: 7, place: 2, declares: true, done: true },
            InLine { number: 8, place: 3, declares: true, done: false },
            InLine { number: 9, place: 4, declares: false, done: false },
        ];
        let id = begin(Kind::Fill, vec![(0x1000, 0x1800)], 5, 1, flights, 0, 0);
        landing(&[7]);
        landed();
        end(id);
        // Flight 8 still declares it: not finished.
        assert!(state().as_ref().unwrap().open.iter().any(|e| e.id == id));
        landing(&[8, 9]);
        {
            let mut s = state();
            let e = s.as_mut().unwrap().open.iter_mut().find(|e| e.id == id).unwrap();
            e.producers.push((8, Instant::now()));
        }
        landed();
        let s = state();
        let s = s.as_ref().unwrap();
        assert!(!s.open.iter().any(|e| e.id == id));
        assert_eq!(s.sums.events[0], 1);
        assert_eq!(s.sums.running, 1);
        assert_eq!(s.sums.declaring, 2);
        assert_eq!(s.sums.declaring_done, 1);
        assert_eq!(s.sums.between, 2);
    }
}
