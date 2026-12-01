# Startup, loading and iteration: architecture, bottlenecks and plan

Companion to [startup-baseline.md](startup-baseline.md) (numbers and method) and
[startup-optimization-results.md](startup-optimization-results.md) (experiment log).
Goal: reach a reproducible, stable gameplay state as soon as possible and waste as
little as possible of every test run.

## Startup architecture (as built)

```
main (apps/victory/src/main.rs)
  DEFAULT_ENV -> logging::init -> Cli::parse
  run::run (apps/victory/src/run.rs)                              main thread, ~0.3-0.5 s
    Config::load
    fs::read(exe)                     115 MB
    victory_loader::prepare           copy, patch, blake3 of the original
    Cache::open(images), use_shader_cache(shaders)                create_dir only
    victory_loader::load              write_if_changed, LoadLibraryExW, tls::redirect
    Title::from_manifest, files::mount_at (G:, T:), console::set
    load_title_dlls, bind_imports
    spawn_main -> thread "title-main": DllMain of each DLL, TLS callbacks, title entry
    join(title-main)                  the main thread only waits from here on

title-main and the title's own threads
    first D3D12 call  -> host device (0.5-0.9 s), descriptor heaps, swap chain
    pipeline creation -> shader lookup (cache hit: one file read) -> make::early
                         -> "victory-pipelines-N" workers -> library::pipeline (load from
                            the library, else compile and store)
    file reads        -> 16 "dstorage N" workers
    memory            -> xmem (sections of 2 MiB, page remapping)
    frames            -> present; "victory-submit", "victory-relay" once the world draws
```

Nothing in the layer's part of start-up is repeated needlessly at a cost that matters:
the executable is re-read, re-hashed and compared on every launch (0.3 s in total), the
shader key is rebuilt per lookup (3,100 lookups per run, microseconds each), and the
pipeline library is mapped, not read.

## Where a run's time goes (warm)

| Segment | Seconds | Share of a 315 s run | Set by |
|---|---|---|---|
| Layer start-up | ~1 | 0.3 % | layer |
| Title loading until the world | 67-76 | 23 % | title: ~28 s fixed wait + ~41 s of work bounded by our page remapping |
| Opening cinematic (warm-up) | 140-146 | 45 % | title's real-time clock |
| Stable window used for measurement | ~100 | 32 % | protocol |

## Bottlenecks, in order of what they cost per iteration

| # | Bottleneck | Evidence | Can the layer remove it? |
|---|---|---|---|
| 1 | The opening cinematic: 140-146 s before the scene is stable | Three baseline runs; 20 earlier runs; stable point independent of load time | Not by loading faster. Only by skipping it (E1: Enter does not), by measuring an equivalent state earlier, or by starting from a saved game |
| 2 | Measuring over the wrong window (state D mixed into E) | p90 296-447 ms and 15 ms disagreement between identical runs; stable-window medians 156 / 140 / 139 ms | Yes: tooling (done, E2) |
| 3 | Invalid runs: a compiler or a second job alongside | The traced run shared the CPU with eight `rustc` and never reached the world; repeated earlier in the project | Yes: guard in the launch script (done, E3) |
| 4 | Title loading, 67-76 s | Baseline | Partly: upload-by-use brought the world to 47-54 s in earlier runs but is not merged; grouped page remapping is open. Does not shorten the iteration (bottleneck 1) but is what a player waits for |
| 5 | Translator edits invalidate the whole shader cache | `victory-shader/build.rs` hashes every source file; ~5 min of translation and one discarded run of ~1,400 pipeline compilations | Partly, with risk (see "Not implemented") |
| 6 | Build time | 4-35 s | Small next to 315 s; not worth changing profiles now |
| 7 | Layer start-up | ~1 s | Nothing worth doing |

## Shader and pipeline preparation

- Translation is never on the critical path with a warm cache (0 misses in every
  baseline run). On a miss it is synchronous on the thread creating the pipeline.
- `victory translate --warm` translates ahead of time on worker threads. It prepares
  shaders only: it creates no host pipelines.
- Host pipelines are prepared ahead of use: the pipelines the previous runs used are
  listed in `early-pipelines.txt` and started as soon as the title creates them, on
  2-8 workers at below-normal priority; 1,812 were loaded from the library in the first
  seconds of each baseline run and none was compiled.
- So pre-warming, persistence, resumption (periodic saves) and prioritisation by use
  already exist. What is missing is a way to compile host pipelines **without playing**
  after a translator change: today the first run pays for ~1,400 compilations.

## Iteration workflow

Today: edit, build (4-35 s), run 315 s, read the summary. Recommended from now on:

1. Never build, translate or run tests while a measurement run is open. The launch
   script now waits for `cargo` / `rustc` and flags a run a compiler touched.
2. Read results with `Startup-Timeline.ps1`: `final` is the stable-window median;
   `world`, `stable` and `long` describe loading. Use the old summary only for runs
   that must stay comparable with older ones.
3. Experiments go behind `VICTORY_*` switches read at run time (the project's existing
   convention), so A and B come from one build and alternate without rebuilding.
4. Changes to `victory-shader` are batched: one translation, one discarded run.
5. Loading work is judged on `world` and `long`, steady-state work on `final`; never on
   the mixed median.

### Hot reload

Not feasible for the parts that matter, and not planned:

- The title's threads are inside the layer's functions at all times (imports bound to
  HLE functions by address; callbacks; fibers and TLS set up at load). There is no
  quiescent point at which a module could be swapped.
- The GPU side holds host objects, queued command lists, fences in flight and a
  shadow of the title's memory with page protections; its state is spread over
  process-wide statics in `victory-gpu`. Reloading the code would need that state to
  outlive the code, behind a stable ABI that does not exist (one Rust workspace,
  statically linked, no `cdylib` boundary).
- What works instead, and is already the convention: switches read at run time, and
  for values worth tuning live, re-reading a switch from a file or a key while running
  (to be added per experiment, where a parameter is a plain number).

### Reusing a running instance

A second benchmark in the same process is possible only for run-time switches that are
re-read; today they are read once. Worth doing for numeric parameters when an
experiment needs many values: it would turn N runs of 315 s into one run with N
windows of ~60 s. Not implemented: no current experiment needs it.

## Parallelisation of start-up

Nothing in the layer's start-up is worth parallelising (1 s in total). Inside the
title's loading the layer's share is the page remapping under one mutex; grouping it
was tried in an earlier branch and crashed (`VICTORY_SCATTER_RUNS`), so it stays a
design task, not a quick win. The first-minute CPU use of 0.73 cores (indicative
trace) says the load is waiting, not starved of threads.

## Implemented

| ID | What | Kind |
|---|---|---|
| E2 | `tools/profiling/scripts/Startup-Timeline.ps1`: states C, D, E and the stable-window median from a run's log | tooling |
| E3 | Launch script waits for compilers and flags contaminated runs | tooling (outside this repository, in the measurement scripts) |
| E7 | Textures uploaded by use (`VICTORY_TEXTURE_USE=1`) on by default: world at 47-50 s instead of 64-67 s, no frames of a second or more while loading, half the bytes uploaded | runtime, behind a switch |

The layer's own start-up needed no change (about one second). The change that pays is
in what the layer does while the title loads: see E6 and E7 in the results.

## Not implemented, and why

| Idea | Why not (yet) |
|---|---|
| Skip the hash / compare of the executable on launch | Saves ~0.3 s of 215 s |
| In-memory index or packed file for the shader cache | 3,100 lookups per run, all off the critical path, already fast with a warm file cache |
| Narrower shader-cache key (ignore comments, or key per translator module) | A wrong key means stale shaders that look like rendering bugs. The saving is only on comment-only edits. Needs a design that is provably conservative |
| Pruning old shader entries (227,301 files, 8.1 GB) | Disk space only; no measured effect on a run. Safe to do by hand: delete the cache folder and translate again |
| Cargo profile changes (incremental, linker) | Build is 4-35 s against a 315 s run; incremental code generation could change the runtime's speed and would need its own benchmark |
| Pipeline pre-compilation without playing | Worth building (see next experiments); a new feature, not a low-risk change |

## Next experiments, in order

1. **Skip or bypass the cinematic.** Try the pad's buttons and held keys, not just
   Enter; look for a title argument or a saved game that starts in control. Biggest
   possible gain: ~140 s per run.
2. **Benchmark a fixed cinematic segment** if (1) fails: e.g. 150-210 s is rendered
   from the same scripted camera every run. Check its run-to-run spread; if it is as
   tight as the stable window, a run shortens from 315 s to ~215 s.
3. **Shorter stable window**: 60 s instead of 100 s if the spread of the median over
   60 s matches that over 100 s (to be computed from existing logs).
4. **Clean start-up trace** (`Capture-Wpr.ps1 -Set cpu`, begun before launch, nothing
   else running): per-thread waits during the 67-76 s of loading.
5. **Cold start measured** with an empty cache directory: translation, pipeline
   compilation, first-run frame times.
6. **Host pipeline pre-compilation command** (`translate --warm` extended to create the
   pipelines listed in `early-pipelines.txt`), so a translator change no longer costs a
   discarded run.
7. **Defender**: find out what it scans (45 CPU-seconds in the trace); an exclusion is
   a security setting and is the machine owner's decision.
