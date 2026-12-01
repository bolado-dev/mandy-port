//! The freeze watchdog (`VICTORY_FREEZE_DUMP=1`, diagnostics builds; off
//! otherwise): ~1 run in 3-5 with the best configuration stopped presenting
//! for ~30 s and then lost the device (nvlddmkm 153) or the title quit on
//! its own watchdog (title+0x23cf683). A thread of ours looks four times a
//! second at the frames presented; once the world has run (a frame of
//! [`WORLD_DRAWS`] draws or more was seen) and no frame was presented for
//! `VICTORY_FREEZE_DUMP_S` seconds (3), it writes to the log, once, the
//! stack of every thread of the process (`crate::profile::dump_stacks`) and
//! the state of what may wait on what: the submission lock, the host fence
//! against the line of flights, the relay's and late waits' counts
//! (`crate::host::freeze_state`), the copy queues (`crate::queue2`).
//! Nothing is taken that a frozen thread may hold.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Draws a frame from which the world is taken to run.
const WORLD_DRAWS: u64 = 500;

/// Frames presented and draws so far, as `crate::queue` counts them.
static PRESENTED: AtomicU64 = AtomicU64::new(0);

fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_FREEZE_DUMP").is_some_and(|v| v == "1"))
}

/// A frame was presented (`crate::queue`): the first one starts the
/// watchdog.
pub(crate) fn presented() {
    if !on() {
        return;
    }
    if PRESENTED.fetch_add(1, Ordering::Relaxed) == 0 {
        let spawned = std::thread::Builder::new().name("victory-freeze-watch".into()).spawn(watch);
        match spawned {
            Ok(_) => tracing::info!(
                after_s = after().as_secs_f64(),
                "freeze watchdog: once the world runs, no present for this long writes every thread's stack and the submission state to the log, once (VICTORY_FREEZE_DUMP=1)"
            ),
            Err(e) => tracing::warn!(error = %e, "no thread for the freeze watchdog"),
        }
    }
}

fn after() -> Duration {
    let secs = std::env::var("VICTORY_FREEZE_DUMP_S").ok().and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(3.0);
    Duration::from_secs_f64(secs.max(0.5))
}

fn watch() {
    let after = after();
    let (mut frames, mut draws) = (PRESENTED.load(Ordering::Relaxed), crate::draw::drawn());
    let mut last = Instant::now();
    let mut world = false;
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let now_frames = PRESENTED.load(Ordering::Relaxed);
        if now_frames != frames {
            let now_draws = crate::draw::drawn();
            if (now_draws - draws) / (now_frames - frames) >= WORLD_DRAWS {
                world = true;
            }
            (frames, draws, last) = (now_frames, now_draws, Instant::now());
            continue;
        }
        if world && last.elapsed() >= after {
            dump(frames, last.elapsed());
            return;
        }
    }
}

fn dump(frames: u64, since: Duration) {
    tracing::warn!(
        frames,
        since_s = format_args!("{:.1}", since.as_secs_f64()),
        "freeze watchdog: no frame presented for this long while the world ran; the state follows, then every thread's stack (VICTORY_FREEZE_DUMP=1)"
    );
    let began = Instant::now();
    tracing::warn!("freeze state:\n{}{}", crate::host::freeze_state(), crate::queue2::freeze_state());
    let stacks = crate::profile::dump_stacks();
    tracing::warn!("freeze stacks ({:.0} ms to take):\n{stacks}", began.elapsed().as_secs_f64() * 1e3);
    // Again a little later: what still moves.
    std::thread::sleep(Duration::from_secs(2));
    tracing::warn!("freeze state 2 s later:\n{}{}", crate::host::freeze_state(), crate::queue2::freeze_state());
}
