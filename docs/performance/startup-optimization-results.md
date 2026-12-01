# Startup optimisation: experiment log

One entry per experiment, newest last. Conditions unless stated: reference machine,
Series S profile, warm caches (state B), standard 310 s measurement run, the project's
base switch set, read with `tools\profiling\scripts\Startup-Timeline.ps1`.

## E0. Baseline

- **Date / commit:** 2026-11-28, `65641aa1`.
- **Runs:** `sb-warm1`, `sb-warm2`, `sb-warm3`, back to back, nothing else running.
- **Results:** layer start-up ~1 s (loader alone 0.29-0.48 s); world at 68.8 / 77.4 /
  67.9 s; stable at 215.1 / 217.2 / 211.0 s; warm-up 146.4 / 139.8 / 143.1 s; shader
  cache 3,091 hits, 0 misses; 0 pipelines made; stable-window median 156 / 140 / 139 ms.
- **Cold start:** not measured (earlier records: ~5 min of translation, ~1,400
  pipelines compiled during the first run).
- **Conclusion:** the iteration cost is the title's own timeline (215 s before a
  stable sample), not the layer's start-up. Details: [startup-baseline.md](startup-baseline.md).

## E1. Enter presses through the cinematic

- **Date / commit:** 2026-11-28, `65641aa1`.
- **Bottleneck:** the opening cinematic, 140-146 s.
- **Change:** none in code. Scripted keys extended with Enter every 8 s from 36 s to
  140 s; camera turns on (a screenshot at 150, 200, 250 s).
- **Runs:** `sk-enter1`, `sk-enter2`.
- **Results:** world at 65.6 / 65.8 s. The screenshot at 150 s of `sk-enter1` still
  shows the cinematic's close-up: it was not skipped. Frame time by 30 s in `sk-enter1`
  (ms): 270, 251, 211, 152, 161, 148, 150, 150, 145.
- **Validity:** `sk-enter2` overlapped a compilation by another working session
  (final 168.7 ms): discarded. The scripted camera turns walk the character once
  control is given, so these runs are not comparable with E0 for frame time.
- **Regressions:** none observed (no code change).
- **Conclusion:** negative. Enter does not skip the cinematic. Other inputs untested.

## E2. Reading runs by state

- **Date / commit:** 2026-11-28, added in this commit.
- **Bottleneck:** the frame-time summary mixed warm-up (D) and stable (E) samples.
- **Change:** `Startup-Timeline.ps1` (tooling only): world, stable, warm-up, long
  frames before / after the world, cache hits and misses, pipelines made, median by
  30-second step and the stable-window median.
- **Results on E0's runs:** old summary 156 / 146 / 146 ms with p90 447 / 373 / 296 ms;
  stable window 156 / 140 / 139 ms.
- **Conclusion:** adopted for reading results. It does not shorten a run; it makes
  each run say more and makes loading and steady state separately measurable. One run
  in three (`sb-warm1`) still sits 16 ms above the others: run-to-run spread remains,
  three runs per variant are still needed.

## E3. No measurement next to a compiler

- **Date:** 2026-11-28 (measurement scripts, outside this repository).
- **Bottleneck:** runs invalidated by a build running at the same time; found again
  today in the traced run (eight `rustc`, ~300 CPU-seconds, world not reached in 150 s).
- **Change:** the launch script waits up to 10 minutes for `cargo` / `rustc` to finish
  before starting the game and prints a warning if one is running when the run starts
  or ends.
- **Results:** not yet exercised by a real collision.
- **Conclusion:** adopted; protects every later experiment.

## E4. Build times

- **Date / commit:** 2026-11-28, `648059fe`.
- **Results:** no change 0.2 s; `apps/victory` 4.4 s; `victory-hle` 9.4 / 9.8 / 12.8 s;
  `victory-gpu` 35.0 s.
- **Conclusion:** not a bottleneck next to a 315 s run; no profile changes.

## E5. Start-up trace (WPR, CPU profile)

- **Date:** 2026-11-28, capture `20261128-011418-wpr-cpu-carga`.
- **Conditions:** invalid as a measurement (compilation in parallel; covers only the
  first 59 s of the launch; the run did not reach the world).
- **Indicative result:** the game used 0.73 of one core on average in its first 59 s
  (title 14.4, kernel 11.1, layer 6.6, driver 4.9 CPU-seconds).
- **Conclusion:** repeat under clean conditions before using any figure.

## E6. Host pipeline library empty (how much is ready at the first world frame)

- **Date / commit:** 2026-11-28, `65641aa1`.
- **Question:** what share of shaders and host pipelines is ready when the world is
  first drawn, and what an empty pipeline library costs.
- **Warm (run `sb-warm3`):** before the world appears, 3,064 of the run's 3,091 shader
  lookups (99 %) and 1,698 of its 1,725 logged host pipelines (98 %) are done; 2,849
  pipelines are loaded by 65 s; none is compiled.
- **Library set aside (run `pc-cold1`, shader cache and the driver's own cache warm):**
  1,165 pipelines made in the first 5 s and 2,559 in the run, all on the worker
  threads; world at 65.4 s (warm: 67.9-77.4 s); frame times after the world as in the
  warm runs. Pipelines are keyed for early start by the title's shader hashes and
  state, not by the translated code, so the list survives translator changes.
- **Conclusion:** the 80-90 % target is already exceeded at the first world frame, and
  an empty library costs nothing measurable while the driver's cache is warm. Not
  measured: a driver cache that is cold too (after a translator change the DXIL
  differs), which the project's earlier records put at frames of 1-6 s in the first run.
- **Also seen:** 500-2,800 draws per frame are dropped "without a host pipeline" during
  the cinematic and about 260 in the stable scene, with none being made: shaders with
  no host pipeline at all. Missing geometry, not a loading delay.

## E7. Upload textures by use (`VICTORY_TEXTURE_USE=1`), now the default

- **Date / commit:** 2026-11-28; merge `6f57e7ea` of `local/fx-feedback`, default in
  this commit.
- **Bottleneck:** before the world appears the layer has uploaded 15 GB of textures for
  about 3 GB that fit on the card, because shaders pick textures by a computed index
  and every registered slot was uploaded in the order written. Per frame after the
  world: 23-111 ms and 43-255 MB of texture uploads with 21-23 thousand waiting.
- **Change:** translated shaders mark the slots they sample; the upload queue serves
  sampled slots first and the rest only with room and time to spare. A translator
  switch: shaders are cached separately per value; `VICTORY_TEXTURE_USE=0` restores
  the old order.
- **Conditions:** cache `cache-fb` (valid for the merged tree: 0 shader misses), one
  discarded run per variant first, then alternated runs of 310 s.

| Run | Variant | World | Long frames before world | Long frames after (s) | Uploaded in 5 min | Stable-window median |
|---|---|---|---|---|---|---|
| tu-base1 | off | 66.3 s | 7 | 3 (6.4) | 36.8 GB | 123.6 ms |
| tu-use1 | on | 48.4 s | 0 | 10 (15.3) | 22.0 GB | 146.3 ms |
| tu-base2 | off | 67.3 s | 7 | 8 (12.5) | 33.8 GB | 125.4 ms |
| tu-use2 | on | 49.5 s | 0 | 5 (10.2) | 17.3 GB | 125.3 ms |
| tu-def1 (turns) | on, by default | 47.2 s | 0 | 4 (6.8) | - | 150.6 ms |
| tu-off1 (turns) | off | 63.5 s | 6 | 5 (7.5) | - | 138.9 ms |
| tu-def2 (turns) | on, by default | 47.9 s | 0 | 2 (3.7) | - | 143.7 ms |

- **World loading:** 63.5-67.3 s -> 47.2-49.5 s (16-19 s sooner, every run on the same
  side). Frames of a second or more before the world: 6-7 -> 0.
- **Warm-up:** the stable point does not move in a consistent direction (166-226 s with,
  199-255 s without); it is set by the cinematic.
- **Steady state:** 124, 125, 139 ms without; 125, 144, 146, 151 ms with. In the last
  batch the runs with it wait about 5 ms more per frame for the card (17-19 against
  13 ms) with the same CPU work; `tu-use1` was slower in every CPU phase for the same
  bytes, which points at the machine in that run. A cost of 0-10 ms per frame is not
  excluded and is not separated from the run-to-run spread.
- **Correctness:** no device removal in seven runs; screenshot at 250 s of `tu-def2`
  shows the scene textured as before.
- **Regressions:** possibly the steady-state cost above. One `victory-gpu` test
  (`inplace::tests::warp_a_title_buffer_in_place_...`) failed once in the full suite and
  passed twice alone: intermittent, to be watched.
- **Conclusion:** adopted as the default for loading (world 16-19 s sooner, no long
  frames while loading, half the bytes uploaded). The steady-state question stays open:
  three clean runs each way with nothing else on the machine.

## E8. What is left between the world and the stable scene (analysis, no change)

- **Date / commit:** 2026-11-28, `a1fbf37e`, run `tu-use2` (textures by use on).
- **At the first world frame (runs `tu-def1`, `tu-def2`):** 2,713 of 2,740 and 2,717 of
  2,746 shaders (99 %), 2,404 of 2,450 and 2,421 of 2,454 host pipelines (98-99 %)
  ready; 0 and 2 pipelines compiled in the whole run.
- **Frame by phase, medians of the 5-second lines:**

| Seconds after launch | ms/frame | Preparing | Copies (ms / MB) | Textures (ms / MB) | Heap pass | Draws dropped without a pipeline |
|---|---|---|---|---|---|---|
| 55-116 (cinematic, first scenes) | 200-370 | 113-173 | 53-90 / 130-199 | 16-50 / 31-100 | 96-240 ms | 1,000-3,400 |
| 122-166 | 143-188 | 62-97 | 29-42 / 92-120 | 6-12 / 12-29 | 45-108 ms | 266-296 |
| from 171 | 125-127 | 65 | 25-27 / 99 | 6-9 / 19-26 | 39-47 ms | 261-270 |

- **Reading:** with the upload flood halved, the first minute of the world is still
  1.6-3 times slower than the stable scene because the title is streaming: it rewrites
  130-200 MB of its memory per frame (100 MB when stable) and the layer copies all of
  it to the card, and the per-frame pass over index-picked textures and buffers is 2-5
  times longer. That is the steady-state submission cost at a higher load, not a
  loading stage of its own: it shrinks with the same work that lowers the stable
  frame (cheaper copies and heap pass), not with more preloading.
- **Dropped draws:** in the cinematic's first scenes one to three thousand draws per
  frame have no host pipeline at all (nothing is being made for them): shaders that
  do not translate. They are a correctness gap in those scenes, the largest one seen.

## E9. Steady state with and without upload by use (3 + 3 alternated runs)

- **Date / commit:** 2026-11-28, `a1fbf37e`; runs `st-on1..3` (default) and `st-off1..3`
  (`VICTORY_TEXTURE_USE=0`), alternated, 310 s, no camera turns, no capture, nothing
  else running, cache `cache-fb`.

| Run | World | Long frames before world | Median 230-310 s | Preparing | Copies | Waiting for the card | Card busy |
|---|---|---|---|---|---|---|---|
| st-on1 | 52.3 s | 1 | 147.0 ms | 76.4 ms | 31.6 ms / 106 MB | 23.4 ms | 73 % |
| st-off1 | 65.1 s | 6 | 128.5 ms | 69.2 ms | 29.5 ms / 97 MB | 18.8 ms | 76 % |
| st-on2 | 48.3 s | 0 | 131.9 ms | 69.3 ms | 26.3 ms / 99 MB | 27.5 ms | 75 % |
| st-off2 | 68.5 s | 7 | 124.1 ms | 66.0 ms | 25.7 ms / 96 MB | 21.3 ms | 78 % |
| st-on3 | 47.8 s | 0 | 129.9 ms | 67.9 ms | 26.9 ms / 100 MB | 22.2 ms | 78 % |
| st-off3 | 63.0 s | 5 | device removed (no stable window) | | | | |

- **World loading:** 63.0-68.5 s without, 47.8-52.3 s with (confirmed a third time).
- **Steady state:** the groups do not overlap: 124.1 and 128.5 ms without; 129.9, 131.9
  and 147.0 ms with. Typical cost 2-8 ms per frame (mostly a longer wait for the
  card), and one run in three about 20 ms slower in every phase. Over all of today's
  runs: without 123-139 ms (five runs, median 125); with 125-151 ms (seven runs, four
  of them at 144-151).
- **Device removal:** one, in a run **without** the change (`st-off3`): the known
  intermittent loss, not related to it.
- **Conclusion:** the change is a trade, not a free gain. It loads 15-19 s sooner with
  no long frames and half the uploads, and it costs 2-8 ms per stable frame, with a
  slower mode (+20 ms) in about half of the runs whose cause is not known. Kept on by
  default by the owner's decision (28 Nov 2026: shorter loading preferred); `VICTORY_TEXTURE_USE=0` gives the old behaviour.
  Next: find what differs in the slow runs (the upload queue stays at 8-10 thousand
  entries with the change against 5 thousand without).
