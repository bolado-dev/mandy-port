# Tool inventory

State of the reference machine on 2026-11-28, as printed by `scripts\Check-Tools.ps1`
(run it again after installing or updating anything and correct this file).
"Verified" means the executable was found, its Authenticode signature is valid and it
started; it does **not** mean a capture of Mandy was taken with it. Where a capture has
not been taken yet, the entry says so.

Reference machine: Windows 11 Pro 10.0.26100, Ryzen 7 5800X, 32 GB, RTX 4060 8 GB,
driver 32.0.16.2101. The user account is an administrator but shells are not elevated by
default: everything marked "elevated" needs a UAC approval at the keyboard.

## Summary

| Tool | Status | Version | Kind | Elevated | Primary use for Mandy |
|---|---|---|---|---|---|
| WPR | installed | 10.0.26100.9711 (in-box), .9457 (toolkit) | Windows / ADK | yes | Record ETW traces |
| WPA | installed | 11.7.395 | ADK | no (to read) | **Primary CPU / waits / memory analysis** |
| xperf, wpaexporter | installed | 10.0.26100.9457 | ADK | yes (xperf capture) | Scripted capture and CSV export |
| GPUView | installed | 10.0.26100.9457 | ADK | yes (capture) | GPU queues, starvation, scheduling |
| PIX on Windows | installed, **outdated** | 2407.17-preview | installer | no | D3D12 GPU and timing captures |
| NVIDIA Nsight Graphics | installed | 2026.4.0 | installer | no | Frame debugger, GPU Trace |
| NVIDIA Nsight Systems | **not installed** | - | installer | yes (install) | System timeline with D3D12 / GPU rows |
| RAMMap | portable, in `RAMMap/` | 1.63 | Sysinternals | yes | Physical memory, standby, pressure |
| VMMap | portable, in `VMMap/` | 3.4 | Sysinternals | no | Mandy's address space |
| Process Explorer | portable, in `ProcessExplorer/` | 17.21 | Sysinternals | optional | Live threads, GPU and memory per process |
| PresentMon (console) | portable, in `PresentMon/` | 2.6.0 | Intel, MIT | yes | Frame times, pacing, GPU busy / wait |
| Visual Studio profiler | installed | VS 2022 17.12.4 | Visual Studio | no | Secondary CPU sampler |
| NVIDIA FrameView SDK | installed (came with the NVIDIA app) | 1.9 | - | - | Not used: PresentMon covers it |
| PerfView, HWiNFO, CapFrameX | not installed | - | - | - | See "Evaluated, not installed" |

## Windows Performance Toolkit: WPR, WPA, xperf

- **Purpose.** WPR records Event Tracing for Windows (ETW) sessions for the whole
  system; WPA reads the `.etl` and is the main analysis tool of this toolkit.
- **Installed.** Yes. `C:\Program Files (x86)\Windows Kits\10\Windows Performance Toolkit\`
  (`wpr.exe`, `wpa.exe`, `xperf.exe`, `wpaexporter.exe`, `gpuview\`). Windows also ships
  `C:\Windows\System32\wpr.exe`. Installed as a feature of the Windows ADK
  10.1.26100 (winget shows 10.1.28000 available; not needed).
- **Official source.** <https://learn.microsoft.com/windows-hardware/get-started/adk-install>
  (ADK installer, tick only "Windows Performance Toolkit"), or
  `winget install Microsoft.WindowsADK`. WPA alone is also in the Microsoft Store.
- **Permissions.** Recording needs elevation. Reading a trace does not.
- **Profiles used** (`wpr -profiles` lists all): `CPU` (sampled stacks every 1 ms,
  context switches with stacks, ready-thread), `GPU` (DxgKrnl: queues, fences,
  presents), `VirtualAllocation`, `ResidentSet`, `DiskIO`, `FileIO`, `GeneralProfile`.
  `scripts\Capture-Wpr.ps1` maps them to `-Set cpu|sync|memory|resident|io|general`.
  No custom `.wprp` is kept: the built-in profiles cover the questions so far, and a
  profile file is one more thing to keep in step with Windows versions.
- **Measures.** CPU time by process / thread / stack; why and how long each thread was
  not running and who woke it; context switches; hard faults; VirtualAlloc commit by
  call stack; disk and file I/O; DPC/ISR; with `GPU`, per-process GPU engine use and
  queue events.
- **Does not measure.** What the GPU executes inside a command list (use PIX / Nsight
  Graphics); time per D3D12 call unless it shows in sampled stacks; anything inside the
  title's own code by name: the title is a stripped console executable, so its frames
  appear as addresses in the module (resolve them with the project's disassembly notes).
- **Symbols.** Set `_NT_SYMBOL_PATH` before opening WPA, or stacks are bare addresses:
  `srv*C:\symbols*https://msdl.microsoft.com/download/symbols;<repo>\target\diag`.
  `victory.pdb` is next to `victory.exe` in the `diag` profile. Mandy names its threads,
  so add the **Thread Name** column.
- **Save / export / compare.** The `.etl` is the saved trace. In WPA, *File > Export*
  saves the analysis layout (`.wpaProfile`); a table exports to CSV from its menu or
  with `wpaexporter.exe -i trace.etl -profile x.wpaProfile -outputfolder exports\`.
  Two traces: open both in one WPA instance and use *Window > New Comparative Analysis
  View* (shows the difference between the same table of two traces), or export the same
  table from both and diff the CSV.
- **Overhead.** `CPU` records a stack on every context switch as well as every
  sample, so its cost and the trace size grow with how often Mandy's threads block
  (not measured on Mandy yet: note the size of the first trace here). `VirtualAllocation`
  and `GPU` add more. Never take benchmark numbers from a traced run.
- **Mandy capture taken?** Not yet with these scripts (they need an elevated shell).

## GPUView

- **Purpose.** Timeline of the GPU's hardware and per-context software queues next to
  the CPU threads: shows when the card is idle, who filled the queue and what each
  thread did meanwhile.
- **Installed.** Yes, with the toolkit: `...\Windows Performance Toolkit\gpuview\GPUView.exe`,
  capture script `gpuview\log.cmd`. Source: same ADK feature as WPA.
  Documentation: <https://learn.microsoft.com/windows-hardware/drivers/display/using-gpuview>.
- **Permissions.** Capture elevated; viewing not.
- **Capture.** `scripts\Capture-GpuView.ps1` (runs `log.cmd <level>`, waits, runs it
  again to stop and merge into `Merged.etl`). Levels: `min`, `light`, normal, `verbose`.
- **Measures.** Queue depth per context, time each packet waited and ran, present
  packets and vsync, fence waits (`DxgKrnl` sync objects), CPU thread run / ready state.
- **Does not measure.** Which draw or shader is expensive; anything in user mode beyond
  stacks. With hardware-accelerated GPU scheduling on, the "hardware queue" is what the
  driver reports, not exact silicon activity.
- **Limits.** Traces are huge (1-3 GB for 15 s at normal); keep to 10-20 s. The UI is
  old and slow on big traces; the same `.etl` also opens in WPA.
- **Mandy capture taken?** Not yet.

## PIX on Windows

- **Purpose.** Microsoft's D3D12 debugger and profiler: GPU captures (replayable frames
  with every call, state and resource) and timing captures (CPU / GPU timeline).
- **Installed.** Yes but old: `C:\Program Files\Microsoft PIX Preview\2407.17-preview\`
  (`WinPix.exe`, command line `pixtool.exe`). winget offers 2611.19:
  `winget upgrade Microsoft.PIX` (elevated). **Recommended before relying on it**: a
  2024 preview with a 2026 driver is the likeliest thing here to misbehave.
- **Official source.** <https://devblogs.microsoft.com/pix/download/>.
- **Permissions.** None for captures of a same-user process. Timing captures that
  include kernel context switches need elevation.
- **GPU capture.** The capturer must be in the process before the D3D12 device is
  created: launch `victory.exe` from PIX (*Launch Win32*, arguments and working
  directory as in the benchmark protocol) or `pixtool launch <exe> ... take-capture`.
  Attaching later only allows timing captures. Gives the event list (every D3D12 call
  per command list), pipeline state, bound resources, shader source / disassembly
  (Mandy's DXIL comes out of its translator: there is no HLSL), and per-event GPU
  durations when "Collect Timing Data" is run on the capture.
- **Timing capture.** CPU samples and context switches per thread next to GPU work per
  queue. Named regions only exist if the application emits PIX events; Mandy does not,
  so the timeline shows threads and D3D12 queue activity without names for our phases.
  (Adding markers is a runtime change, outside this toolkit.)
- **Does not measure.** System-wide memory pressure; anything about other processes.
- **Limits for Mandy.** A frame has ~6,700 indirect draws, ~2,000 dispatches and a
  descriptor heap of a million entries: a GPU capture is several GB (a RenderDoc capture
  of the same scene was 3 GB) on a machine where the game already leaves ~1 GB of RAM
  free. Capture one frame, with other programs closed. Replay timing on a card whose
  8 GB are already full will not match live timing. Captures contain game content: local only.
- **Mandy capture taken?** Not yet.

## NVIDIA Nsight Graphics

- **Purpose.** NVIDIA's frame debugger and GPU profiler for D3D12 / Vulkan.
- **Installed.** Yes, 2026.4.0: `C:\Program Files\NVIDIA Corporation\Nsight Graphics 2026.4.0\host\windows-desktop-nomad-x64\`
  (`ngfx-ui.exe` interface, `ngfx.exe` command-line launcher, `ngfx-capture.exe`,
  `ngfx-replay.exe`).
- **Official source.** <https://developer.nvidia.com/nsight-graphics> (free download).
- **Permissions.** None for a same-user process.
- **Activities.** *Frame Debugger* (draw-by-draw scrubbing, pipeline and resource
  inspection, shader view), *GPU Trace Profiler* (a few frames with per-pass and
  per-call GPU time and NVIDIA hardware unit utilisation: where the card is limited,
  not only how long), *Graphics Capture* (a capture file replayed outside the
  application, which is how to profile without the application's CPU cost).
  It launches the target with its interception layer injected, like PIX.
- **Measures.** GPU time per event with vendor counters PIX cannot read; the card's
  internal bottleneck per range; frame structure.
- **Does not measure.** CPU-side cost of our submission (WPA does), memory pressure.
- **Limits for Mandy.** Same size and RAM caveats as PIX. Injection into a process that
  also runs an unmodified console executable with its own guard pages and exception
  handlers is not guaranteed to work: **unverified**. If the game does not start under
  it, use GPU Trace's attach-free alternatives last and record the failure here.
- **Mandy capture taken?** Not yet.

## NVIDIA Nsight Systems

- **Status.** **Not installed.** It is not in winget (only Nsight Compute is, which is
  for CUDA kernels and does not apply). The installer comes from
  <https://developer.nvidia.com/nsight-systems> (free; the site may ask for an NVIDIA
  Developer login) and needs elevation, so it was left for the machine's owner.
  After installing, `Check-Tools.ps1` looks for
  `C:\Program Files\NVIDIA Corporation\Nsight Systems <version>\`.
- **What it would add** (from NVIDIA's documentation, unverified here): one timeline
  with CPU sampling and thread states (ETW), D3D12 API calls, GPU workload per command
  list, WDDM queues and VRAM use, and frame-stutter detection. It overlaps WPA + GPUView;
  its value is putting D3D12 calls and GPU workloads on the same axis.
- **CUDA.** Its CUDA, cuDNN, TensorRT and NVTX rows do not apply: Mandy uses none.
- **Applicability to verify once installed.** D3D12 tracing injects into the launched
  process (same caveat as Nsight Graphics); process launch must go through `nsys` or the
  interface; trace size with ~11,000 GPU commands per frame; overhead of API tracing on a
  submission thread that is already the bottleneck. Start with CPU sampling + WDDM rows
  only, add D3D12 tracing second.

## RAMMap

- **Location.** `tools/profiling/RAMMap/RAMMap64.exe`, version 1.63, Microsoft-signed.
  Details and command lines: [RAMMap/README.md](RAMMap/README.md).
- **Source / install.** <https://learn.microsoft.com/sysinternals/downloads/rammap>;
  portable, fetched by `Get-Tools.ps1`; not committed (licence). Elevated.
- **Measures.** Physical RAM of the machine by use (process private, mapped file,
  shareable, page table, paged / nonpaged pool, driver locked, kernel stack, metafile)
  and state (active, standby, modified, zeroed, free); per-process physical totals;
  which files occupy the cache; standby list by priority.
- **Does not measure.** Virtual size, commit charge by region, who allocated what
  inside Mandy (VMMap, WPA), GPU memory, or anything over time: it is a snapshot.
- **Relevance.** Decides whether a slow run was paging: little *Zeroed + Free*, small
  low-priority *Standby* and a large *Modified* list mean pressure. Shows how much of
  Mandy is really in RAM versus pushed to the pagefile, and how much RAM the game's
  files hold as standby.

## VMMap

- **Location.** `tools/profiling/VMMap/vmmap64.exe`, version 3.4, Microsoft-signed.
  Details and command lines: [VMMap/README.md](VMMap/README.md).
- **Source / install.** <https://learn.microsoft.com/sysinternals/downloads/vmmap>;
  portable, fetched by `Get-Tools.ps1`; not committed (licence). No elevation for Mandy.
- **Measures.** Per region of one process: type (Image, Mapped File, Shareable, Heap,
  Managed Heap, Stack, Private Data, Page Table, Unusable, Free), size (reserved),
  committed, private, total and private working set, protection, the mapped file or
  heap id; fragmentation view; with *Launch and trace* (not attach) the call stacks of
  allocations.
- **Does not measure.** Physical state of other processes, GPU memory (dedicated VRAM
  is not in the address space; only the shared-memory views of it are), or change over
  time unless you take several snapshots.
- **Relevance.** Mandy emulates the console's unified memory with sections mapped at
  fixed addresses, so most of the title's memory should appear as **Shareable** or
  **Mapped File**, not Private Data; staging buffers, our card copies' CPU side and Rust
  heaps appear as Private Data / Heap. That split is the question behind the 17-19 GB of
  private bytes versus 20-24 GB of working set measured so far.

## Process Explorer

- **Location.** `tools/profiling/ProcessExplorer/procexp64.exe`, version 17.21,
  Microsoft-signed, portable (fetched by `Get-Tools.ps1`, not committed).
  Source: <https://learn.microsoft.com/sysinternals/downloads/process-explorer>.
- **Permissions.** Runs without elevation for same-user processes; *File > Show Details
  for All Processes* (elevated) for system-wide GPU and I/O figures.
- **Use.** Find the right `victory.exe` (command line in the tooltip / Image tab);
  *Threads* tab for live CPU per thread with names and stacks (set symbols in *Options >
  Configure Symbols* to the same path as WPA); *GPU Graph* tab for dedicated / committed
  GPU memory and engine use of the process; *Performance* tab for private bytes, peak,
  working set, page faults, handles; lower pane (Ctrl+D / Ctrl+H) for DLLs and handles.
- **Does not measure.** History: it is a live view with no recording.
- **Relevance.** The quick look before deciding which capture to take: which thread is
  pegged, whether VRAM is at the limit, whether a second `victory.exe` is alive.

## PresentMon

- **Location.** `tools/profiling/PresentMon/PresentMon-2.6.0-x64.exe` (console
  application only), signed by Intel Corporation, SHA-256
  `B2A706BC6AD475749E3B7E3409263AA1E6906D45BDCF993F6DBC0F660188F1AF`.
  Source: <https://github.com/GameTechDev/PresentMon/releases> (MIT licence). The 170 MB
  installer with the overlay and service was **not** installed: the console tool gives
  the same per-frame data without a background service.
- **Permissions.** Elevated, or a member of the *Performance Log Users* group.
- **Measures.** One CSV row per presented frame: time between presents, present mode,
  CPU busy and CPU wait of the presenting thread per frame, GPU time, GPU busy, GPU
  wait, GPU latency, display latency, dropped frames. Works on any process from outside,
  through ETW: nothing is injected.
- **Does not measure.** Why a frame was long. "CPU busy" is the time between presents
  minus waits on the presenting side; in Mandy the title's render thread mostly waits in
  Present while our submission thread works, so read CPU busy / wait together with a WPA
  trace, never alone.
- **Capture / export.** `scripts\Capture-PresentMon.ps1 -Seconds 60 -Tag x` writes
  `frames.csv` and `stats.json`; `scripts\Frame-Stats.ps1` computes the distribution
  and compares two CSVs.
- **Mandy capture taken?** Not yet (needs elevation). `Frame-Stats.ps1` was checked on
  a synthetic CSV with 2.x column names.

## Visual Studio profiler

- **Installed.** Visual Studio Community 2022 17.12.4 with the Diagnostics Hub
  (`...\Team Tools\DiagnosticsHub\Collector\VSDiagnostics.exe`).
- **Use.** *Debug > Performance Profiler > CPU Usage*, attach to `victory.exe`: a
  friendlier call tree than WPA for our Rust code with `victory.pdb`.
- **Why secondary.** Same sampling data as WPA's CPU profile without waits, ready-thread
  or system context. Use it for a quick hotspot list; use WPA for anything about waiting.

## Built into Windows

- **Performance counters.** `Mem-Snapshot.ps1` reads them through WMI (language
  independent). For a time series: `typeperf` / `logman` with counter paths, which are
  localised on this machine (Spanish), or WPA.
- **Resource Monitor** (`resmon`): live hard faults per second by process, disk queue,
  commit. Enough to see paging without a capture.
- **Task Manager**: GPU engine and dedicated memory per process; fine for a glance.

## Built into Mandy (existing, unchanged)

Not external tools, but the cheapest evidence and the reference the tools above must
agree with: the log's `usual frame` line (render thread, submission thread, card), the
`fps,` lines, `VICTORY_GPU_TIMING=1` (the card's time by command, diagnostic only:
slows the game ~2.5x), `VICTORY_PROFILE=1`, `VICTORY_CYCLE_STATS=1`. The D3D12 debug
layer, GPU-based validation and DRED (`VICTORY_D3D12_DEBUG`, `_GBV`, `_DRED`) are for
correctness and device-loss diagnosis: never on in a timing run.

## Evaluated, not installed

| Tool | Why not |
|---|---|
| PerfView | Strongest for .NET and for scripted ETW collection. Mandy is native Rust; WPA reads the same events. Would only earn its place for automated stack-diff reports. |
| HWiNFO | Sensors (temperatures, clocks, power limits, PCIe link). Worth installing **only** if throttling is suspected: a 5800X or 4060 that throttles would look like a regression. Until then `nvidia-smi` and Task Manager answer it. |
| CapFrameX | A front end for PresentMon with charts. `Frame-Stats.ps1` gives the same statistics without another installation. |
| NVIDIA FrameView (the application) | PresentMon-based. Redundant; the SDK that is already on the machine is not used. |
| PresentMon installer (overlay + service) | 170 MB and a background service for data the 1 MB console tool already gives. |
| Nsight Compute | CUDA only. Not applicable. |
| RenderDoc | Not a profiler. Already used in this project for frame inspection; its counters returned nothing on this machine. |
