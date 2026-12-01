# Benchmark protocol

How to take numbers that can be compared between builds and switches, and when a
difference counts. Profilers explain; this protocol quantifies. No profiler is attached
during a benchmark run.

## Targets

| Frame time | Frames per second | Status |
|---|---|---|
| 100 ms | 10 | not reached |
| 80 ms | 12.5 | not reached |
| 60 ms | 16.7 | not reached |
| 45 ms | 22.2 | not reached |
| 33.3 ms | 30 | not reached |

These are goals to test against, not forecasts. The reference figures at the end show
why none of them should be assumed reachable on this machine: the card alone was busy
about 100 ms per frame in the last breakdown.

## Scene and configuration

- **Scene:** the prologue's first interior (the cell), the character standing where the
  game hands over control. Same camera: either untouched, or the same scripted turns in
  every run.
- **Console profile:** Series S (`--console series-s`).
- **Build:** `cargo build --profile diag -p victory --features diagnostics`, commit
  recorded. Compare builds made the same way.
- **Switches:** every `VICTORY_*` variable set for the run is part of the result;
  record all of them (the capture scripts store them in `capture.json`; for benchmark
  runs keep the launch line).
- **Shader and pipeline caches warm.** After any change to the shader translator or a
  driver update, the first run recompiles pipelines (frames of 1-6 s, draws dropped):
  that run is discarded, always.

## Conditions (a run that breaks one is invalid, not "noisy")

1. One game instance; no other `victory.exe` (translate, warm) alive.
2. Nothing compiling, no cache warming, no other heavy job on the machine.
3. No profiler, capture, overlay or recorder attached.
4. Memory not under pressure: `Mem-Snapshot.ps1` taken in the scene shows
   `page_reads_per_s` under ~100 and more than ~1 GB available. On this 32 GB machine
   the game alone holds 20-24 GB, so browsers and launchers must be closed. Paging was
   measured to add ~40 ms to the median and to quadruple p90.
5. Same display mode, same window state (foreground, not minimised), same power plan,
   machine on mains and not thermally throttled (if in doubt, check clocks and
   temperatures before trusting a regression).
6. No device removal or error lines in the log. A run that lost the device is reported
   as such, never averaged in.

## Measurement

- **Window:** from 170 s to 300 s after launch (the world appears around 55-75 s and
  control around 4 minutes; before ~150 s the scene is still streaming). Loading is
  measured separately, with its own metrics (time to world, long frames in the first
  90 s of world, bytes uploaded before the world).
- **Source:** Mandy's log (`fps,` lines and the `usual frame` breakdown), or a
  PresentMon CSV over the same window when an independent check is wanted. Do not mix
  sources within a comparison.
- **Report, in milliseconds:** median, p90, p95, p99 and worst frame; frames over 1 s;
  VRAM in use; private bytes and working set; errors. Fps only as a convenience next
  to the median. Never the average alone.
- **Runs:** at least three per variant, alternated (A B A B A B), same session. One
  run proves nothing here: single runs of the same build have differed by 15 ms.
- **Per-run record:** date, commit, switches, console profile, the numbers above, and
  anything unusual seen on screen. Look at a frame of every variant: a faster run that
  renders wrongly is not a result.

## When a difference counts

- Compute the spread of the baseline's own runs (max minus min of its medians).
- A change **counts** when the medians of all its runs are on the same side of all the
  baseline's runs, and the gap between the two groups' medians is larger than that spread.
- If the groups overlap, the result is "no measurable difference", whatever the means
  say. Repeat with more runs only if a mechanism predicts a gain smaller than the spread.
- A change that improves the median but worsens p95 / p99 or adds long frames is
  reported as both; it is a trade, not a gain.
- A gain counted with counters (bytes copied, waits removed) but not in the frame time
  is recorded as "moved the cost": note where it went.

## Regression check (before merging a performance-relevant change)

1. Baseline: three runs of the current main branch build under this protocol.
2. Candidate: three runs, alternated with the baseline's.
3. Fail if the candidate's median is worse by more than the baseline spread, if p95 is
   worse by more than 20 %, if frames over 1 s increase, if VRAM or private bytes grow
   by more than 5 %, or if any run shows errors the baseline does not.
4. Record both sets of numbers with the change.

## Attributing a difference

When a change counts and the reason matters, take one profiling session
([WORKFLOWS.md](WORKFLOWS.md), workflow 7) of each build and compare the frame budgets
line by line. The budget must add up to the measured frame time within a few
milliseconds; if it does not, something is unaccounted for and the explanation is not
finished.

## Reference figures (measured with Mandy's own instruments, 26-27 Nov 2026)

Series S profile, the cell, RTX 4060 8 GB. Starting point for the first session with
this toolkit; every figure here should be re-derived with the external tools.

| Quantity | Value |
|---|---|
| Median frame time | 139-152 ms (6.6-7.2 fps); p90 160-230 ms |
| Title's render thread | ~6 ms of work; ~97 ms blocked in Present |
| Layer's submission thread | ~127 ms working per frame (the bottleneck) |
| Card | ~72 % busy: title's command lists ~65 ms + layer's own hash / compare passes ~35 ms |
| Copy-back from the card | ~64 ms on its own thread, 61 MB per frame |
| Copies to the card | ~119 MB per frame |
| Process memory | 17.5-18.9 GB private, 20-24 GB working set |
| Time to world | 55-75 s |

Against the targets: 100 ms needs the submission thread's work spread or cut by a
third; 80 ms and below also need the card's ~100 ms of work per frame reduced, part of
which is the title's own rendering; 45 ms and 33.3 ms are below the title's own card
time as measured, so they cannot be reached by removing the layer's overhead alone.
