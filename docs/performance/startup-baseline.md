# Startup baseline

Where the time goes between launching Mandy and a stable, benchmark-ready scene.
Measured 2026-11-28 on the reference machine (Ryzen 7 5800X, 32 GB, RTX 4060 8 GB,
driver 32.0.16.2101, NVMe), commit `65641aa1` built with
`cargo build --profile diag -p victory --features diagnostics`, console profile Series S.

## States

| State | Meaning | How it is recognised |
|---|---|---|
| A. Cold startup | No shader cache, no host pipeline library for this build | `shaders from the cache and translated so far` shows misses; `host pipeline library saved added=N` |
| B. Warm startup | Both caches valid for this build and driver | 0 misses, 0 pipelines made |
| C. World loaded | The title draws the 3D scene | first 5-second log line with more than 300 draws per frame |
| D. Warm-up | World visible, frame time not settled (the title's opening cinematic and streaming) | between C and E |
| E. Stable gameplay | Frame time stays within 15 % of the run's final-minute median | `tools\profiling\scripts\Startup-Timeline.ps1`, column `stable` |
| F. Development iteration | Edit, build, launch, reach E, measure | sum of build time and the above |

A, B describe the caches; C, D, E are points in one run. They must not be mixed: a run
in state A is never comparable with one in state B, and samples taken in D do not
describe E.

## Method

- Launch: the project's standard measurement run (310 s, scripted Enter presses at 12,
  16, 20, 24, 28 s, no frame capture, no camera turns), three runs, back to back,
  nothing else running, no compiler, no profiler.
- Timeline: `tools\profiling\scripts\Startup-Timeline.ps1`, which only reads the run's
  log. Times are seconds after the first log line; milestones that depend on the
  periodic frame-rate line have a resolution of 5 s.
- Loader alone: `victory run <exe> --console series-s` without `--execute` (stops
  after binding imports), wall-clock, three times.
- Build times: `Measure-Command` around the build after touching one source file.
- Wall-clock only. CPU time by process and module comes from one WPR trace (see
  "Trace"), which was taken under bad conditions and is indicative only.

## Timeline (state B, warm)

| Stage | When (s after launch) | Duration | Who sets it |
|---|---|---|---|
| Read, prepare, map the executable; bind imports | 0 - 0.3 | 0.29, 0.29, 0.48 s | layer |
| Host D3D12 device ready | 0.5 - 0.9 | - | layer |
| Host pipeline library loaded (261 MB, file-mapped) | 1.1 - 1.6 | - | layer |
| Title pipelines started early and loaded from the library (1,812) | by ~7 | ~5 s, on worker threads, not blocking | layer |
| Title start-up, logos, profile screen, loading screens | 1 - 68..77 | 67 - 76 s | title |
| **C. World loaded** | **68.8, 77.4, 67.9** | | |
| Opening cinematic; streaming | 68..77 - 211..217 | 140 - 146 s | title (real-time clock) |
| **E. Stable gameplay** | **215.1, 217.2, 211.0** | | |
| Measurement window left in a 315 s run | 215 - 315 | ~100 s | protocol |

Per run:

| Run | World | Stable | Warm-up | Read by DirectStorage at world | Shader cache hits / misses | Pipelines made | Frames over 1 s (before / after world) | Final-minute median |
|---|---|---|---|---|---|---|---|---|
| sb-warm1 | 68.8 s | 215.1 s | 146.4 s | 6,042 MB | 3,091 / 0 | 0 | 9 / 7 (11.7 s) | 156 ms |
| sb-warm2 | 77.4 s | 217.2 s | 139.8 s | 6,252 MB | 3,091 / 0 | 0 | 6 / 4 (8.9 s) | 140 ms |
| sb-warm3 | 67.9 s | 211.0 s | 143.1 s | 6,151 MB | 3,091 / 0 | 0 | 6 / 5 (8.4 s) | 139 ms |

Median frame time by 30-second step (ms), showing the approach to the stable state:

| Run | 60 | 90 | 120 | 150 | 180 | 210 | 240 | 270 | 300 |
|---|---|---|---|---|---|---|---|---|---|
| sb-warm1 | 315 | 207 | 266 | 152 | 208 | 148 | 156 | 160 | 155 |
| sb-warm2 | 373 | 218 | 268 | 210 | 152 | 148 | 136 | 139 | 141 |
| sb-warm3 | 363 | 192 | 256 | 147 | 184 | 141 | 132 | 140 | 139 |

## What the baseline says

1. **The layer's own start-up is about one second** and is not a bottleneck. With warm
   caches no shader is translated and no pipeline is compiled.
2. **A run is 315 s and its first 215 s are not measurement.** Of those, ~1 s is the
   layer, 67-76 s is the title loading, and 140-146 s is the title's opening cinematic.
3. **The stable point does not move when loading gets faster.** Re-reading 20 runs of
   26-27 Nov with the same script: the experimental upload-by-use branch brought the
   world forward to 47-54 s (from 68-82 s) and its stable point was 257-277 s, no
   earlier than the others (200-310 s). The cinematic runs on the title's clock.
4. **The project's frame-time summary mixed states D and E.** It took the median of
   every 5-second sample from 60 s after the world appeared, i.e. from ~130 s, while
   the scene is only stable from ~215 s. That is why its p90 was 296-447 ms in these
   three runs and why single runs disagreed by 15 ms. Over the stable window alone the
   three runs give 156, 140 and 139 ms.

## Source locations

| Stage | File | Function | Thread | Blocks start-up |
|---|---|---|---|---|
| Defaults for switches | `apps/victory/src/main.rs` | `main` (`DEFAULT_ENV`) | main | no (microseconds) |
| Configuration | `crates/victory-core/src/config.rs` | `Config::load` | main | yes, one small file |
| Read the executable (115 MB) | `apps/victory/src/run.rs` | `run` (`std::fs::read`) | main | yes |
| Patch headers, TLS, imports; hash the original (blake3) | `crates/victory-loader/src/prepare.rs` | `prepare` | main | yes |
| Write the prepared image only if it differs (reads the cached copy, compares) | `crates/victory-loader/src/windows.rs` | `load`, `write_if_changed` | main | yes |
| Map (Windows loader), redirect static TLS | `crates/victory-loader/src/windows.rs`, `tls.rs` | `load`, `redirect` | main | yes |
| Title DLLs, import binding | `crates/victory-loader/src/windows.rs` | `load_title_dlls`, `bind_imports` | main | yes |
| Title entry | `crates/victory-loader/src/windows.rs` | `spawn_main` | `title-main` | - |
| Host device | `crates/victory-gpu/src/host.rs`, `device.rs` | `host` (on the title's first D3D12 call) | `title-main` | yes, ~0.3 s |
| Shader lookup / translation | `crates/victory-gpu/src/pipeline.rs`, `shader_cache.rs`; `crates/victory-pipeline/src/cache.rs` | `translate`, `host_shader`, `Cache::get_or_convert` | the thread creating the pipeline | only on a miss |
| Host pipelines | `crates/victory-gpu/src/pipeline/make.rs`, `host.rs`, `library.rs` | `early`, `now`, `library::pipeline` | `victory-pipelines-0..7` (below normal priority); `now` on the title's thread within a per-frame wait budget | no, except `now` |
| Pipeline library load / save | `crates/victory-gpu/src/pipeline/library.rs` | lazy load on first pipeline; `save` | workers; exit path in `lifecycle::end` | no |
| Title file reads | `crates/victory-hle/src/modules/dstorage.rs` | 16 `dstorage N` workers | workers | title waits on them |
| Title memory mapping | `crates/victory-hle/src/modules/xmem.rs` | `XMemMapPhysicalPages` and friends | title's threads | yes (see below) |
| Intro videos | `crates/victory-hle/src/modules/bink.rs` | `VICTORY_SKIP_INTRO` | title's threads | - |
| Scripted keys | `crates/victory-hle/src/modules/gameinput.rs` | `scripted` (`VICTORY_KEYS`, diagnostics builds) | - | - |

All steps on the main thread together take 0.3-0.5 s (the 115 MB read, copy, hash and
compare are the bulk; the file is in the system cache after the first launch).

## Caches

| Cache | Where | Key | Invalidated by |
|---|---|---|---|
| Prepared images | `<cache>/images/victory-image-<hash>.dll` | content | never; rewritten only if bytes differ |
| Translated shaders | `<cache>/shaders/<2 hex>/<rest>`, one file per shader, 256 folders, no index | blake3 of: converter id and version, build key, the shader's bytes. Build key = hash of **every source file of `victory-shader`** (computed by its `build.rs`), the diagnostics and debug-assertion flags, the value of every `VICTORY_*` switch the translator reads, the host's wave size, the view-heap limit, and the source of `shader_cache.rs` | any edit in `crates/victory-shader/src` (comments included); building with or without `--features diagnostics`; a different host wave size or view limit; changing a translator switch |
| Host pipeline library | `<cache>/pipelines/host-pipelines.bin` (+ `early-pipelines.txt`, the pipelines used by earlier runs, up to 8,192) | per pipeline: blake3 of kind, root signature, DXIL bytes and state | the driver rejecting the file (driver or adapter change: renamed to `.rejected.bin`); individual entries by any change in their DXIL, i.e. by a translator change |

On disk: the main cache of this machine holds 227,301 files in 8.1 GB, most of them
shader entries left by earlier translator versions. A run looks up ~3,100. Lookups are
by path (one `stat` and one read each); nothing walks the folder at start-up.
The pipeline library is saved by the workers at most every 20 s while pipelines are
being made, when their queue drains, and on exit: a run killed by its timeout loses at
most the last 20 s of new pipelines.

## State A (cold)

Not re-measured for this baseline (it costs ~15 minutes and replaces a working cache).
From the project's earlier records, same machine: translating the title's shaders
ahead of time (`victory translate --warm`) takes about 5 minutes; the first run after
that makes about 1,400 host pipelines while playing, with frames of 1-6 s, and the
second run makes none. A cold measurement with an empty `VICTORY_CACHE_DIR` is the
first item of the next session.

## Build times (state F)

`cargo build --profile diag -p victory --features diagnostics`, incremental off,
16 codegen units, no LTO, default linker:

| Change | Rebuilt | Time |
|---|---|---|
| Nothing | - | 0.2 s |
| `apps/victory` | victory | 4.4 s |
| `victory-hle` | victory-hle, victory | 9.4, 9.8, 12.8 s |
| `victory-gpu` | victory-gpu, victory-hle, victory | 35.0 s |
| `victory-shader` | victory-shader, victory-gpu, victory-hle, victory | not timed (it also invalidates the shader cache) |

One iteration today: 4-35 s of build + 315 s of run, of which 100 s measure. A change
to the translator adds ~5 minutes of translation and one discarded run.

## Trace

One WPR CPU trace (`captures\20261128-011418-wpr-cpu-carga`, 118 s, 1.6 GB) covered the
first 59 s of a launch. It is **not** a clean measurement: eight `rustc` processes from
another working session ran at the same time (about 300 CPU-seconds), Microsoft
Defender used 45 CPU-seconds, and that launch did not reach the world in 150 s.
What it still shows, to be confirmed: in those 59 s the game used 42.9 CPU-seconds
(0.73 of one core on a 16-thread machine): the title's code 14.4 s, the kernel 11.1 s,
the layer 6.6 s, the NVIDIA user-mode driver 4.9 s. The first minute is mostly waiting,
not computing.

## Uncertainties and what cannot be measured yet

- The 5-second resolution of world and stable; the stable criterion (15 % band) is a
  convention.
- No per-thread wait analysis of the load: needs a clean trace
  (`Capture-Wpr.ps1 -Set cpu`, started before launch, nothing else running).
- What the title does inside its 67-76 s is taken from the project's earlier
  reverse-engineering notes (about 28 s of fixed wait before it mounts the story data,
  about 41 s of work bounded by page remapping in `XMemMapPhysicalPages`, about 101,500
  DirectStorage requests and 5.9-6.2 GB read), not re-derived here.
- Whether Defender's CPU time comes from scanning the game's reads, the cache or the
  compiler's output.
- Process creation to first log line is inferred from the loader-alone timing.
