//! Ownership of what shaders wrote, by piece (plan `propiedad-y-solape`).
//!
//! Step A0 (`VICTORY_OWN_STATS=1`, off by default): a census that changes
//! nothing. Every 64 KiB piece a compare on the card flags (and every
//! stretch a merge of a copy in the PC's memory stores) is put in a table
//! by copy and piece, as an ownership by page would hold it: a piece
//! flagged that the table did not hold is one protection to `NOACCESS`
//! that a lazy copy-back would have to make; one flagged again within a
//! frame was "owned" all along (no transition at all); one not flagged
//! for [`KEEP`] frames leaves the table. Who touched the pieces meanwhile
//! is `crate::backreads` (`VICTORY_BACK_READS`), not repeated here.
//!
//! Also, once a frame, a probe: one piece the landing just fetched is
//! fetched again alone, on the copy queue and on the direct queue, and the
//! time from the send to the bytes being there is noted. It is what a
//! fetch on demand (a title read of an owned page) would wait at least.
//!
//! Step A1 (`VICTORY_OWN_ECHO=1`, off by default): see [`echo`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// A piece not flagged again within this many frames leaves the table.
pub(crate) const KEEP: u64 = 8;

/// Whether the census runs (`VICTORY_OWN_STATS=1`).
pub(crate) fn stats() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_OWN_STATS").is_some_and(|v| v == "1"))
}

/// What memory a flagged piece is of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// Title view memory (a section), with its copy in the card's memory:
    /// what a lazy copy-back can keep on the card.
    View = 0,
    /// Private memory, write-watched: stays eager.
    Private = 1,
    /// Memory found not watched (every refresh copies it whole).
    Unwatched = 2,
    /// A copy in the PC's memory (compared on the processor): stays eager.
    Pc = 3,
}

const KINDS: usize = 4;

#[derive(Clone, Copy, Debug)]
struct Piece {
    /// The frame it was last flagged in, and the first.
    last: u64,
    first: u64,
    /// Frames it was flagged in.
    times: u32,
}

/// Sums of a stretch of frames.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sums {
    /// Pieces flagged and their bytes, by [`Kind`].
    pub(crate) flagged: [u64; KINDS],
    pub(crate) bytes: [u64; KINDS],
    /// Flags of a piece flagged in the same frame already (another landing).
    pub(crate) same: u64,
    /// Flags of a piece flagged in the frame before.
    pub(crate) again: u64,
    /// Flags of a piece the table did not hold: a protection to make.
    pub(crate) new: u64,
    /// Pieces that left the table (not flagged for [`KEEP`] frames), and of
    /// those the ones flagged in one frame only.
    pub(crate) left: u64,
    pub(crate) once: u64,
}

/// The table of pieces flagged, by (copy number, offset of the piece in
/// the copy).
#[derive(Default)]
pub(crate) struct Census {
    pieces: HashMap<(u64, usize), Piece>,
    pub(crate) sums: Sums,
}

impl Census {
    /// A piece of copy `id` at `offset` of `bytes` bytes, of `kind`, was
    /// flagged in `frame`.
    pub(crate) fn flag(&mut self, id: u64, offset: usize, bytes: u64, kind: Kind, frame: u64) {
        let s = &mut self.sums;
        s.flagged[kind as usize] += 1;
        s.bytes[kind as usize] += bytes;
        match self.pieces.get_mut(&(id, offset)) {
            Some(p) if p.last == frame => s.same += 1,
            Some(p) => {
                if p.last + 1 == frame {
                    s.again += 1;
                }
                p.last = frame;
                p.times += 1;
            }
            None => {
                s.new += 1;
                self.pieces.insert((id, offset), Piece { last: frame, first: frame, times: 1 });
            }
        }
    }

    /// At `frame`: pieces not flagged for [`KEEP`] frames leave.
    pub(crate) fn age(&mut self, frame: u64) {
        let s = &mut self.sums;
        self.pieces.retain(|_, p| {
            let keep = p.last + KEEP >= frame;
            if !keep {
                s.left += 1;
                if p.times == 1 && p.first == p.last {
                    s.once += 1;
                }
            }
            keep
        });
    }

    /// Pieces held now.
    pub(crate) fn held(&self) -> usize {
        self.pieces.len()
    }
}

static CENSUS: Mutex<Option<Census>> = Mutex::new(None);

/// A flagged piece, for the census (nothing without [`stats`]). `title`:
/// the piece's first title address, for telling view memory; `unwatched`:
/// the copy's memory was found not watched.
pub(crate) fn flagged(id: u64, offset: usize, bytes: u64, title: usize, unwatched: bool, pc: bool) {
    if !stats() {
        return;
    }
    let kind = if pc {
        Kind::Pc
    } else if !crate::inplace::pages_of(title - title % crate::watch::PAGE).is_empty() {
        Kind::View
    } else if unwatched {
        Kind::Unwatched
    } else {
        Kind::Private
    };
    let _ = offset;
    let frame = crate::frame::current();
    // By the title's 64 KiB page: card pieces are cut at those, and the
    // stretches a merge of a copy in the PC's memory stores lie in one.
    let page = title / crate::watch::PAGE;
    CENSUS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Census::default).flag(id, page, bytes, kind, frame);
}

/// Probe samples (microseconds) since the last line: on the copy queue, on
/// the direct queue.
static PROBES: Mutex<[Vec<u32>; 2]> = Mutex::new([Vec::new(), Vec::new()]);
static PROBE_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);

/// Whether a probe is due now (once a frame, with [`stats`]).
pub(crate) fn probe_due() -> bool {
    if !stats() {
        return false;
    }
    let frame = crate::frame::current();
    PROBE_FRAME.swap(frame, Relaxed) != frame
}

/// A probe's time: `lane` 0 the copy queue, 1 the direct queue.
pub(crate) fn probed(lane: usize, us: u64) {
    PROBES.lock().unwrap_or_else(|e| e.into_inner())[lane.min(1)].push(us.min(u64::from(u32::MAX)) as u32);
}

/// The `q` quantile (0..=1) of `v`, sorted in place; 0 if empty.
pub(crate) fn quantile(v: &mut [u32], q: f64) -> u32 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[((v.len() - 1) as f64 * q).round() as usize]
}

/// With the frame-rate line, over `frames` frames.
pub(crate) fn line(frames: f64) {
    echo_line(frames);
    if !stats() {
        return;
    }
    let (sums, held) = {
        let mut c = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
        let c = c.get_or_insert_with(Census::default);
        c.age(crate::frame::current());
        (std::mem::take(&mut c.sums), c.held())
    };
    let n = |v: u64| v as f64 / frames;
    let mb = |v: u64| v as f64 / frames / (1 << 20) as f64;
    let all: u64 = sums.flagged.iter().sum();
    let pct = |v: u64| if all > 0 { 100.0 * v as f64 / all as f64 } else { 0.0 };
    tracing::info!(
        "own census per frame (VICTORY_OWN_STATS=1): {:.1} pieces flagged ({:.1} MB): view memory {:.1} ({:.1} MB, {:.0}%), \
         private {:.1} ({:.1} MB), not watched {:.1} ({:.1} MB), copies in the PC's memory {:.1} stretches ({:.1} MB); \
         flagged again in the same frame {:.1}, in the frame after {:.1} ({:.0}%), new to the table (protections a lazy \
         copy-back makes) {:.1}; left the table after {KEEP} frames {:.1}, {:.1} of them flagged once; {held} pieces held",
        n(all),
        mb(sums.bytes.iter().sum()),
        n(sums.flagged[0]),
        mb(sums.bytes[0]),
        pct(sums.flagged[0]),
        n(sums.flagged[1]),
        mb(sums.bytes[1]),
        n(sums.flagged[2]),
        mb(sums.bytes[2]),
        n(sums.flagged[3]),
        mb(sums.bytes[3]),
        n(sums.same),
        n(sums.again),
        pct(sums.again),
        n(sums.new),
        n(sums.left),
        n(sums.once),
    );
    let [mut copy, mut direct] = std::mem::take(&mut *PROBES.lock().unwrap_or_else(|e| e.into_inner()));
    let ms = |us: u32| f64::from(us) / 1000.0;
    tracing::info!(
        "own probe (one 64 KiB piece fetched alone, from send to bytes there): copy queue p50 {:.2} ms p90 {:.2} ms max {:.2} \
         ({} probes); direct queue p50 {:.2} ms p90 {:.2} ms max {:.2} ({} probes)",
        ms(quantile(&mut copy, 0.5)),
        ms(quantile(&mut copy, 0.9)),
        ms(quantile(&mut copy, 1.0)),
        copy.len(),
        ms(quantile(&mut direct, 0.5)),
        ms(quantile(&mut direct, 0.9)),
        ms(quantile(&mut direct, 1.0)),
        direct.len(),
    );
}

/// Step A1 (`VICTORY_OWN_ECHO=1`, off by default): what a landing wrote
/// into title memory does not come back into the copy that wrote it.
///
/// View memory: the merges store through a view of our own
/// (`VICTORY_BACK_OWN_VIEW`'s `Shadow::put_back_own`, in place of
/// `VICTORY_ALIAS_BACK`'s `crate::watch::write_back`, which left the
/// blocks "not clean" so that every copy, the one that wrote too, took
/// the whole page again and sent it up), and the copy that wrote notes the
/// page current; other copies of the memory take it, only the 4 KiB pages
/// the merge wrote with `VICTORY_WATCH_4K=1`.
///
/// Private memory (write-watched): the merge writes through the kernel, and
/// the write-watch finds it as the title's. The pages of a copy in the
/// card's memory that its own landing wrote are noted (`Shadow::echoed`),
/// and its next refresh of them compares title memory with the CPU side
/// (`Shadow::copy_compared`, as `VICTORY_REFRESH_COMPARE` does for all) and
/// sends up only what differs: nothing, unless the title wrote them since.
pub(crate) fn echo() -> bool {
    #[cfg(test)]
    if ECHO_HERE.with(std::cell::Cell::get) {
        return true;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_OWN_ECHO").is_some_and(|v| v == "1"))
}

#[cfg(test)]
thread_local! {
    /// [`echo`] on for this test thread.
    pub(crate) static ECHO_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Since the last line: view stretches stored through our own view and
/// their bytes, of them pages noted current for the copy that wrote them;
/// private pages noted echoed by a landing, and of those refreshed by a
/// compare: their bytes and the bytes that still went up.
pub(crate) static ECHO: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

fn echo_line(frames: f64) {
    if !echo() {
        return;
    }
    let e = ECHO.each_ref().map(|e| e.swap(0, Relaxed) as f64 / frames);
    let mb = |v: f64| v / (1 << 20) as f64;
    tracing::info!(
        "own echo per frame (VICTORY_OWN_ECHO=1): views: {:.1} stretches {:.2} MB stored through our own view, {:.1} pages \
         noted current for the copy that wrote them (not copied in nor sent up again); private: {:.1} pages a landing wrote \
         noted, {:.2} MB of them refreshed by a compare, {:.2} MB of that still differed and went up",
        e[0],
        mb(e[1]),
        e[2],
        e[3],
        mb(e[4]),
        mb(e[5]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table counts new pieces, flags in the same frame and the frame
    /// after, and lets go of pieces not flagged for `KEEP` frames.
    #[test]
    fn census_counts_transitions() {
        let mut c = Census::default();
        c.flag(1, 0, 65536, Kind::View, 10);
        c.flag(1, 0, 65536, Kind::View, 10);
        c.flag(1, 65536, 65536, Kind::Private, 10);
        c.flag(2, 0, 4096, Kind::Pc, 10);
        assert_eq!(c.sums.new, 3);
        assert_eq!(c.sums.same, 1);
        assert_eq!(c.sums.flagged, [2, 1, 0, 1]);
        assert_eq!(c.sums.bytes[0], 2 * 65536);
        c.flag(1, 0, 65536, Kind::View, 11);
        assert_eq!(c.sums.again, 1);
        c.flag(1, 0, 65536, Kind::View, 13);
        // Not the frame after: neither "again" nor "new".
        assert_eq!((c.sums.again, c.sums.new), (1, 3));
        c.age(10 + KEEP);
        assert_eq!(c.held(), 3);
        c.age(11 + KEEP);
        // (1, 65536) and (2, 0) were flagged once at frame 10.
        assert_eq!((c.held(), c.sums.left, c.sums.once), (1, 2, 2));
        c.age(13 + KEEP + 1);
        assert_eq!((c.held(), c.sums.left, c.sums.once), (0, 3, 2));
        // Back after leaving: new again.
        c.flag(1, 0, 65536, Kind::View, 40);
        assert_eq!(c.sums.new, 4);
    }

    #[test]
    fn quantiles() {
        let mut v = vec![5, 1, 4, 2, 3];
        assert_eq!(quantile(&mut v, 0.5), 3);
        assert_eq!(quantile(&mut v, 1.0), 5);
        assert_eq!(quantile(&mut v, 0.0), 1);
        assert_eq!(quantile(&mut [], 0.9), 0);
    }
}
