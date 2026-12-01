//! List calls that only write down their arguments (`VICTORY_THIN=1`, off by
//! default); threads of ours translate them, in order, onto the list.
//!
//! Why (run exp-threads, 2026-11-30): the title's five recording threads each
//! spent ~57 ms a frame inside our list methods (~10,800 calls a thread at
//! ~5.3 us), nearly all of their time, and the frame (~96-100 ms) waited for
//! them. On the console such a call writes a few words into the list's memory.
//! So here, with the switch: a call appends a packet (method and arguments,
//! and copies of what its pointers name) to the list's stream; every
//! [`CHUNK`] words the stream is handed to a pool of our threads
//! (`VICTORY_THIN_THREADS`, 6 by default), which run the packets through the
//! very methods the title called before, on the same list, one thread at a
//! time per list and in order. Several lists translate at once.
//!
//! The idea and the packet scheme come from the NVIDIA fork's `list/thin.rs`
//! (trustno1-coder/VIctory-NVIDIA 41adb55, GPL-3.0 like this tree). Unlike
//! there, nothing goes through a line of submissions of its own: the queue's
//! `ExecuteCommandLists` joins the lists it is given (waits until each is
//! translated to its end, [`join`]), and from there on everything is as
//! without the switch. So the refresh and deferral bookkeeping, the shader
//! write declarations, the read backs and the texture tracking run exactly
//! as before, only on our threads and before the submission.
//!
//! What may be read later than before, and why that is all right: what the
//! console's card reads when the list runs (descriptor heaps and tables,
//! constant buffers, indirect arguments, upload memory, texture memory) must
//! stay as it is until then; it is read here before the submission is made,
//! so later than before but never later than the console. What D3D12 reads
//! at the call is copied at the call: arrays and structures passed by
//! pointer (barriers, root constants, viewports, views, copy locations) and
//! the render target and depth views, whose descriptor slots the title may
//! write again right after. Those copies live in the stream, which is kept
//! until the list's close is translated (a cut replays the targets from it).
//! [`allocate_upload`] gives the title its memory at the call and hands the
//! block to the list in order. DLSS in place of the title's upscaler
//! (`super::external`) is written down as well.
//!
//! The decoration bake (`VICTORY_THIN_BAKE`, 2 by default): see [`in_order`].

use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::Instant;

use crate::descriptor::RtvRecord;
use crate::draw::{IndexView, VertexView};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

/// Words after which a stream is handed to our threads.
const CHUNK: usize = 1024;

/// Whether it is asked for (`VICTORY_THIN=1`).
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_THIN").is_some_and(|v| v == "1"))
}

/// Whether list calls are written down: asked for, and a host GPU (the
/// threads start the first time this is asked).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        wanted() && crate::host::host().is_some() && {
            start();
            true
        }
    })
}

/// How a list that binds a pipeline of the title's decoration bake is
/// translated (`VICTORY_THIN_BAKE`; 2 when unset): 0, by our threads like any
/// other; 1, at the title's calls from that bind on until another pipeline
/// is bound, once what was written of the list before is translated; 2, as
/// 1, and once all that any list handed over before is translated as well.
///
/// Why (the NVIDIA fork, intro-s-fino against intro-s-grosso): the texture
/// pass ahead of a bake draw (`crate::draw` `State::early_textures`) uploads
/// into the bake's list every slot due at that moment; a slot not due any
/// more was taken by a list recorded, and so submitted, before. Translated
/// later and several lists at a time, a list submitted after the bake's could
/// take a slot first, and the bake sampled a texture whose upload had not
/// run: coloured noise baked into clothes. A frame has a handful of bake
/// draws.
fn in_order() -> u8 {
    static ON: OnceLock<u8> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("VICTORY_THIN_BAKE").ok().as_deref().map(str::trim) {
        Some("0") => 0,
        Some("1") => 1,
        _ => 2,
    })
}

/// Whether draws with `pipeline` bound are translated at the call.
fn bakes(pipeline: This) -> bool {
    #[cfg(not(test))]
    let bakes = crate::draw::bake_pipeline;
    #[cfg(test)]
    let bakes = |p: This| {
        let _ = crate::draw::bake_pipeline;
        p == tests::BAKE
    };
    in_order() > 0 && !pipeline.is_null() && bakes(pipeline)
}

/// What a title list keeps on the title's side: the words not handed over
/// yet and its stream's place among our threads' work.
pub(super) struct Front {
    /// The list's calls are written down (it has [`table`]'s methods).
    pub(super) active: bool,
    words: Vec<u64>,
    track: Arc<Track>,
    /// Calls are translated at the call ([`in_order`]).
    here: bool,
}

impl Front {
    /// The side of a new list (`active`: its calls are written down).
    pub(super) fn new(active: bool) -> Self {
        Front { active, ..Self::default() }
    }
}

impl Default for Front {
    fn default() -> Self {
        let track = Arc::new(Track::default());
        if wanted() {
            let mut live = held(&LIVE);
            if live.len() >= 64 && live.len().is_power_of_two() {
                live.retain(|t| t.strong_count() > 0);
            }
            live.push(Arc::downgrade(&track));
        }
        Front { active: false, words: Vec::new(), track, here: false }
    }
}

/// A list's stream as our threads see it.
#[derive(Default)]
struct Track {
    /// The title's list (set at the first hand-over).
    list: AtomicUsize,
    inner: Mutex<Inner>,
    moved: Condvar,
}

#[derive(Default)]
struct Inner {
    chunks: VecDeque<Vec<u64>>,
    /// Chunks translated since the recording began: they hold the copies of
    /// render target views a cut replays, so they live until its close.
    kept: Vec<Vec<u64>>,
    /// Among [`READY`] or being translated.
    scheduled: bool,
    /// Chunks handed over, and of them translated (in order).
    handed: u64,
    translated: u64,
}

impl Drop for Track {
    fn drop(&mut self) {
        let inner = self.inner.get_mut().unwrap_or_else(|e| e.into_inner());
        give_back(inner.chunks.drain(..).chain(inner.kept.drain(..)).collect());
    }
}

impl Track {
    /// Translates what there is, chunk by chunk (one thread at a time).
    fn run(&self) {
        loop {
            let chunk = {
                let mut inner = held(&self.inner);
                match inner.chunks.pop_front() {
                    Some(c) => c,
                    None => {
                        inner.scheduled = false;
                        return;
                    }
                }
            };
            let closed = self.translate_counted(&chunk);
            self.translated(chunk, closed, true);
        }
    }

    fn translate_counted(&self, words: &[u64]) -> bool {
        let list = self.list.load(Acquire) as This;
        let began = Instant::now();
        #[cfg(not(test))]
        let (calls, closed) = translate(list, words);
        #[cfg(test)]
        let (calls, closed) = tests::translate(list, words);
        // What this thread retired in a batch goes before the list can be
        // submitted (a list's chunks may go to different threads).
        #[cfg(not(test))]
        crate::host::retire_flush();
        STATS[S_CALLS].fetch_add(calls, Relaxed);
        STATS[S_TRANSLATE_US].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        closed
    }

    /// A stream is translated (`handed`: one that was handed over).
    fn translated(&self, chunk: Vec<u64>, closed: bool, handed: bool) {
        let mut inner = held(&self.inner);
        if closed {
            let mut done = std::mem::take(&mut inner.kept);
            done.push(chunk);
            if handed {
                inner.translated += 1;
            }
            self.moved.notify_all();
            drop(inner);
            give_back(done);
            return;
        }
        inner.kept.push(chunk);
        if handed {
            inner.translated += 1;
            self.moved.notify_all();
        }
    }

    /// Waits until all handed over by now is translated: the microseconds
    /// waited (0 if nothing was left).
    fn caught_up(&self) -> u64 {
        let mut inner = held(&self.inner);
        let target = inner.handed;
        if inner.translated >= target {
            return 0;
        }
        let began = Instant::now();
        while inner.translated < target {
            inner = self.moved.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
        began.elapsed().as_micros() as u64
    }
}

impl Front {
    #[inline]
    fn put(&mut self, this: This, op: u64, args: &[u64]) {
        let timed = sampled();
        self.words.push(op | (args.len() as u64) << 16);
        self.words.extend_from_slice(args);
        self.after_put(this, timed);
    }

    /// [`Self::put`] of some words and then the bytes of some things.
    fn put_with(&mut self, this: This, op: u64, args: &[u64], blobs: &[&[u8]]) {
        let timed = sampled();
        let at = self.words.len();
        self.words.push(0);
        self.words.extend_from_slice(args);
        for blob in blobs {
            let from = self.words.len();
            self.words.resize(from + blob.len().div_ceil(8), 0);
            // SAFETY: the words just made hold the bytes; plain data.
            unsafe { std::ptr::copy_nonoverlapping(blob.as_ptr(), self.words.as_mut_ptr().add(from).cast(), blob.len()) };
        }
        let len = (self.words.len() - at - 1) as u64;
        self.words[at] = op | len << 16;
        self.after_put(this, timed);
    }

    #[inline]
    fn after_put(&mut self, this: This, timed: Option<Instant>) {
        if self.here {
            self.run_here(this);
        } else if self.words.len() >= CHUNK {
            self.hand_over(this);
        }
        if let Some(t) = timed {
            STATS[S_TITLE_SAMPLED_NS].fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
            STATS[S_TITLE_SAMPLES].fetch_add(1, Relaxed);
        }
    }

    /// Translates what was written just now, here ([`Self::here`]): nothing
    /// of the list is handed over nor being translated elsewhere.
    fn run_here(&mut self, this: This) {
        self.track.list.store(this as usize, Release);
        let words = std::mem::take(&mut self.words);
        let draw = words.first().is_some_and(|&w| {
            let op = w & 0xffff;
            op == Plain::DRAW as u64 || op == Plain::DRAW_INDEXED as u64 || op == Plain::EXECUTE_INDIRECT as u64
        });
        STATS[S_HERE_DRAWS].fetch_add(u64::from(draw), Relaxed);
        let closed = self.track.translate_counted(&words);
        self.track.translated(words, closed, false);
    }

    fn hand_over(&mut self, this: This) {
        if self.words.is_empty() {
            return;
        }
        self.track.list.store(this as usize, Release);
        let fresh = held(&WORDS).pop().unwrap_or_else(|| Vec::with_capacity(CHUNK + 256));
        let words = std::mem::replace(&mut self.words, fresh);
        STATS[S_CHUNKS].fetch_add(1, Relaxed);
        let schedule = {
            let mut inner = held(&self.track.inner);
            inner.chunks.push_back(words);
            inner.handed += 1;
            !std::mem::replace(&mut inner.scheduled, true)
        };
        if schedule {
            held(&READY).push_back(self.track.clone());
            WORK.notify_one();
        }
    }

    /// A pipeline is bound: whether one of the bake's ([`in_order`]).
    fn bound(&mut self, this: This, bakes: bool) {
        if bakes == self.here {
            return;
        }
        if !bakes {
            self.here = false;
            return;
        }
        self.hand_over(this);
        let began = Instant::now();
        if in_order() >= 2 {
            let live: Vec<Arc<Track>> = held(&LIVE).iter().filter_map(Weak::upgrade).collect();
            for other in live.iter().filter(|t| !Arc::ptr_eq(t, &self.track)) {
                other.caught_up();
            }
        }
        self.track.caught_up();
        STATS[S_BAKE_WAIT_US].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        self.here = true;
    }
}

/// Every 16th call of a thread is timed (for the title's microseconds a
/// call; timing each would cost a good part of what is measured).
#[inline]
fn sampled() -> Option<Instant> {
    thread_local! {
        static N: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        static CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    let n = N.with(|n| {
        let v = n.get().wrapping_add(1);
        n.set(v);
        v
    });
    if n % 16 == 0 {
        STATS[S_TITLE_CALLS].fetch_add(16, Relaxed);
        Some(Instant::now())
    } else {
        None
    }
}

/// Streams' memory to use again.
static WORDS: Mutex<Vec<Vec<u64>>> = Mutex::new(Vec::new());
/// Lists with words to translate.
static READY: Mutex<VecDeque<Arc<Track>>> = Mutex::new(VecDeque::new());
static WORK: Condvar = Condvar::new();
/// Every list's track, for [`Front::bound`] (some are gone).
static LIVE: Mutex<Vec<Weak<Track>>> = Mutex::new(Vec::new());
/// Threads started.
static THREADS: AtomicU64 = AtomicU64::new(0);

/// Since the last line of the log.
const S_TITLE_CALLS: usize = 0;
const S_TITLE_SAMPLES: usize = 1;
const S_TITLE_SAMPLED_NS: usize = 2;
const S_CHUNKS: usize = 3;
const S_CALLS: usize = 4;
const S_TRANSLATE_US: usize = 5;
const S_JOINS: usize = 6;
const S_JOINS_WAITED: usize = 7;
const S_JOIN_US: usize = 8;
const S_JOIN_MOST_US: usize = 9;
const S_HERE_DRAWS: usize = 10;
const S_BAKE_WAIT_US: usize = 11;
const S_RELEASE_US: usize = 12;
static STATS: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn give_back(streams: Vec<Vec<u64>>) {
    let mut words = held(&WORDS);
    for mut s in streams {
        if words.len() < 1024 && s.capacity() <= 16 * CHUNK {
            s.clear();
            words.push(s);
        }
    }
}

/// How many threads translate (`VICTORY_THIN_THREADS`, 1-32; 6 when unset:
/// the title's own threads take about ten of this processor's sixteen).
fn threads() -> usize {
    std::env::var("VICTORY_THIN_THREADS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(6usize).clamp(1, 32)
}

fn start() {
    let threads = threads();
    for i in 0..threads {
        let worker = move || loop {
            let track = {
                let mut ready = held(&READY);
                loop {
                    match ready.pop_front() {
                        Some(t) => break t,
                        None => ready = WORK.wait(ready).unwrap_or_else(|e| e.into_inner()),
                    }
                }
            };
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| track.run())).is_err() {
                crate::host::fail(format_args!("a thread that translates written-down list calls panicked"));
            }
        };
        match std::thread::Builder::new().name(format!("victory-thin-{i}")).spawn(worker) {
            Ok(_) => {
                THREADS.fetch_add(1, Relaxed);
            }
            Err(e) => tracing::warn!(error = %e, "a thread less to translate list calls"),
        }
    }
    tracing::info!(
        threads,
        bake = in_order(),
        "list calls are written down and translated by threads of ours (VICTORY_THIN=1)"
    );
}

#[inline]
fn front<'a>(this: This) -> &'a mut Front {
    // SAFETY: the title passes one of our lists; a list is recorded by one
    // thread at a time, and our threads never touch this field.
    unsafe { &mut (*this.cast_mut().cast::<List>()).thin }
}

/// Whether list `this` writes its calls down.
pub(super) fn written_down(this: This) -> bool {
    // SAFETY: one of our lists; the flag is set when it is made.
    !this.is_null() && wanted() && unsafe { (*this.cast::<List>()).thin.active }
}

/// Before the lists are submitted (or released): all written down of each
/// is translated. On the title's thread that submits.
pub(super) fn join(lists: &[This]) {
    for &this in lists {
        if !written_down(this) {
            continue;
        }
        let front = front(this);
        // The title closed the list before it submits it, which handed its
        // words over; whatever is left (a list not closed) goes now.
        front.hand_over(this);
        let waited = front.track.caught_up();
        STATS[S_JOINS].fetch_add(1, Relaxed);
        if waited > 0 {
            STATS[S_JOINS_WAITED].fetch_add(1, Relaxed);
            STATS[S_JOIN_US].fetch_add(waited, Relaxed);
            STATS[S_JOIN_MOST_US].fetch_max(waited, Relaxed);
        }
    }
}

/// Before a list is let go of (its last reference): all of it is
/// translated.
pub(super) fn join_release(this: This) {
    // SAFETY: one of our lists.
    if written_down(this) && unsafe { (*this.cast::<List>()).object.refs() } <= 1 {
        let began = Instant::now();
        let front = front(this);
        front.hand_over(this);
        front.track.caught_up();
        STATS[S_RELEASE_US].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
    }
}

/// For the frame line.
pub(crate) fn line(frames: f64) {
    if !wanted() || !on() {
        return;
    }
    let s: Vec<u64> = STATS.iter().map(|s| s.swap(0, Relaxed)).collect();
    let per = |v: u64| v as f64 / frames.max(1.0);
    let us_a_call = if s[S_TITLE_SAMPLES] > 0 { s[S_TITLE_SAMPLED_NS] as f64 / 1e3 / s[S_TITLE_SAMPLES] as f64 } else { 0.0 };
    tracing::info!(
        "written-down list calls per frame (VICTORY_THIN, {} threads): title {:.0} calls at {:.2} us each (sampled 1/16, ~{:.1} ms on the title's threads), \
         {:.1} chunks; our threads translated {:.0} calls in {:.1} ms (all threads); joins at submission {:.1}, {:.1} of them waited {:.2} ms \
         (longest since the last line {:.2} ms); joins at release {:.2} ms; bake draws at the call {:.2}, the title waited {:.2} ms before them",
        THREADS.load(Relaxed),
        per(s[S_TITLE_CALLS]),
        us_a_call,
        per(s[S_TITLE_CALLS]) * us_a_call / 1e3,
        per(s[S_CHUNKS]),
        per(s[S_CALLS]),
        per(s[S_TRANSLATE_US]) / 1e3,
        per(s[S_JOINS]),
        per(s[S_JOINS_WAITED]),
        per(s[S_JOIN_US]) / 1e3,
        s[S_JOIN_MOST_US] as f64 / 1e3,
        per(s[S_RELEASE_US]) / 1e3,
        per(s[S_HERE_DRAWS]),
        per(s[S_BAKE_WAIT_US]) / 1e3,
    );
}

/// An argument as a word.
trait Word: Copy {
    fn word(self) -> u64;
    fn unword(w: u64) -> Self;
}
macro_rules! words {
    ($($t:ty),*) => { $(impl Word for $t {
        #[inline]
        fn word(self) -> u64 { self as u64 }
        #[inline]
        fn unword(w: u64) -> Self { w as $t }
    })* };
}
words!(u32, i32, u64, This);
impl Word for f32 {
    #[inline]
    fn word(self) -> u64 {
        u64::from(self.to_bits())
    }
    #[inline]
    fn unword(w: u64) -> Self {
        f32::from_bits(w as u32)
    }
}

/// The methods whose arguments are all plain values: the one the title
/// calls, and the call made of it later.
macro_rules! plain {
    ($($op:ident $name:ident = $was:path, ($($a:ident: $t:ty),*);)*) => {
        #[allow(clippy::upper_case_acronyms, non_camel_case_types)]
        #[repr(u64)]
        enum Plain { $($op),* , END }
        $(extern "system" fn $name(this: This $(, $a: $t)*) {
            front(this).put(this, Plain::$op as u64, &[$(Word::word($a)),*]);
        })*
        /// Whether `op` was one of them; done on `list`.
        #[inline]
        fn run_plain(op: u64, list: This, w: &[u64]) -> bool {
            match op {
                $(n if n == Plain::$op as u64 => {
                    let mut words = w.iter();
                    $(let $a: $t = Word::unword(words.next().copied().unwrap_or(0));)*
                    let _ = words;
                    $was(list $(, $a)*);
                })*
                _ => return false,
            }
            true
        }
    };
}

plain! {
    TOPOLOGY topology = state::topology, (v: u32);
    STENCIL_REF stencil_ref = state::stencil_ref, (v: u32);
    DEPTH_BOUNDS depth_bounds = state::depth_bounds, (min: f32, max: f32);
    COMPUTE_TABLE compute_table = state::compute_table, (slot: u32, handle: u64);
    GRAPHICS_TABLE graphics_table = state::graphics_table, (slot: u32, handle: u64);
    COMPUTE_CONSTANT compute_constant = state::compute_constant, (slot: u32, value: u32, offset: u32);
    GRAPHICS_CONSTANT graphics_constant = state::graphics_constant, (slot: u32, value: u32, offset: u32);
    COMPUTE_VIEW compute_view = state::compute_cbv, (slot: u32, address: u64);
    GRAPHICS_VIEW graphics_view = state::graphics_cbv, (slot: u32, address: u64);
    SET_PIPELINE put_pipeline = super::set_pipeline, (pipeline: This);
    DRAW draw = state::draw, (vertices: u32, instances: u32, first: u32, first_instance: u32);
    DRAW_INDEXED draw_indexed = state::draw_indexed, (indices: u32, instances: u32, first: u32, base: i32, first_instance: u32);
    DISPATCH dispatch = state::dispatch, (x: u32, y: u32, z: u32);
    DISPATCH_X dispatch_x = super::dispatch_x, (x: u32, y: u32, z: u32, flags: u32);
    DISPATCH_MESH dispatch_mesh = state::dispatch_mesh, (x: u32, y: u32, z: u32);
    DISPATCH_MESH_X dispatch_mesh_x = state::dispatch_mesh_x, (x: u32, flags: u64, indirect: u64, payload: u64);
    COPY_BUFFER copy_buffer_region = super::copy_buffer_region, (dst: This, dst_offset: u64, src: This, src_offset: u64, len: u64);
    COPY_RESOURCE copy_resource = super::copy_resource, (dst: This, src: This);
    COPY_RESOURCE_X copy_resource_x = super::copy_resource_x, (dst: This, src: This, flags: u32);
    COPY_MEMORY copy_memory = super::copy_memory, (dst: u64, src: u64, len: u64, flags: u32);
    RESOLVE resolve = super::resolve, (dst: This, dst_sub: u32, src: This, src_sub: u32, format: u32);
    RESOLVE_QUERIES resolve_queries = super::resolve_queries, (heap: This, kind: u32, first: u32, count: u32, buffer: This, offset: u64);
    QUERY_MARK query_mark = super::query_mark, (heap: This, kind: u32, index: u32);
    EXECUTE_INDIRECT execute_indirect = super::execute_indirect, (signature: This, max: u32, arguments: This, offset: u64, count: This, count_offset: u64);
    WRITE32 write32 = super::write32, (address: u64, value: u32, flush: u32, flags: u32);
    WRITE64 write64 = super::write64, (address: u64, value: u64, flush: u32, flags: u32);
    WAIT_VALUE wait_value = super::wait_value, (address: u64, comparison: u32, reference: u64);
    WAIT_VALUE64 wait_value64 = super::wait_value64, (address: u64, comparison: u32, reference: u64);
    SYNC sync = super::sync, (flags: u32, control: u32, address: u64, size: u64);
}

const fn after(n: u64) -> u64 {
    Plain::END as u64 + n
}
const RESET: u64 = after(0);
const CLOSE: u64 = after(1);
const UPLOAD: u64 = after(2);
const BARRIER: u64 = after(3);
const BARRIER_GROUPS: u64 = after(4);
const VIEWPORTS: u64 = after(5);
const SCISSORS: u64 = after(6);
const BLEND_FACTOR: u64 = after(7);
const HEAPS: u64 = after(8);
const COMPUTE_CONSTANTS: u64 = after(9);
const GRAPHICS_CONSTANTS: u64 = after(10);
const INDEX_BUFFER: u64 = after(11);
const VERTEX_BUFFERS: u64 = after(12);
const TARGETS: u64 = after(13);
const CLEAR_RTV: u64 = after(14);
const CLEAR_DSV: u64 = after(15);
const COPY_TEXTURE: u64 = after(16);
/// Work of ours (`super::external`), boxed.
const EXTERNAL: u64 = after(17);

/// Writes down work of ours at this place of a title list's stream
/// ([`super::external`]); gives it back if the list is not written down.
pub(super) fn put_external(this: This, work: External) -> Result<(), External> {
    if !written_down(this) {
        return Err(work);
    }
    front(this).put(this, EXTERNAL, &[Box::into_raw(Box::new(work)) as u64]);
    Ok(())
}

/// The bytes of `count` things at `items` (none if null).
fn bytes_of<'a, T>(items: *const T, count: usize) -> &'a [u8] {
    if items.is_null() || count == 0 {
        return &[];
    }
    // SAFETY: the title passes `count` items.
    unsafe { std::slice::from_raw_parts(items.cast(), count * size_of::<T>()) }
}

/// Where the things are in a stream (null for none).
fn at<T>(w: &[u64], from: usize, count: usize) -> *const T {
    if count == 0 || from >= w.len() { std::ptr::null() } else { w[from..].as_ptr().cast() }
}

/// [`at`] where an empty array is not null.
fn at_or<T>(w: &[u64], from: usize) -> *const T {
    // SAFETY: at most one past the end.
    unsafe { w.as_ptr().add(from.min(w.len())).cast() }
}

/// A view's record as it is now (zeros for no view), so that its slot may be
/// written again: the copy stands for the handle.
fn record(handle: u64) -> [u64; RECORD] {
    let mut words = [0u64; RECORD];
    if handle != 0 {
        // SAFETY: a descriptor slot the title passes (slots are larger).
        unsafe { std::ptr::copy_nonoverlapping(handle as *const u8, words.as_mut_ptr().cast(), size_of::<RtvRecord>()) };
    }
    words
}
const RECORD: usize = size_of::<RtvRecord>().div_ceil(8);

extern "system" fn set_pipeline(this: This, pipeline: This) {
    // Before it is written down: the bind is the first call translated at
    // the call, or the first written down again ([`in_order`]).
    front(this).bound(this, bakes(pipeline));
    put_pipeline(this, pipeline);
}
extern "system" fn list_close(this: This) -> HRESULT {
    let front = front(this);
    front.put(this, CLOSE, &[]);
    front.hand_over(this);
    S_OK
}
extern "system" fn list_reset(this: This, allocator: This, pipeline: This) -> HRESULT {
    if allocator.is_null() {
        return E_INVALIDARG;
    }
    let front = front(this);
    // A new recording begins with no pipeline of the bake bound.
    front.here = false;
    front.bound(this, bakes(pipeline));
    front.put(this, RESET, &[pipeline as u64]);
    S_OK
}
extern "system" fn list_reset_x(this: This, allocator: This, pipeline: This, _flags: u32) -> HRESULT {
    list_reset(this, allocator, pipeline)
}
extern "system" fn allocate_upload(this: This, size: u64, alignment: u64) -> *mut u8 {
    let align = usize::try_from(alignment).unwrap_or(0).max(16);
    let Some(len) = usize::try_from(size).ok().and_then(|s| s.checked_add(align)) else {
        return std::ptr::null_mut();
    };
    if this.is_null() || !align.is_power_of_two() {
        return std::ptr::null_mut();
    }
    let mut block = vec![0u8; len];
    let start = block.as_mut_ptr();
    // SAFETY: the offset is below `align`, so `size` bytes fit after it.
    let place = unsafe { start.add(start.align_offset(align)) };
    // (Moving the vector keeps its heap block where it is.)
    front(this).put(this, UPLOAD, &[Box::into_raw(Box::new(block)) as u64]);
    place
}
extern "system" fn barrier(this: This, count: u32, barriers: *const Barrier) -> u32 {
    if !barriers.is_null() {
        front(this).put_with(this, BARRIER, &[u64::from(count)], &[bytes_of(barriers, count as usize)]);
    } else {
        // (Ends a run of indirect executions and closes batches as before.)
        front(this).put(this, BARRIER, &[0]);
    }
    0
}
extern "system" fn barrier_groups(this: This, count: u32, _groups: *const u8) {
    front(this).put(this, BARRIER_GROUPS, &[u64::from(count)]);
}
extern "system" fn viewports(this: This, count: u32, items: *const D3D12_VIEWPORT) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(this, VIEWPORTS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
extern "system" fn scissors(this: This, count: u32, items: *const RECT) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(this, SCISSORS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
extern "system" fn blend_factor(this: This, factor: *const [f32; 4]) {
    let given = !factor.is_null();
    front(this).put_with(this, BLEND_FACTOR, &[u64::from(given)], &[bytes_of(factor, usize::from(given))]);
}
extern "system" fn heaps(this: This, count: u32, items: *const This) {
    let count = if items.is_null() { 0 } else { count };
    front(this).put_with(this, HEAPS, &[u64::from(count)], &[bytes_of(items, count as usize)]);
}
fn constants(this: This, op: u64, slot: u32, count: u32, values: *const u32, offset: u32) {
    let count = if values.is_null() { 0 } else { count };
    front(this).put_with(
        this,
        op,
        &[u64::from(slot) | u64::from(offset) << 32, u64::from(count)],
        &[bytes_of(values, count as usize)],
    );
}
extern "system" fn compute_constants(this: This, slot: u32, count: u32, values: *const u32, offset: u32) {
    constants(this, COMPUTE_CONSTANTS, slot, count, values, offset);
}
extern "system" fn graphics_constants(this: This, slot: u32, count: u32, values: *const u32, offset: u32) {
    constants(this, GRAPHICS_CONSTANTS, slot, count, values, offset);
}
extern "system" fn index_buffer(this: This, view: *const IndexView) {
    let given = !view.is_null();
    front(this).put_with(this, INDEX_BUFFER, &[u64::from(given)], &[bytes_of(view, usize::from(given))]);
}
extern "system" fn vertex_buffers(this: This, start: u32, count: u32, views: *const VertexView) {
    let given = !views.is_null();
    front(this).put_with(
        this,
        VERTEX_BUFFERS,
        &[u64::from(start) | u64::from(count) << 32, u64::from(given)],
        &[bytes_of(views, if given { count as usize } else { 0 })],
    );
}
extern "system" fn targets(this: This, count: u32, handles: *const u64, one_range: i32, depth: *const u64) {
    let count = if handles.is_null() { 0 } else { (count as usize).min(8) };
    // SAFETY: the title passes a handle or null.
    let depth = unsafe { depth.as_ref() }.copied().unwrap_or(0);
    let mut records = [0u64; RECORD * 9];
    let mut present = 0u64;
    for i in 0..count {
        // SAFETY: the title passes `count` handles, or the first of a range
        // of views of 128 bytes.
        let handle = unsafe { if one_range != 0 { *handles + 128 * i as u64 } else { *handles.add(i) } };
        present |= u64::from(handle != 0) << i;
        records[i * RECORD..(i + 1) * RECORD].copy_from_slice(&record(handle));
    }
    records[count * RECORD..(count + 1) * RECORD].copy_from_slice(&record(depth));
    let records = &records[..(count + 1) * RECORD];
    front(this).put_with(
        this,
        TARGETS,
        &[count as u64, present, u64::from(depth != 0)],
        &[bytes_of(records.as_ptr(), records.len())],
    );
}
extern "system" fn clear_rtv(this: This, handle: u64, color: *const [f32; 4], count: u32, rects: *const Rect) {
    if handle == 0 || color.is_null() {
        return;
    }
    let count = if rects.is_null() { 0 } else { count };
    let view = record(handle);
    front(this).put_with(
        this,
        CLEAR_RTV,
        &[u64::from(count)],
        &[bytes_of(view.as_ptr(), RECORD), bytes_of(color, 1), bytes_of(rects, count as usize)],
    );
}
extern "system" fn clear_dsv(this: This, handle: u64, flags: u32, depth: f32, stencil: u8, count: u32, rects: *const Rect) {
    if handle == 0 {
        return;
    }
    let count = if rects.is_null() { 0 } else { count };
    let view = record(handle);
    front(this).put_with(
        this,
        CLEAR_DSV,
        &[u64::from(count), u64::from(flags) | u64::from(stencil) << 32, Word::word(depth)],
        &[bytes_of(view.as_ptr(), RECORD), bytes_of(rects, count as usize)],
    );
}
extern "system" fn copy_texture_region(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    source_box: *const [u32; 6],
) {
    if dst.is_null() || src.is_null() {
        return;
    }
    let boxed = !source_box.is_null();
    front(this).put_with(
        this,
        COPY_TEXTURE,
        &[u64::from(x) | u64::from(y) << 32, u64::from(z) | u64::from(boxed) << 32],
        &[bytes_of(dst, 1), bytes_of(src, 1), bytes_of(source_box, usize::from(boxed))],
    );
}
#[allow(clippy::too_many_arguments)] // the method's own arguments
extern "system" fn copy_texture_region_x(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    source_box: *const [u32; 6],
    _flags: u32,
) {
    copy_texture_region(this, dst, x, y, z, src, source_box);
}

/// Makes the calls of a stream on `list`: how many, and whether the last one
/// closed it.
#[cfg_attr(test, allow(dead_code))]
fn translate(list: This, stream: &[u64]) -> (u64, bool) {
    let (mut i, mut calls, mut closed) = (0, 0, false);
    while i < stream.len() {
        let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
        let w = &stream[i + 1..i + 1 + len];
        i += 1 + len;
        calls += 1;
        if run_plain(op, list, w) {
            continue;
        }
        let n = w.first().map_or(0, |&n| n as usize);
        match op {
            UPLOAD => {
                // SAFETY: made by `allocate_upload`, named once.
                let block = *unsafe { Box::from_raw(w[0] as *mut Vec<u8>) };
                // SAFETY: one of our lists.
                let uploads = unsafe { &(*list.cast::<List>()).uploads };
                held(uploads).push(block);
            }
            EXTERNAL => {
                // SAFETY: made by `put_external`, named once.
                let work = *unsafe { Box::from_raw(w[0] as *mut External) };
                super::run_external(list, work);
            }
            RESET => {
                // (Only whether there is an allocator is looked at.)
                let allocator: This = std::ptr::NonNull::<Object>::dangling().as_ptr().cast_const();
                super::reset(list, allocator, w[0] as This);
            }
            CLOSE => {
                super::close(list);
                closed = true;
            }
            BARRIER => {
                if n == 0 {
                    super::barrier(list, 0, std::ptr::null());
                } else {
                    super::barrier(list, n as u32, at_or(w, 1));
                }
            }
            BARRIER_GROUPS => super::barrier_groups(list, n as u32, std::ptr::null()),
            VIEWPORTS => state::viewports(list, n as u32, at(w, 1, n)),
            SCISSORS => state::scissors(list, n as u32, at(w, 1, n)),
            BLEND_FACTOR => state::blend_factor(list, at(w, 1, n)),
            HEAPS => state::heaps(list, n as u32, at(w, 1, n)),
            COMPUTE_CONSTANTS => {
                state::compute_constants(list, w[0] as u32, w[1] as u32, at(w, 2, w[1] as usize), (w[0] >> 32) as u32)
            }
            GRAPHICS_CONSTANTS => {
                state::graphics_constants(list, w[0] as u32, w[1] as u32, at(w, 2, w[1] as usize), (w[0] >> 32) as u32)
            }
            INDEX_BUFFER => state::index_buffer(list, at(w, 1, n)),
            VERTEX_BUFFERS => {
                let views = if w[1] != 0 { at_or(w, 2) } else { std::ptr::null() };
                state::vertex_buffers(list, w[0] as u32, (w[0] >> 32) as u32, views);
            }
            TARGETS => {
                let mut handles = [0u64; 8];
                // The copies of the views stand for the handles (the stream
                // lives until the list's close is translated).
                let place = |k: usize| w[3 + k * RECORD..].as_ptr() as u64;
                for (k, h) in handles.iter_mut().enumerate().take(n) {
                    if w[1] >> k & 1 != 0 {
                        *h = place(k);
                    }
                }
                let depth = if w[2] != 0 { place(n) } else { 0 };
                state::targets(list, n as u32, handles.as_ptr(), 0, &depth);
            }
            CLEAR_RTV => {
                super::clear_rtv(list, w[1..].as_ptr() as u64, at_or(w, 1 + RECORD), n as u32, at(w, 1 + RECORD + 2, n));
            }
            CLEAR_DSV => {
                super::clear_dsv(
                    list,
                    w[3..].as_ptr() as u64,
                    w[1] as u32,
                    Word::unword(w[2]),
                    (w[1] >> 32) as u8,
                    n as u32,
                    at(w, 3 + RECORD, n),
                );
            }
            COPY_TEXTURE => {
                let step = size_of::<CopyLocation>().div_ceil(8);
                let boxed = (w[1] >> 32) as usize;
                super::copy_texture_region(
                    list,
                    at_or(w, 2),
                    w[0] as u32,
                    (w[0] >> 32) as u32,
                    w[1] as u32,
                    at_or(w, 2 + step),
                    at(w, 2 + 2 * step, boxed),
                );
            }
            _ => {}
        }
    }
    (calls, closed)
}

/// The table of a list whose calls are written down: that of the others with
/// the methods that record replaced (slots as in [`super::METHODS`]).
pub(super) const fn table(newer: bool) -> [*const (); 160] {
    let mut f = super::list_table(newer);
    let mut i = 0;
    while i < MINE.len() {
        let (slot, method) = MINE[i];
        f[if newer { newer_slot(slot) } else { slot }] = method;
        i += 1;
    }
    if newer {
        f[146] = barrier_groups as *const ();
        f[148] = allocate_upload as *const ();
    }
    f
}

const MINE: [(usize, *const ()); 52] = [
    (9, list_close as *const ()),
    (10, list_reset as *const ()),
    (12, draw as *const ()),
    (13, draw_indexed as *const ()),
    (14, dispatch as *const ()),
    (15, copy_buffer_region as *const ()),
    (16, copy_texture_region as *const ()),
    (17, copy_resource as *const ()),
    (19, resolve as *const ()),
    (20, topology as *const ()),
    (21, viewports as *const ()),
    (22, scissors as *const ()),
    (23, blend_factor as *const ()),
    (24, stencil_ref as *const ()),
    (25, set_pipeline as *const ()),
    (26, barrier as *const ()),
    (28, query_mark as *const ()),
    (29, query_mark as *const ()),
    (30, resolve_queries as *const ()),
    (32, heaps as *const ()),
    (35, compute_table as *const ()),
    (36, graphics_table as *const ()),
    (37, compute_constant as *const ()),
    (38, graphics_constant as *const ()),
    (39, compute_constants as *const ()),
    (40, graphics_constants as *const ()),
    (41, compute_view as *const ()),
    (42, graphics_view as *const ()),
    (43, compute_view as *const ()),
    (44, graphics_view as *const ()),
    (45, compute_view as *const ()),
    (46, graphics_view as *const ()),
    (47, index_buffer as *const ()),
    (48, vertex_buffers as *const ()),
    (50, targets as *const ()),
    (51, clear_dsv as *const ()),
    (52, clear_rtv as *const ()),
    (59, execute_indirect as *const ()),
    (60, copy_memory as *const ()),
    (68, depth_bounds as *const ()),
    (69, write32 as *const ()),
    (70, write64 as *const ()),
    (71, wait_value as *const ()),
    (72, wait_value64 as *const ()),
    (78, dispatch_x as *const ()),
    (83, copy_texture_region_x as *const ()),
    (84, copy_resource_x as *const ()),
    (98, dispatch_mesh_x as *const ()),
    (127, dispatch_mesh as *const ()),
    (129, sync as *const ()),
    (130, sync as *const ()),
    (137, list_reset_x as *const ()),
];

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A pipeline that stands for one of the bake's.
    pub(super) const BAKE: This = 0xbace0 as This;

    thread_local! {
        static SEEN: std::cell::RefCell<Vec<(u64, Vec<u64>)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    static TRANSLATED: Mutex<Vec<(usize, u64, Vec<u64>)>> = Mutex::new(Vec::new());

    /// The tests' translation: notes each packet (op, words) by list.
    pub(super) fn translate(list: This, stream: &[u64]) -> (u64, bool) {
        let (mut i, mut calls, mut closed) = (0, 0, false);
        while i < stream.len() {
            let (op, len) = (stream[i] & 0xffff, (stream[i] >> 16) as usize);
            let w = stream[i + 1..i + 1 + len].to_vec();
            i += 1 + len;
            calls += 1;
            closed |= op == CLOSE;
            held(&TRANSLATED).push((list as usize, op, w));
        }
        let _ = &SEEN;
        (calls, closed)
    }

    fn fresh() -> Front {
        Front { active: true, words: Vec::new(), track: Arc::new(Track::default()), here: false }
    }

    #[test]
    fn packets_round_trip_with_their_blobs() {
        let mut f = fresh();
        let list = 0x1000 as This;
        let values = [1u32, 2, 3];
        f.put_with(list, COMPUTE_CONSTANTS, &[7 | 4 << 32, 3], &[bytes_of(values.as_ptr(), 3)]);
        f.put(list, Plain::DRAW as u64, &[10, 1, 0, 0]);
        let (op, len) = (f.words[0] & 0xffff, (f.words[0] >> 16) as usize);
        assert_eq!(op, COMPUTE_CONSTANTS);
        // Two argument words, then 12 bytes in two words.
        assert_eq!(len, 4);
        let w = &f.words[1..1 + len];
        // SAFETY: three u32s were written there.
        let read = unsafe { std::slice::from_raw_parts(at::<u32>(w, 2, 3), 3) };
        assert_eq!(read, &values);
        assert_eq!(f.words[1 + len] & 0xffff, Plain::DRAW as u64);
    }

    #[test]
    fn plain_words_keep_their_values() {
        assert_eq!(<i32 as Word>::unword((-5i32).word()), -5);
        assert_eq!(<f32 as Word>::unword(1.5f32.word()), 1.5);
        assert_eq!(<u64 as Word>::unword(u64::MAX.word()), u64::MAX);
    }

    #[test]
    fn a_track_translates_its_chunks_in_order_and_joins() {
        let list = 0x2000 as This;
        let mut f = fresh();
        for k in 0..3000u64 {
            f.put(list, Plain::DISPATCH as u64, &[k, 1, 1]);
        }
        f.put(list, CLOSE, &[]);
        f.hand_over(list);
        // Our threads, as `start` makes them, but just two and joined here.
        let workers: Vec<_> = (0..2)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..200 {
                        let next = held(&READY).pop_front();
                        match next {
                            Some(t) => t.run(),
                            None => std::thread::yield_now(),
                        }
                    }
                })
            })
            .collect();
        f.track.caught_up();
        for w in workers {
            let _ = w.join();
        }
        let seen: Vec<(u64, Vec<u64>)> =
            held(&TRANSLATED).iter().filter(|(l, ..)| *l == list as usize).map(|(_, op, w)| (*op, w.clone())).collect();
        assert_eq!(seen.len(), 3001);
        for (k, (op, w)) in seen.iter().take(3000).enumerate() {
            assert_eq!(*op, Plain::DISPATCH as u64);
            assert_eq!(w[0], k as u64);
        }
        assert_eq!(seen[3000].0, CLOSE);
        let inner = held(&f.track.inner);
        assert_eq!(inner.handed, inner.translated);
        // Kept chunks went back at the close.
        assert!(inner.kept.is_empty());
    }

    #[test]
    fn calls_after_a_bake_bind_are_translated_at_the_call() {
        let list = 0x3000 as This;
        let mut f = fresh();
        f.bound(list, true);
        assert!(f.here && f.words.is_empty());
        f.put(list, Plain::DRAW as u64, &[4, 1, 0, 0]);
        assert!(f.words.is_empty());
        f.bound(list, false);
        f.put(list, Plain::DRAW as u64, &[5, 1, 0, 0]);
        assert_eq!(f.words.len(), 5);
        let _ = bakes(BAKE);
    }
}
