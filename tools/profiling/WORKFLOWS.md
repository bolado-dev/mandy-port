# Profiling workflows

Procedures for the questions that come up when optimising Mandy. Each one says what to
capture, how to read it, and what the result does and does not prove.

Common to all of them:

- Scripts are in `tools\profiling\scripts`. Captures need an **elevated** PowerShell
  (the scripts relaunch themselves elevated and ask through UAC).
- Start Mandy the way the benchmark protocol does ([BENCHMARK_PROTOCOL.md](BENCHMARK_PROTOCOL.md)),
  wait for the steady scene (in the prologue: control of the character, about 4 minutes
  after launch) and only then capture, unless loading is the subject.
- Symbols, once per shell, before opening WPA / Process Explorer:

  ```powershell
  $env:_NT_SYMBOL_PATH = "srv*C:\symbols*https://msdl.microsoft.com/download/symbols;<repo>\target\diag"
  ```

- The threads to know (add the *Thread Name* column): the title's render thread and its
  recording workers (unnamed, inside the title's module), `victory-submit` (our
  submission thread: the usual bottleneck), the relay / copy-back thread, the texture
  and storage workers.
- A profiled run is not a benchmark run. Use captures to explain; use unprofiled runs
  to quantify.

## Workflow 1: CPU bottleneck

**Question.** Which thread limits the frame, and what is it doing?

1. Mandy in the steady scene. Optional glance first: Process Explorer > `victory.exe` >
   *Threads*, sort by CPU: a thread near one full core (6.25 % on 16 logical cores) is
   the candidate.
2. Capture 20 s: `.\Capture-Wpr.ps1 -Set cpu -Seconds 20 -Tag cell`. Twenty seconds is
   ~140 frames at 7 fps: enough for stable shares, small enough to open quickly.
3. Open the printed `trace.etl` in WPA. *Trace > Load Symbols*.
4. **Which thread.** Graph Explorer > *Computation > CPU Usage (Precise) > Utilization by
   Process, Thread*. Filter to `victory.exe`. Columns: *New Process, New Thread Name,
   New Thread Id, Count, CPU Usage (in view) (ms), Waits (us) Sum, Ready (us) Sum*.
   - *CPU Usage* / capture length = how busy the thread is. Near 100 % of one core:
     that thread is CPU-bound and is the bottleneck candidate.
   - *Count* = context switches in. *Ready* = time runnable but not scheduled (should be
     small with idle cores; if not, something else is competing for the CPU).
5. **Hotspots.** *CPU Usage (Sampled) > Utilization by Process, Thread, Stack*. Columns
   *Process, Thread Name, Stack, Weight (in view), % Weight*. Expand the stack of the
   bottleneck thread; *Weight* is milliseconds of samples. Use *View > Flame* on the
   stack column for an overview, and right-click a function > *View Callers / Callees >
   By Function* to gather a helper called from many places (`memcpy`, hashing).
   Kernel frames (`ntoskrnl`, `NtProtectVirtualMemory`, `MiFlush...`) under our stacks
   are our cost too: they are the price of page protection and mapping calls.
6. **Waits.** Back in *CPU Usage (Precise)*, arrange *New Thread Name, New Thread Stack*
   (the stack the thread was blocked on), then *Ready Thread Name, Ready Thread Stack*
   (who released it), sorted by *Waits (us) Sum*. This answers "what was it waiting for
   and who ended the wait". A wait under `WaitForSingleObject` readied by the GPU
   driver's thread is a wait for the card; readied by another of our threads is a
   hand-off between threads.
7. **Per frame.** Divide totals by the number of frames in the selected range (count
   present events: add the *Generic Events* table filtered to
   `Microsoft-Windows-DXGI` Present, or use the frame count of a PresentMon capture of
   the same length). Report ms per frame.
8. **Save.** *File > Export* the layout as `exports\cpu.wpaProfile` once, reuse it for
   every later trace; export the two tables to CSV; write the conclusion with the
   capture folder name.

**Proves:** where CPU time and blocked time of each thread went, with stacks.
**Does not prove:** that removing a hotspot shortens the frame: the next constraint
(card, another thread) may take over. Confirm with an unprofiled A/B run.
**Faster alternative for hotspots only:** Visual Studio > *Debug > Performance Profiler
> CPU Usage > attach*.

## Workflow 2: GPU bottleneck

**Question.** Is the card the limit, and which work on it is expensive?

1. **Is the card busy or starved?** (cheap, no injection)
   `.\Capture-PresentMon.ps1 -Seconds 30` and read *GPU busy* against frame time.
   GPU busy close to the frame time: the card is the limit. GPU busy well below it,
   with GPU wait high: the card is being fed late; go to workflow 3.
2. **When is it busy?** `.\Capture-GpuView.ps1 -Seconds 15 -Level light`, open
   `Merged.etl` in GPUView.
   - Top rows: the adapter's **hardware queue** (3D engine). Gaps = the card idle.
     Coloured packets belong to a process: click one for its context and duration.
   - Middle: per-process **context queues**. A queue that stays several packets deep
     means the CPU is ahead of the card (GPU-bound); a queue that is empty whenever the
     hardware queue is empty means the CPU is behind (CPU-bound / starvation).
   - Bottom: CPU threads. Select a gap in the hardware queue and look at what
     `victory-submit` was doing in exactly that interval.
   - *Tools > Statistics* gives per-context GPU time over the selected range.
3. **Which work is expensive?** One frame under a GPU debugger, other programs closed:
   - **Nsight Graphics > GPU Trace Profiler**: launch `victory.exe` with the protocol's
     arguments and environment, reach the scene, trigger a trace of a few frames. Read
     the timeline per queue and marker range; the unit utilisation rows say whether a
     range is limited by shading, memory bandwidth or something else on this card.
   - **PIX > GPU capture** of one frame, then *Collect Timing Data*: duration per event
     and per command list; sort the event list by duration. Use the pipeline view to
     see what a costly dispatch or indirect draw binds.
   - Group the result as "the title's own passes" versus "passes the layer adds"
     (hash / compare of card copies, uploads, copy-back): the split matters more than
     any single pass.
4. Cross-check against `VICTORY_GPU_TIMING=1` in Mandy's own log (time by command).

**Conclusions allowed:** the card is / is not the limiting resource in this scene;
which passes take the card's time; whether the queue is fed continuously.
**Not allowed:** absolute per-pass milliseconds from a replayed capture taken as live
numbers (replay has no CPU contention and different memory residency); anything about
VRAM pressure from timing alone (use Process Explorer's GPU memory and Mandy's log);
conclusions from a run where the capture tool itself pushed RAM into paging.

## Workflow 3: CPU-GPU synchronisation

**Question.** Are the CPU and the card waiting for each other instead of overlapping?

Capture: `.\Capture-Wpr.ps1 -Set sync -Seconds 15 -Tag cell` (CPU + GPU profiles in one
trace, readable in both WPA and GPUView). Read it in this order:

| Look for | Where | Sign |
|---|---|---|
| **CPU waiting for the card** (fence waits) | WPA *CPU Usage (Precise)*, bottleneck thread, *New Thread Stack* containing `WaitForSingleObject` / `ID3D12Fence::SetEventOnCompletion` paths, *Ready Thread Process* = `System` or the driver | Large *Waits Sum* per frame on those stacks |
| **Card waiting for the CPU** (starvation) | GPUView hardware queue gaps; WPA *GPU Utilization* by process under *Video* (name varies with WPA version) | Card idle while `victory-submit` is running |
| **Submission delay** | GPUView: time from a packet entering the context queue to entering the hardware queue | Long only when the card is busy; if long while idle, it is the scheduler or another process |
| **Serialisation** | WPA: two threads that never run at the same time; *Ready Thread* chains A wakes B wakes A | Work that could overlap is hand-in-hand; total CPU use near one core in a 16-thread machine |
| **Queue dependencies** | GPUView context queues of the same process | One queue (copy) always drains before another (direct) starts |
| **Resource synchronisation** | WPA stacks under our settle / read-back paths; Mandy's log lines about waits for title memory | Waits whose length tracks bytes copied back |
| **Present blocking** | PresentMon CPU wait; WPA stack of the title's render thread in Present | Render thread parked in Present for most of the frame: it is not the limit, whoever it waits for is |

Then draw the frame as intervals on one line (render thread, submission thread, card)
for two consecutive frames. If the card's busy interval starts only after the
submission burst ends, the frame is the **sum** of both; the goal of any change is to
make them overlap.

**Proves:** which side waits, for how long per frame, and on which call path.
**Does not prove:** how much frame time overlap would recover; the card's own work may
also be longer than the target.

## Workflow 4: memory

**Which tool.** RAMMap answers "what is in the machine's RAM" (system-wide, physical).
VMMap answers "what does Mandy's address space consist of" (one process, virtual and
its resident part). WPA answers "who allocated it and when" (`-Set memory`) and "was the
run paging" (hard faults). Counters (`Mem-Snapshot.ps1`) give the cheap time series.

**Snapshots**, same three points every time:

```powershell
.\Mem-Snapshot.ps1 -Tag before                 # Mandy not running; other programs as in a benchmark run
.\Mem-Snapshot.ps1 -Tag loaded -VMMap -RAMMap  # world visible (about 90 s)
.\Mem-Snapshot.ps1 -Tag play   -VMMap -RAMMap  # after 5 minutes in the scene
.\Mem-Snapshot.ps1 -Compare <loaded>\memory.json, <play>\memory.json
```

The VMMap / RAMMap scans freeze or slow the game for tens of seconds: never during a
timed run.

**Reading VMMap** (`vmmap64.exe -o mandy.mmp`):
- Top table per type: *Size* (reserved address space), *Committed*, *Private*, *Total
  WS* (in RAM), *Private WS*. Commit charge is what counts against the pagefile limit;
  working set is what is in RAM now.
- *Private Data* + *Heap*: our own allocations (staging, CPU copies, caches). *Shareable*
  and *Mapped File*: sections; the emulated console memory is expected here. *Image*:
  executables and DLLs. Large *Size* with small *Committed*: reservations (the title's
  16 GiB arenas) that cost nothing until touched.
- Sort the lower table by *Committed* or *Total WS*; note the ten largest regions with
  address, type and protection. Addresses are stable between runs of the same build,
  which is what lets you match them to arenas known from the project's notes.
- Compare: in a live session, F5 refreshes and *View > Show Changes* shows the delta
  since the previous snapshot. For saved `.mmp` files, export each with *File > Save As
  > .csv* into `exports\` and diff, or compare the top table by hand.

**Reading RAMMap** (`RAMMap64.exe -o system.rmp`):
- *Use Counts*: rows are what the page is used for, columns its state. *Active* = in a
  working set; *Standby* = cached, reusable without I/O; *Modified* = must be written to
  the pagefile before reuse; *Zeroed / Free* = immediately available.
- *Processes*: per process *Private, Standby, Modified, Page Table, Total*. Mandy's
  *Modified* + pagefile-backed standby is memory it owns that is no longer in RAM.
- *File Summary*: how much RAM the game's package files occupy as cache.
- Compare two `.rmp` by opening two RAMMap windows.

**Pressure** (any of these means the run was paging and its timings are suspect):
available under ~1 GB; *Zeroed + Free* near zero with a small *Standby*; a growing
*Modified* list; `page_reads_per_s` above ~100 in `memory.json`; in WPA (`-Set general`
or `cpu`) *Memory > Hard Faults* attributed to `victory.exe` during the scene.

**Growth.** Private bytes that keep rising between `loaded` and `play` with the scene
unchanged suggest a leak or an unbounded cache: find the caller with
`.\Capture-Wpr.ps1 -Set memory -Seconds 60`, WPA *Memory > VirtualAlloc Commit
LifeTimes*, group by *Process, Commit Stack*, filter to allocations still outstanding
at the end. Growth does **not** by itself mean a leak: streaming fills caches up to
their budget, working set also rises just because pages get touched, and standby
"used" memory is free memory. Stable private bytes with a rising working set is not
growth at all.

**Not visible in any of this:** dedicated VRAM contents (use Process Explorer's GPU
graph and Mandy's log), and which title subsystem owns a region (needs the project's
address notes).

## Workflow 5: frame pacing

```powershell
.\Capture-PresentMon.ps1 -Seconds 60 -Tag cell      # frames.csv + stats.json + summary
.\Frame-Stats.ps1 -Csv new\frames.csv -Against base\frames.csv
```

Sixty seconds of the steady scene (about 400 frames at 7 fps: the 99th percentile then
rests on only 4 frames, so capture 180 s when p99 is the question).

- **Median** frame time: the typical frame; the number to compare between changes.
- **p95 / p99**: how bad the bad frames are; what the player feels as hitching.
- **Frames over 2x median** and **over 1 s**: stutter count and its total duration.
- **Standard deviation** and the gap between mean and median: variability. A mean well
  above the median means a few very long frames.
- **Within target**: share of frames at or under 100 / 80 / 60 / 45 / 33.3 ms.
- **Present mode**: should be the same in compared runs (`Hardware: Independent Flip`
  when the borderless window covers the screen; `Composed: Flip` adds compositor latency).
- **GPU busy / GPU wait / CPU wait** medians: first hint of who waits for whom.

Average fps alone hides everything that matters here: 400 frames of 140 ms plus eight
of 900 ms average 6.3 fps, and so do 408 steady frames of 155 ms; the first one
hitches every few seconds. Always report median and p95 (or p99) together, in
milliseconds.

Limits: PresentMon sees presents, not simulation steps; with a layer that may present
a frame late, frame time is still the right pacing number but says nothing about
latency of input. The first seconds after a camera cut include streaming: discard them
or capture them as their own segment.

## Workflow 6: shader and pipeline cost

Two different costs, measured differently:

**Creation (CPU, at load or first use).** Symptom: frames of 1-6 s the first time a
scene is seen after the translator or the driver changed, gone on the next run.
- `.\Capture-Wpr.ps1 -Set cpu -Begin` before launching, play through the first
  sighting, `.\Capture-Wpr.ps1 -End -Tag pipelines`.
- WPA *CPU Usage (Sampled)*, filter stacks containing `CreateGraphicsPipelineState`,
  `CreateComputePipelineState`, `CreatePipelineState`, `LoadGraphicsPipeline`; the
  weight under the NVIDIA user-mode driver (`nvwgf2umx.dll`) below those calls is
  compilation. Count and total time per frame give the hitch budget.
- Mandy's log also counts pipelines "being made" per frame: the two must agree.
- A run in which pipelines were compiled is invalid as a benchmark run.

**Execution (GPU, every frame).**
- PIX GPU capture > select an event > *Pipeline* view: shaders (DXIL disassembly; the
  translator's output, no HLSL), root signature, bound descriptors and resources;
  *Collect Timing Data* for event durations.
- Nsight Graphics Frame Debugger for the same inspection; GPU Trace for which ranges
  are expensive and what limits them. Its shader profiler attributes time to source
  lines only for shaders with debug info, which translated shaders lack: expect
  per-shader, not per-line, numbers.
- Match a shader to Mandy's 16-hex-digit hash through the project's shader tools, then
  judge whether the translation is heavier than the original needs.

**Bindings.** In a capture, the descriptor table of an expensive draw shows whether it
samples what it binds. With bindless indexing the capture shows the whole heap as
reachable: which entries are actually sampled is not visible in PIX or Nsight; that is
what Mandy's own usage feedback measures.

**Limits:** capture size and RAM (see the inventory); the capturer must be present
before device creation; timings in replay are indicative only.

## Workflow 7: full session

One sitting that answers "where does the frame go" without the tools disturbing each
other. About 40 minutes. Other heavy programs closed, nothing compiling, one game.

| Step | Tool | Duration | Profiler overhead |
|---|---|---|---|
| 0. Preparation: `Check-Tools.ps1`; `Mem-Snapshot.ps1 -Tag before`; note build commit and switches | - | 2 min | none |
| 1. Baseline: unprofiled benchmark run per the protocol (median, p90 from Mandy's log) | Mandy | 5 min | none |
| 2. Second launch, reach the scene. `Mem-Snapshot.ps1 -Tag loaded` (counters only) | counters | 4 min | negligible |
| 3. Frame pacing | `Capture-PresentMon.ps1 -Seconds 60` | 1 min | low |
| 4. CPU and waits | `Capture-Wpr.ps1 -Set cpu -Seconds 20` | 1 min | moderate |
| 5. CPU-GPU sync | `Capture-Wpr.ps1 -Set sync -Seconds 15` | 1 min | moderate |
| 6. GPU queues (only if step 5 is unclear in WPA) | `Capture-GpuView.ps1 -Seconds 15` | 1 min | high |
| 7. Memory detail | `Mem-Snapshot.ps1 -Tag play -VMMap -RAMMap` | 2 min | freezes the game: last |
| 8. Close the game | - | - | - |
| 9. Third launch **under PIX or Nsight Graphics**, one GPU capture / trace of the scene | PIX / Nsight | 10 min | very high: its own run |
| 10. Analysis and write-up | WPA, GPUView | - | - |

Rules of the session:

- **One ETW capture at a time.** Steps 3-6 run one after another, never together (two
  kernel sessions with stacks inflate each other and the game).
- Check after each capture that the game's own fps line is back to the baseline before
  starting the next.
- Injection tools (step 9) get their own launch; never mix them with ETW captures.
- If `page_reads_per_s` is above ~100 in step 2, stop: fix memory pressure first, the
  rest would measure paging.
- Write the result as a frame budget: render thread, submission thread by phase, waits,
  card (title's passes / layer's passes), copy-back; in ms per frame, each line with
  the capture it came from. Compare with the previous session's budget, not with memory.
