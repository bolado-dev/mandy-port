//! What becomes of the host copies of textures the title fills: how long
//! after a copy is let go it is made again, how long a slot written with a
//! view waits before it shows its texture, what the sweep finds, and where
//! the card's memory is (plan `texturas-8gb.md`, P0 and 4b).
//!
//! Counting only: `VICTORY_TEXTURE_CHURN=1` (off by default) turns the
//! counters on, `VICTORY_CARD_CENSUS=1` the card's census. A line each,
//! with the memory lines (`copystat.rs`). The counters of the eviction by
//! age (`resource.rs` `let_go_lru`) are kept here too and printed whenever
//! it is on.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether the churn counters are on (`VICTORY_TEXTURE_CHURN=1`).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_TEXTURE_CHURN").is_some_and(|v| v == "1"))
}

/// Whether the card's census is printed (`VICTORY_CARD_CENSUS=1`).
#[cfg(feature = "diagnostics")]
pub(crate) fn census_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_CARD_CENSUS").is_some_and(|v| v == "1"))
}

/// The upper ends, in seconds, of the classes of time between letting a
/// copy go and making it again (the last class has none).
pub(crate) const GAP_SECONDS: [u64; 4] = [2, 5, 15, 60];

/// The class of a gap of `ms` milliseconds: under 2, 5, 15, 60 s, or more.
pub(crate) fn gap_bucket(ms: u64) -> usize {
    GAP_SECONDS.iter().position(|&s| ms < s * 1000).unwrap_or(GAP_SECONDS.len())
}

/// The upper ends, in milliseconds, of the classes of a slot's wait (the
/// last class has none).
pub(crate) const WAIT_MS: [u64; 11] = [16, 33, 66, 133, 250, 500, 1000, 2000, 4000, 8000, 16000];

/// The class of a wait of `ms` milliseconds.
pub(crate) fn wait_bucket(ms: u64) -> usize {
    WAIT_MS.iter().position(|&end| ms < end).unwrap_or(WAIT_MS.len())
}

/// The wait under which a share `percent` of the counts in `classes` lies:
/// the upper end of its class (the last class: `u64::MAX`). 0 without
/// counts.
pub(crate) fn wait_percentile(classes: &[u64], percent: u64) -> u64 {
    let all: u64 = classes.iter().sum();
    if all == 0 {
        return 0;
    }
    let want = (all * percent).div_ceil(100).max(1);
    let mut seen = 0;
    for (i, &n) in classes.iter().enumerate() {
        seen += n;
        if seen >= want {
            return WAIT_MS.get(i).copied().unwrap_or(u64::MAX);
        }
    }
    u64::MAX
}

/// Made again: per gap class, copies and bytes.
static GAP: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
/// Let go: by the idle time applied (the long keep with room, the short
/// one under pressure, the eviction by age): copies and bytes each.
static LET_GO: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
/// Let go and sampled (one in sixteen): first page readable, not readable;
/// made again and sampled: the same first 4 KiB, other, not readable.
static SAMPLED: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// Slot waits, per class: with room, then refused for lack of it.
static WAITS: [[AtomicU64; 12]; 2] = [const { [const { AtomicU64::new(0) }; 12] }; 2];
/// The longest wait of each kind.
static WAIT_MOST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Slots made null waiting for a texture's host copy: in all, of them of
/// textures whose copy was let go before.
static NULL_WAITS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Microseconds and counts: making a host texture, staging and recording an
/// upload of the pass, letting a copy go (taking it out and retiring it).
static TOOK: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
/// The sweep's candidates since the last line: looked at, held by a slot or
/// a list, too young, let go.
static SWEPT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The stages of [`took`].
#[derive(Clone, Copy)]
pub(crate) enum Stage {
    Make = 0,
    Upload = 1,
    LetGo = 2,
}

pub(crate) fn took(stage: Stage, us: u64) {
    let i = stage as usize * 2;
    TOOK[i].fetch_add(us, Relaxed);
    TOOK[i + 1].fetch_add(1, Relaxed);
}

/// The sweep looked at `looked` candidates: `held` were held by a slot or a
/// list, `young` used too lately, `went` let go.
pub(crate) fn swept(looked: u64, held: u64, young: u64, went: u64) {
    for (count, n) in SWEPT.iter().zip([looked, held, young, went]) {
        count.fetch_add(n, Relaxed);
    }
}

/// What the eviction by age did since the start: passes, passes asked for
/// by a refusal, candidates, copies let go and their bytes, bytes needed,
/// bytes it fell short by (held by slots or lists), and in observe mode the
/// copies and bytes it would have let go.
pub(crate) static LRU: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
/// The last pass: pressure before (MB), after (MB, as estimated), pending
/// (MB retired and not yet seen go), and the low and high lines (MB).
pub(crate) static LRU_LAST: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// A sample of a copy let go: when (ms), and the hash of its first 4 KiB.
static SAMPLES: Mutex<Option<std::collections::HashMap<usize, (u64, u64)>>> = Mutex::new(None);
/// Samples taken in the sweep under way (bounded, as each asks the kernel).
static SAMPLED_NOW: AtomicU64 = AtomicU64::new(0);
/// Copies let go so far, for the one-in-sixteen sample.
static LET_GO_SEEN: AtomicU64 = AtomicU64::new(0);

/// The hash of the first 4 KiB of title memory at `at`, if they can be
/// read whole (read by the kernel: a page that is not there fails the
/// read, never reads as zeros).
fn first_page(at: u64) -> Option<u64> {
    let mut page = [0u8; 4096];
    if at == 0 || !crate::host::read_into(at as *const u8, &mut page) {
        return None;
    }
    let hash = blake3::hash(&page);
    let mut first = [0u8; 8];
    first.copy_from_slice(&hash.as_bytes()[..8]);
    Some(u64::from_le_bytes(first))
}

/// A new sweep begins: its samples are counted from 0.
pub(crate) fn sweep_begins() {
    SAMPLED_NOW.store(0, Relaxed);
}

/// The copy of title texture `texture` (title memory at `memory`) was let
/// go, `bytes` of the card's; `kind`: 0 the long keep with room, 1 the
/// short one under pressure, 2 the eviction by age.
pub(crate) fn let_go(texture: usize, memory: u64, bytes: u64, kind: usize) {
    LET_GO[kind * 2].fetch_add(1, Relaxed);
    LET_GO[kind * 2 + 1].fetch_add(bytes, Relaxed);
    if !LET_GO_SEEN.fetch_add(1, Relaxed).is_multiple_of(16) || SAMPLED_NOW.fetch_add(1, Relaxed) >= 256 {
        return;
    }
    match first_page(memory) {
        Some(print) => {
            SAMPLED[0].fetch_add(1, Relaxed);
            let mut samples = SAMPLES.lock().unwrap_or_else(|e| e.into_inner());
            let samples = samples.get_or_insert_with(Default::default);
            if samples.len() < 1 << 16 {
                samples.insert(texture, (crate::host::now_ms(), print));
            }
        }
        None => {
            SAMPLED[1].fetch_add(1, Relaxed);
        }
    }
}

/// The copy of title texture `texture` (title memory at `memory`, `bytes`
/// now) was made again, `gap_ms` after it was let go.
pub(crate) fn made_again(texture: usize, memory: u64, bytes: u64, gap_ms: u64) {
    let class = gap_bucket(gap_ms);
    GAP[class * 2].fetch_add(1, Relaxed);
    GAP[class * 2 + 1].fetch_add(bytes, Relaxed);
    let sample = SAMPLES.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|s| s.remove(&texture));
    if let Some((_, print)) = sample {
        match first_page(memory) {
            Some(now) if now == print => SAMPLED[2].fetch_add(1, Relaxed),
            Some(_) => SAMPLED[3].fetch_add(1, Relaxed),
            None => SAMPLED[4].fetch_add(1, Relaxed),
        };
    }
}

/// A slot showed its texture `ms` after the title wrote it; `refused`: it
/// was held back for lack of room on the way.
pub(crate) fn slot_shown(ms: u64, refused: bool) {
    let kind = usize::from(refused);
    WAITS[kind][wait_bucket(ms)].fetch_add(1, Relaxed);
    WAIT_MOST[kind].fetch_max(ms, Relaxed);
}

/// A slot was made null to wait for its texture's host copy; `gone`: that
/// texture had one before, let go.
pub(crate) fn null_wait(gone: bool) {
    NULL_WAITS[0].fetch_add(1, Relaxed);
    NULL_WAITS[1].fetch_add(u64::from(gone), Relaxed);
}

#[cfg(feature = "diagnostics")]
fn mb(bytes: u64) -> u64 {
    bytes >> 20
}

/// The lines, with the memory lines.
#[cfg(feature = "diagnostics")]
pub(crate) fn log() {
    if on() {
        log_churn();
    }
    if crate::resource::lru_mode() != 0 {
        let l: Vec<u64> = LRU.iter().map(|a| a.load(Relaxed)).collect();
        let last: Vec<u64> = LRU_LAST.iter().map(|a| a.load(Relaxed)).collect();
        tracing::info!(
            "texture lru: mode {}; {} passes ({} asked for by a refusal), {} candidates, {} let go {} MB, needed {} MB in all, short by {} MB \
             (held by slots or lists); observe: would have let go {} copies {} MB; last pass: pressure {} MB before, {} MB after, {} MB pending, \
             lines {} / {} MB",
            if crate::resource::lru_mode() == 1 { "on" } else { "observe" },
            l[0],
            l[1],
            l[2],
            l[3],
            mb(l[4]),
            mb(l[5]),
            mb(l[6]),
            l[7],
            mb(l[8]),
            last[0],
            last[1],
            last[2],
            last[3],
            last[4],
        );
    }
    if census_on() {
        log_census();
    }
    crate::tails::log();
    stream_line();
}

/// What the "texture stream" line counted at the line before: the frame,
/// the moment (ms), uploads and their bytes, copies let go and their
/// bytes, made again and their bytes.
static STREAM_MARK: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// One line of the texture flow, with the memory lines: the queue (slots,
/// due, of them sampled lately, the oldest due's frames), uploads a frame
/// (and the most in one frame), copies let go and made again a minute, the
/// slots released (`VICTORY_TEXTURE_UNSLOT`), the copies kept as sampled
/// (`VICTORY_TEXTURE_KEEP_SAMPLED_MS`), and the card's memory by kind.
#[cfg(feature = "diagnostics")]
fn stream_line() {
    use crate::draw::{HEAP_TEXTURE_BYTES, HEAP_TEXTURE_FRAME_MOST, HEAP_TEXTURES, HEAP_TEXTURES_QUEUE};
    use crate::resource::{HOST_TEXTURES, KINDS, LRU_KEPT_SAMPLED, UNSLOTTED};
    let frame = crate::frame::current();
    let now = crate::host::now_ms();
    let counts = [
        frame,
        now,
        HEAP_TEXTURES.load(Relaxed),
        HEAP_TEXTURE_BYTES.load(Relaxed),
        KINDS[2].load(Relaxed),
        KINDS[3].load(Relaxed),
        KINDS[4].load(Relaxed),
        KINDS[5].load(Relaxed),
    ];
    let then: Vec<u64> = STREAM_MARK.iter().zip(counts).map(|(m, c)| m.swap(c, Relaxed)).collect();
    if then[0] == 0 {
        return;
    }
    let d = |i: usize| counts[i].saturating_sub(then[i]);
    let frames = d(0).max(1) as f64;
    let minutes = (d(1).max(1) as f64) / 60_000.0;
    let q: Vec<u64> = HEAP_TEXTURES_QUEUE.iter().map(|a| a.load(Relaxed)).collect();
    let most = HEAP_TEXTURE_FRAME_MOST.swap(0, Relaxed);
    let u: Vec<u64> = UNSLOTTED.iter().map(|a| a.load(Relaxed)).collect();
    let memory = crate::host::host().and_then(|h| h.video_memory());
    let (budget, used) = memory.map_or((0, 0), |m| (m[0], m[1]));
    let filled = KINDS[1].load(Relaxed);
    let tiles = crate::tiles::given_total();
    let host_own = HOST_TEXTURES[1].load(Relaxed).saturating_sub(filled);
    let buffers = crate::shadow::card_census()[0];
    let (pool, _) = crate::zerocopy::card_and_pc();
    let known = filled + tiles + host_own + buffers + pool;
    tracing::info!(
        "texture stream: queue {} slots, {} due ({} sampled lately), oldest due written {} frames ago; uploads {:.1} a frame, {:.1} MB a frame          (most {} MB in one frame), over {} frames; let go {:.0} a minute ({:.0} MB), made again {:.0} a minute ({:.0} MB);          eviction passed over {} copies as sampled lately (VICTORY_TEXTURE_KEEP_SAMPLED_MS); slots released {} in {} passes, of {} textures,          {} MB, {} ms in all (VICTORY_TEXTURE_UNSLOT); the card: {} MB in use of {} MB: textures the title fills {} MB + their tiles {} MB,          the host's own textures (targets) {} MB, card copies of buffers {} MB, zero-copy pools {} MB, the rest {} MB",
        q[0],
        q[1],
        crate::texuse::wanted_now(),
        q[4],
        d(2) as f64 / frames,
        d(3) as f64 / frames / 1048576.0,
        mb(most),
        d(0),
        d(4) as f64 / minutes,
        d(5) as f64 / minutes / 1048576.0,
        d(6) as f64 / minutes,
        d(7) as f64 / minutes / 1048576.0,
        LRU_KEPT_SAMPLED.load(Relaxed),
        u[1],
        u[0],
        u[2],
        mb(u[3]),
        u[4] / 1000,
        mb(used),
        mb(budget),
        mb(filled),
        mb(tiles),
        mb(host_own),
        mb(buffers),
        mb(pool),
        mb(used.saturating_sub(known)),
    );
    // Since the start: why copies made again had gone; what the switches
    // against black and recreated textures did.
    let r: Vec<u64> = crate::resource::REMADE.iter().map(|a| a.load(Relaxed)).collect();
    let rs: Vec<u64> = crate::resource::ROOM_SAMPLED.iter().map(|a| a.load(Relaxed)).collect();
    tracing::info!(
        "texture stream, why: copies made again since the start by why they went: {} their memory unmapped then, {} mapped and never \
         seen sampled by index (drawn through tables, or not at all), {} sampled before but not within 5 s, {} sampled within 5 s; \
         {} of all within 15 s of going; {} let go by the eviction by age, {} by the sweep's keep; {} used by a draw or an upload \
         within 5 s before going; eviction passed over {} copies as drawn lately (VICTORY_LRU_DRAWN_AGE); room for sampled slots \
         (VICTORY_ROOM_SAMPLED): {} made past the queue's line, {} held past the hard line ({} MB asked of the eviction), {} uploads \
         of copies made level by level given tiles past the line; full-card uploads given their smallest levels' tiles \
         (VICTORY_TILES_TAIL_ALWAYS): {}",
        r[0],
        r[1],
        r[2],
        r[3],
        r[4],
        r[5],
        r[6],
        r[7],
        crate::resource::LRU_KEPT_DRAWN.load(Relaxed),
        rs[0],
        rs[1],
        mb(rs[2]),
        rs[3],
        crate::tiles::TAIL_ALWAYS[0].load(Relaxed),
    );
}

#[cfg(feature = "diagnostics")]
fn log_churn() {
    let gap: Vec<u64> = GAP.iter().map(|a| a.load(Relaxed)).collect();
    let gaps = (0..5)
        .map(|i| {
            let name = match i {
                0 => "<2 s".to_string(),
                4 => ">=60 s".to_string(),
                _ => format!("<{} s", GAP_SECONDS[i]),
            };
            format!("{name} {} ({} MB)", gap[i * 2], mb(gap[i * 2 + 1]))
        })
        .collect::<Vec<_>>()
        .join(", ");
    let went: Vec<u64> = LET_GO.iter().map(|a| a.load(Relaxed)).collect();
    let s: Vec<u64> = SAMPLED.iter().map(|a| a.load(Relaxed)).collect();
    let waits = |kind: usize| {
        let classes: Vec<u64> = WAITS[kind].iter().map(|a| a.load(Relaxed)).collect();
        let shown = |ms: u64| if ms == u64::MAX { ">16000".to_string() } else { format!("{ms}") };
        format!(
            "{} slots, p50 {} ms, p90 {} ms, most {} ms",
            classes.iter().sum::<u64>(),
            shown(wait_percentile(&classes, 50)),
            shown(wait_percentile(&classes, 90)),
            WAIT_MOST[kind].load(Relaxed)
        )
    };
    let t: Vec<u64> = TOOK.iter().map(|a| a.load(Relaxed)).collect();
    let per = |i: usize| if t[i + 1] == 0 { 0.0 } else { t[i] as f64 / t[i + 1] as f64 };
    let swept: Vec<u64> = SWEPT.iter().map(|a| a.swap(0, Relaxed)).collect();
    let sizes = crate::resource::copy_sizes();
    let size_names = ["<=64 KiB", "<=256 KiB", "<=1 MiB", "<=4 MiB", ">4 MiB"];
    let sizes = size_names
        .iter()
        .zip(sizes)
        .map(|(name, [n, host, own])| format!("{name} {n} ({} MB on the card, {} MB of their own)", mb(host), mb(own)))
        .collect::<Vec<_>>()
        .join(", ");
    tracing::info!(
        "texture churn: made again after being let go, by the time between: {gaps}; let go since the start: {} with room (long keep) {} MB, \
         {} under pressure (short keep) {} MB, {} by the eviction by age {} MB; sampled at let go: {} with their first page there, {} without; \
         sampled when made again: {} the same first 4 KiB, {} other, {} not readable; slot waits from the title's write to the slot \
         showing its texture: with room {}; refused for lack of room on the way {}; slots made null waiting for a host copy: {} ({} of \
         textures let go before); microseconds each: making a host texture {:.0} ({}), staging and recording an upload {:.0} ({}), letting \
         a copy go {:.0} ({}); the sweep since the last line: {} looked at, {} held by a slot or a list, {} used too lately, {} let go; \
         host copies alive by size: {sizes}",
        went[0],
        mb(went[1]),
        went[2],
        mb(went[3]),
        went[4],
        mb(went[5]),
        s[0],
        s[1],
        s[2],
        s[3],
        s[4],
        waits(0),
        waits(1),
        NULL_WAITS[0].load(Relaxed),
        NULL_WAITS[1].load(Relaxed),
        per(0),
        t[1],
        per(2),
        t[3],
        per(4),
        t[5],
        swept[0],
        swept[1],
        swept[2],
        swept[3],
    );
    // Samples of copies never made again are forgotten after two minutes.
    let now = crate::host::now_ms();
    if let Some(samples) = SAMPLES.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        samples.retain(|_, (at, _)| now.saturating_sub(*at) < 120_000);
    }
}

/// The card's census: where its memory in use is, by what this layer
/// counts, and what is left unexplained.
#[cfg(feature = "diagnostics")]
fn log_census() {
    let Some([budget, used, ..]) = crate::host::host().and_then(|h| h.video_memory()) else {
        return;
    };
    let host_textures = crate::resource::HOST_TEXTURES[1].load(Relaxed);
    let filled = crate::resource::KINDS[1].load(Relaxed);
    let tiles_given = crate::tiles::given_total();
    let tiles_pool = crate::tiles::pool_bytes();
    let [buffers, before, refused, limit] = crate::shadow::card_census();
    let kept_buffers = crate::resource::buffers_room_kept();
    let kept_targets = crate::resource::targets_room_kept(budget);
    let known = host_textures + tiles_pool + buffers + before;
    tracing::info!(
        "card census: {} MB in use of a budget of {} MB; host copies of textures the title fills {} MB; other host textures (targets, \
         textures the host writes, twins) {} MB; the pool of tiles {} MB ({} MB given); card copies of title buffers {} MB and their \
         \"before\" twins {} MB (limit {} MB, {} MB refused); room kept for buffers not copied yet {} MB, for targets {} MB; unexplained \
         (descriptor heaps, the driver's, the swap chain and planes, our own buffers, retired) {} MB",
        mb(used),
        mb(budget),
        mb(filled),
        mb(host_textures.saturating_sub(filled)),
        mb(tiles_pool),
        mb(tiles_given),
        mb(buffers),
        mb(before),
        mb(limit),
        mb(refused),
        mb(kept_buffers),
        mb(kept_targets),
        mb(used.saturating_sub(known)) as i64,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn churn_gap_buckets() {
        assert_eq!(gap_bucket(0), 0);
        assert_eq!(gap_bucket(1999), 0);
        assert_eq!(gap_bucket(2000), 1);
        assert_eq!(gap_bucket(4999), 1);
        assert_eq!(gap_bucket(14_999), 2);
        assert_eq!(gap_bucket(59_999), 3);
        assert_eq!(gap_bucket(60_000), 4);
        assert_eq!(gap_bucket(u64::MAX), 4);
    }

    #[test]
    fn slot_wait_is_measured_from_the_write() {
        // A slot written at 1,000 ms and shown at 1,040 ms waited 40 ms:
        // the class under 66 ms.
        assert_eq!(wait_bucket(1040 - 1000), 2);
        assert_eq!(wait_bucket(0), 0);
        assert_eq!(wait_bucket(16_000), WAIT_MS.len());
        // Ninety waits of a frame and ten of four seconds: the median is a
        // frame's class, the ninetieth share too, the ninety-first not.
        let mut classes = [0u64; 12];
        classes[wait_bucket(10)] = 90;
        classes[wait_bucket(4000)] = 10;
        assert_eq!(wait_percentile(&classes, 50), 16);
        assert_eq!(wait_percentile(&classes, 90), 16);
        assert_eq!(wait_percentile(&classes, 91), 8000);
        assert_eq!(wait_percentile(&[0; 12], 50), 0);
    }
}
