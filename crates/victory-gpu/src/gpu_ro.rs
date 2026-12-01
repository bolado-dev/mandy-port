//! GPU-read-only title memory (`VICTORY_GPU_RO_SKIP=1`, off by default;
//! ported from foxhound).
//!
//! The title asks for some of its memory with read-only GPU page protection
//! (`PAGE_GRAPHICS_READONLY` / `PAGE_GRAPHICS_EXECUTE` /
//! `PAGE_GRAPHICS_EXECUTE_READ`, without `PAGE_GRAPHICS_READWRITE` or
//! `PAGE_GRAPHICS_EXECUTE_READWRITE`). On the console the GPU's MMU forbids
//! shader stores there, yet a title may bind one raw UAV over a buffer that
//! spans such memory and GPU-written memory next to it (a CPU-written
//! constant ring followed by skinning pools). Taking those read-only parts
//! out of what shaders declare written ([`crate::shadow::Shadow::shader_writes`])
//! saves the snapshot, compare and copy-back of bytes shaders cannot write,
//! and the waits on flights over them when the title fills them again.
//!
//! Kept as sorted, disjoint `[start, end)` intervals; with the switch off
//! nothing is recorded and nothing is subtracted.

use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Whether GPU-read-only memory is taken out of shader write declarations.
pub(crate) fn skip() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_GPU_RO_SKIP").is_some_and(|v| v == "1"))
}

static READONLY: RwLock<Vec<(u64, u64)>> = RwLock::new(Vec::new());

/// Lowest start and highest end of [`READONLY`] (both 0 when empty): a
/// lock-free fast path for the hot write declarations.
static BOUNDS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Bytes of shader write declarations taken out as GPU-read-only.
pub(crate) static LEFT: AtomicU64 = AtomicU64::new(0);

fn update_bounds(all: &[(u64, u64)]) {
    let (lo, hi) = match (all.first(), all.last()) {
        (Some(&(first, _)), Some(&(_, last))) => (first, last),
        _ => (0, 0),
    };
    BOUNDS[0].store(lo, Ordering::Relaxed);
    BOUNDS[1].store(hi, Ordering::Relaxed);
}

/// The title asked for `[at, at + len)` with read-only GPU protection.
pub fn title_memory_gpu_readonly(at: usize, len: usize) {
    if !skip() || len == 0 {
        return;
    }
    let start = at as u64;
    let Some(end) = start.checked_add(len as u64) else {
        return;
    };
    let mut all = READONLY.write().unwrap_or_else(|e| e.into_inner());
    let mut merged = Vec::with_capacity(all.len() + 1);
    let mut inserted = false;
    let (mut cur_s, mut cur_e) = (start, end);
    for &(a, b) in all.iter() {
        if b < cur_s {
            merged.push((a, b));
        } else if a > cur_e {
            if !inserted {
                merged.push((cur_s, cur_e));
                inserted = true;
            }
            merged.push((a, b));
        } else {
            cur_s = cur_s.min(a);
            cur_e = cur_e.max(b);
        }
    }
    if !inserted {
        merged.push((cur_s, cur_e));
    }
    *all = merged;
    update_bounds(&all);
    drop(all);
    tracing::info!(
        start = format_args!("{start:#x}"),
        len = format_args!("{len:#x}"),
        "GPU-read-only title memory noted (VICTORY_GPU_RO_SKIP)"
    );
}

/// `[at, at + len)` is GPU-writable (or unknown) from now on.
pub fn title_memory_gpu_writable(at: usize, len: usize) {
    if len == 0 {
        return;
    }
    let start = at as u64;
    let end = start.saturating_add(len as u64);
    if BOUNDS[1].load(Ordering::Relaxed) <= start || BOUNDS[0].load(Ordering::Relaxed) >= end {
        return;
    }
    let mut all = READONLY.write().unwrap_or_else(|e| e.into_inner());
    let mut next = Vec::with_capacity(all.len() + 1);
    for &(a, b) in all.iter() {
        if b <= start || a >= end {
            next.push((a, b));
        } else {
            if a < start {
                next.push((a, start));
            }
            if b > end {
                next.push((end, b));
            }
        }
    }
    *all = next;
    update_bounds(&all);
}

/// The title freed or unmapped `[at, at + len)` (`len` 0: the extent is
/// not known; intervals starting at `at` go).
pub fn title_memory_gpu_ro_freed(at: usize, len: usize) {
    let start = at as u64;
    if BOUNDS[1].load(Ordering::Relaxed) <= start {
        return;
    }
    if len != 0 {
        title_memory_gpu_writable(at, len);
        return;
    }
    let mut all = READONLY.write().unwrap_or_else(|e| e.into_inner());
    let before = all.len();
    all.retain(|&(a, _)| a != start);
    if all.len() != before {
        update_bounds(&all);
    }
}

/// The GPU-writable parts of `[start, start + len)`: `None` when no
/// read-only memory overlaps it (no allocation), else the parts left.
pub(crate) fn writable_subranges(start: u64, len: u64) -> Option<Vec<(u64, u64)>> {
    let end = start.saturating_add(len);
    if len == 0 || BOUNDS[1].load(Ordering::Relaxed) <= start || BOUNDS[0].load(Ordering::Relaxed) >= end {
        return None;
    }
    let all = READONLY.read().unwrap_or_else(|e| e.into_inner());
    let mut i = all.partition_point(|&(_, b)| b <= start);
    if all.get(i).is_none_or(|&(a, _)| a >= end) {
        return None;
    }
    let mut out = Vec::new();
    let mut cursor = start;
    while let Some(&(a, b)) = all.get(i) {
        if a >= end {
            break;
        }
        if a > cursor {
            out.push((cursor, a));
        }
        cursor = cursor.max(b.min(end));
        if cursor >= end {
            break;
        }
        i += 1;
    }
    if cursor < end {
        out.push((cursor, end));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test for the shared tables (the switch is read once per process,
    /// so the tables are driven directly).
    #[test]
    fn readonly_intervals_merge_split_and_clip() {
        let base: u64 = 0x7f00_0000_0000;
        let add = |a: u64, b: u64| {
            let mut all = READONLY.write().unwrap();
            all.push((a, b));
            all.sort_unstable();
            update_bounds(&all);
        };
        add(base, base + 0x2_0000);
        add(base + 0x4_0000, base + 0x5_0000);
        assert_eq!(writable_subranges(base + 0x10_0000, 0x1000), None);
        assert_eq!(
            writable_subranges(base, 0x6_0000),
            Some(vec![(base + 0x2_0000, base + 0x4_0000), (base + 0x5_0000, base + 0x6_0000)])
        );
        assert_eq!(writable_subranges(base, 0x1000), Some(vec![]));
        title_memory_gpu_writable(base as usize + 0x1_0000, 0x1000);
        assert_eq!(
            writable_subranges(base, 0x2_0000),
            Some(vec![(base + 0x1_0000, base + 0x1_1000)])
        );
        title_memory_gpu_ro_freed(base as usize + 0x4_0000, 0);
        assert_eq!(writable_subranges(base + 0x4_0000, 0x1_0000), None);
        title_memory_gpu_ro_freed(base as usize, 0x6_0000);
        assert!(READONLY.read().unwrap().is_empty());
        assert_eq!(BOUNDS[1].load(Ordering::Relaxed), 0);
    }
}
