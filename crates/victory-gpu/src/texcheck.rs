//! The cheap check of title textures at submission
//! (`VICTORY_TEXTURE_CHECK_FAST=1`; off by default), and the counters of
//! the per-frame line "texture checks per frame" (always kept, so that a
//! run with the switch and one without can be compared).
//!
//! Every submission that samples a title texture checks whether its
//! memory changed (`crate::texture::Staging::refresh`). Without the
//! switch a check that hashes takes all of the texture (BLAKE3): 17.9 MB
//! hashed a frame to find 0.4 MB changed, ~7 ms of the submitting thread
//! (docs/performance/gpu-memory-audit.md). With it:
//!
//! - the texture keeps a hash of each 64 KiB page of its memory
//!   (`crate::watch::PAGE`, the grain of the write watch and of the
//!   guards), taken with [`quick`] (a few times cheaper than BLAKE3; it
//!   only has to tell a change, nobody forges these bytes);
//! - a check after a write the write watch or the guard saw hashes the
//!   pages written only; if none of them changed nothing is copied,
//!   detiled or uploaded (in write-watched memory a change used to copy
//!   and detile the whole texture without looking);
//! - the eighth-frame turn of a guarded texture (what finds writes through
//!   another view) hashes one page in [`windows`] of it, in turn, once a
//!   frame however many submissions sample it (it was hashed whole at
//!   every submission of the frame of its turn);
//! - a texture found written behind its guard is hashed whole at every
//!   check while that went on lately ([`BEHIND_HOT_FRAMES`]), then goes
//!   back to its turns (it was hashed at every check for ever);
//! - with `VICTORY_TEXTURE_CHECK_IDLE=1` too (riskier): a texture the
//!   texture-use marks (`crate::texuse`) have not seen sampled lately is
//!   checked on a turn of its own only, one frame in [`IDLE_EVERY`]
//!   (what was written meanwhile is still found then: the write watch and
//!   the guards keep it).
//!
//! A detiling takes the hashes of all pages anew, so what a page check
//! passed over is found at the next one that looks at that page.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// `VICTORY_TEXTURE_CHECK_FAST=1`.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_TEXTURE_CHECK_FAST").is_some_and(|v| v == "1"))
}

/// `VICTORY_TEXTURE_CHECK_IDLE=1` (with [`on`] only).
pub(crate) fn idle_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    on() && *ON.get_or_init(|| std::env::var_os("VICTORY_TEXTURE_CHECK_IDLE").is_some_and(|v| v == "1"))
}

/// A guarded texture's turn hashes one page in this many
/// (`VICTORY_TEXTURE_CHECK_WINDOWS`, 4 unless set; 1 hashes all of it):
/// every page is looked at once in so many turns.
pub(crate) fn windows() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("VICTORY_TEXTURE_CHECK_WINDOWS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(4u64).max(1)
    })
}

/// A texture found written behind its guard is hashed at every check
/// until this many frames passed with no such change found.
pub(crate) const BEHIND_HOT_FRAMES: u64 = 60;

/// With [`idle_on`]: a texture not seen sampled for [`IDLE_MS`] is checked
/// one frame in this many.
pub(crate) const IDLE_EVERY: u64 = 16;

/// Milliseconds without a texture-use mark after which a texture counts
/// as idle.
pub(crate) const IDLE_MS: u64 = 3000;

/// Counters since the last line: checks, bytes hashed, microseconds
/// hashing, detilings (found changed), checks passed over as idle, checks
/// that hashed the written pages and found them as they were, checks that
/// hashed a texture whole as written behind its guard, turns that hashed
/// windows.
pub(crate) static STATS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

pub(crate) const CHECKS: usize = 0;
pub(crate) const HASHED: usize = 1;
pub(crate) const HASH_US: usize = 2;
pub(crate) const CHANGED: usize = 3;
pub(crate) const IDLE: usize = 4;
pub(crate) const SAME: usize = 5;
pub(crate) const BEHIND: usize = 6;
pub(crate) const WINDOWED: usize = 7;

pub(crate) fn count(i: usize, n: u64) {
    STATS[i].fetch_add(n, Relaxed);
}

/// [`quick`], counted (bytes and time).
pub(crate) fn quick_counted(bytes: &[u8]) -> u64 {
    let started = std::time::Instant::now();
    let h = quick(bytes);
    count(HASHED, bytes.len() as u64);
    count(HASH_US, started.elapsed().as_micros() as u64);
    h
}

/// BLAKE3 of `bytes` (the check without the switch), counted.
pub(crate) fn blake3_counted(bytes: &[u8]) -> blake3::Hash {
    let started = std::time::Instant::now();
    let h = blake3::hash(bytes);
    count(HASHED, bytes.len() as u64);
    count(HASH_US, started.elapsed().as_micros() as u64);
    h
}

/// A 64-bit hash for telling whether bytes changed: four lanes of 8-byte
/// words, each step `(lane ^ word) * odd`, rotated (one-to-one in the
/// lane, so a change of one word always changes its lane), then the lanes
/// and the length mixed. Not for anything an adversary chooses.
pub(crate) fn quick(bytes: &[u8]) -> u64 {
    const K: [u64; 4] = [0x9e37_79b9_7f4a_7c15, 0xc2b2_ae3d_27d4_eb4f, 0x1656_67b1_9e37_79f9, 0xd6e8_feb8_6659_fd93];
    let mut lane = [0x243f_6a88_85a3_08d3u64, 0x1319_8a2e_0370_7344, 0xa409_3822_299f_31d0, 0x082e_fa98_ec4e_6c89];
    let mut chunks = bytes.chunks_exact(32);
    for c in &mut chunks {
        for j in 0..4 {
            let w = u64::from_le_bytes(c[j * 8..j * 8 + 8].try_into().unwrap_or([0; 8]));
            lane[j] = (lane[j] ^ w).wrapping_mul(K[j]).rotate_left(29);
        }
    }
    let rest = chunks.remainder();
    if !rest.is_empty() {
        let mut tail = [0u8; 32];
        tail[..rest.len()].copy_from_slice(rest);
        for j in 0..4 {
            let w = u64::from_le_bytes(tail[j * 8..j * 8 + 8].try_into().unwrap_or([0; 8]));
            lane[j] = (lane[j] ^ w).wrapping_mul(K[j]).rotate_left(29);
        }
    }
    let fold = |x: u64, y: u64| {
        let p = u128::from(x) * u128::from(y);
        p as u64 ^ (p >> 64) as u64
    };
    let a = fold(lane[0] ^ K[1], lane[1] ^ K[2]);
    let b = fold(lane[2] ^ K[3], lane[3] ^ K[0]);
    fold(a ^ (bytes.len() as u64).rotate_left(17), b ^ 0x5851_f42d_4c95_7f2d)
}

/// The pages of `[start, start + size)` (`crate::watch::PAGE`, from the
/// one that holds `start`): the byte range of page `i` within the
/// texture's memory.
pub(crate) fn piece(start: usize, size: usize, i: usize) -> std::ops::Range<usize> {
    const PAGE: usize = crate::watch::PAGE;
    let first = start / PAGE;
    let from = ((first + i) * PAGE).max(start) - start;
    let to = ((first + i + 1) * PAGE).min(start + size) - start;
    from..to.max(from)
}

/// How many pages [`piece`] counts in `[start, start + size)`.
pub(crate) fn pieces(start: usize, size: usize) -> usize {
    const PAGE: usize = crate::watch::PAGE;
    if size == 0 {
        return 0;
    }
    (start + size).div_ceil(PAGE) - start / PAGE
}

/// The hash of every page of `bytes` (the texture's memory, starting at
/// address `start`).
pub(crate) fn page_hashes(start: usize, bytes: &[u8]) -> Vec<u64> {
    (0..pieces(start, bytes.len())).map(|i| quick_counted(&bytes[piece(start, bytes.len(), i)])).collect()
}

/// What a check of a guarded texture hashes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Nothing: as it was.
    Skip,
    /// All of it.
    All,
    /// These pages (written ones; indices as [`piece`] counts).
    Pages(Vec<usize>),
    /// One page in `of`, those `≡ k (mod of)` (with fewer pages than
    /// `of`, page `k mod pages`).
    Window { k: u64, of: u64 },
}

/// What a guarded texture's check hashes with the switch: `baseline` if it
/// has page hashes, `young` in its first checks, `hot` while written
/// behind its guard lately, `written` the pages its guard saw written
/// since the last check, `turn` its eighth-frame turn (and not yet hashed
/// for it this frame), `turns` its turns so far.
pub(crate) fn plan(baseline: bool, young: bool, hot: bool, written: &[usize], turn: bool, turns: u64) -> Plan {
    if !baseline || young || hot {
        return Plan::All;
    }
    if !written.is_empty() {
        return Plan::Pages(written.to_vec());
    }
    if turn {
        let of = windows();
        return if of <= 1 { Plan::All } else { Plan::Window { k: turns % of, of } };
    }
    Plan::Skip
}

/// The pages a [`Plan`] names, of `n`.
pub(crate) fn planned(plan: &Plan, n: usize) -> Vec<usize> {
    match plan {
        Plan::Skip => Vec::new(),
        Plan::All => (0..n).collect(),
        Plan::Pages(p) => p.iter().copied().filter(|&i| i < n).collect(),
        Plan::Window { k, of } => {
            if n == 0 {
                Vec::new()
            } else if (n as u64) < *of {
                vec![(*k % n as u64) as usize]
            } else {
                (0..n).filter(|&i| i as u64 % of == *k).collect()
            }
        }
    }
}

/// The written pages of `[start, start + size)` among the write watch's
/// or the guards' answer `written` (page number, asking) that were written
/// after asking `since`, as [`piece`] counts them.
pub(crate) fn written_since(start: usize, size: usize, written: &[(usize, u64)], since: u64) -> Vec<usize> {
    let first = start / crate::watch::PAGE;
    let n = pieces(start, size);
    written
        .iter()
        .filter(|&&(_, w)| w > since)
        .filter_map(|&(p, _)| p.checked_sub(first))
        .filter(|&i| i < n)
        .collect()
}

/// The per-frame line.
pub(crate) fn line(frames: f64) {
    let s: [f64; 8] = std::array::from_fn(|i| STATS[i].swap(0, Relaxed) as f64 / frames);
    if s[CHECKS] == 0.0 {
        return;
    }
    tracing::info!(
        "texture checks per frame (VICTORY_TEXTURE_CHECK_FAST: {}, IDLE: {}): {:.0} checked, {:.1} MB hashed in {:.2} ms, \
         {:.1} found changed (detiled); {:.0} passed over as not sampled lately, {:.0} hashed the written pages and found \
         them as they were, {:.0} hashed whole as written behind their guards lately, {:.0} turns hashed a window",
        if on() { "on" } else { "off" },
        if idle_on() { "on" } else { "off" },
        s[CHECKS],
        s[HASHED] / 1e6,
        s[HASH_US] / 1e3,
        s[CHANGED],
        s[IDLE],
        s[SAME],
        s[BEHIND],
        s[WINDOWED],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any change of one byte changes the hash; equal bytes hash equal; the
    /// length counts (zeros of two lengths differ).
    #[test]
    fn a_changed_byte_changes_the_quick_hash() {
        let mut bytes: Vec<u8> = (0..70_001u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let h = quick(&bytes);
        assert_eq!(h, quick(&bytes.clone()));
        for at in [0, 1, 31, 32, 4095, 65_535, 70_000] {
            bytes[at] ^= 0x10;
            assert_ne!(quick(&bytes), h, "byte {at}");
            bytes[at] ^= 0x10;
        }
        assert_ne!(quick(&[0; 64]), quick(&[0; 65]));
        assert_ne!(quick(&[0; 32]), quick(&[]));
    }

    /// Pages are 64 KiB of the address space, cut at the texture's ends.
    #[test]
    fn pages_follow_the_address_space() {
        const P: usize = crate::watch::PAGE;
        let start = 3 * P + 100;
        let size = 2 * P;
        assert_eq!(pieces(start, size), 3);
        assert_eq!(piece(start, size, 0), 0..P - 100);
        assert_eq!(piece(start, size, 1), P - 100..2 * P - 100);
        assert_eq!(piece(start, size, 2), 2 * P - 100..2 * P);
        assert_eq!(pieces(4 * P, P), 1);
        assert_eq!(pieces(4 * P, 0), 0);
        let written = [(3, 5), (4, 9), (5, 2), (9, 9)];
        assert_eq!(written_since(start, size, &written, 4), vec![0, 1]);
        assert_eq!(written_since(start, size, &written, 5), vec![1]);
        assert_eq!(written_since(start, size, &written, 0), vec![0, 1, 2]);
    }

    /// Without page hashes, young or hot: all; a write: those pages; a turn:
    /// a window that moves; else nothing.
    #[test]
    fn a_guarded_check_hashes_what_may_have_changed() {
        assert_eq!(plan(false, false, false, &[], false, 0), Plan::All);
        assert_eq!(plan(true, true, false, &[], false, 0), Plan::All);
        assert_eq!(plan(true, false, true, &[], false, 0), Plan::All);
        assert_eq!(plan(true, false, false, &[2], true, 0), Plan::Pages(vec![2]));
        assert_eq!(plan(true, false, false, &[], false, 7), Plan::Skip);
        let of = windows();
        if of > 1 {
            let w = plan(true, false, false, &[], true, 5);
            assert_eq!(w, Plan::Window { k: 5 % of, of });
            // Over `of` turns every page is looked at once.
            let n = 10;
            let mut seen = vec![0; n];
            for t in 0..of {
                for i in planned(&plan(true, false, false, &[], true, t), n) {
                    seen[i] += 1;
                }
            }
            assert!(seen.iter().all(|&s| s == 1), "{seen:?}");
            // A texture of one page is hashed at every turn.
            assert_eq!(planned(&Plan::Window { k: 3, of }, 1), vec![0]);
        }
    }
}
