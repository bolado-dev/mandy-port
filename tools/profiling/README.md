# Profiling toolkit

Tools, scripts and procedures for finding where Mandy's frame time, CPU time, GPU time
and memory go on Windows. Nothing here changes the runtime: it only observes it.

Reference machine: Windows 11 Pro 26100, Ryzen 7 5800X (8 cores / 16 threads), 32 GB,
NVIDIA RTX 4060 8 GB (PCIe 4.0 x8, Resizable BAR off), driver 32.0.16.2101.

| File | What it is |
|---|---|
| [TOOL_INVENTORY.md](TOOL_INVENTORY.md) | Every tool: installed or not, version, where, what it can and cannot tell us. |
| [WORKFLOWS.md](WORKFLOWS.md) | Step-by-step procedures: CPU, GPU, CPU-GPU sync, memory, frame pacing, shaders, full session. |
| [BENCHMARK_PROTOCOL.md](BENCHMARK_PROTOCOL.md) | How to take numbers that can be compared, and when a difference counts. |
| [reference/](reference/README.md) | Official documentation links and the columns worth knowing. |
| `scripts/` | Capture and analysis scripts (below). |
| `captures/`, `exports/` | Output. Ignored by git: traces are hundreds of MB. |
| `RAMMap/`, `VMMap/`, `ProcessExplorer/`, `PresentMon/` | Portable tools. The executables are **not committed** (see below). |

## First use

```powershell
tools\profiling\scripts\Get-Tools.ps1     # fetches the portable tools that are missing, checks their signatures
tools\profiling\scripts\Check-Tools.ps1   # what is installed, which version, where
```

The executables are not in the repository on purpose: the Sysinternals licence does not
allow redistribution, and the repository's own rule ignores `*.exe`. `Get-Tools.ps1`
downloads them from Microsoft (`download.sysinternals.com`) and Intel's GitHub releases
and deletes anything not signed by the expected publisher.

## Scripts

| Script | Needs elevation | What it does |
|---|---|---|
| `Check-Tools.ps1` | no | Inventory of the tools on this machine. |
| `Get-Tools.ps1` | no | Fetches RAMMap, VMMap, Process Explorer and PresentMon. |
| `Capture-Wpr.ps1 -Set cpu\|sync\|memory\|resident\|io\|general -Seconds N` | yes | ETW trace for WPA. |
| `Capture-GpuView.ps1 -Seconds N -Level light` | yes | GPUView trace (GPU queues and scheduling). |
| `Capture-PresentMon.ps1 -Seconds N` | yes | Per-frame CSV of Mandy plus the distribution. |
| `Frame-Stats.ps1 -Csv a [-Against b]` | no | Median, p90, p95, p99, stutter of a PresentMon CSV; compares two. |
| `Mem-Snapshot.ps1 -Tag x [-VMMap] [-RAMMap]` | only `-RAMMap` | System and process memory counters to JSON; optional VMMap/RAMMap snapshot files. `-Compare a,b` prints the change. |

Scripts that need elevation relaunch themselves in an elevated window; the UAC prompt has
to be approved at the keyboard. Every capture goes to `captures\<date-time>-<kind>-<tag>\`
with a `capture.json` saying what was running and with which `VICTORY_*` switches.

Mandy's process is `victory.exe` (the binary keeps its original name); the game is the
one whose command line contains ` run `.

## Rules

1. One thing at a time. A profiler changes what it measures: benchmark numbers come from
   runs with **no** profiler attached ([BENCHMARK_PROTOCOL.md](BENCHMARK_PROTOCOL.md)).
2. Capture the steady scene, not the load, unless the load is the question.
3. Write down the conclusion and what it rests on, not just the trace. Traces get deleted.
4. Nothing from the game goes in a capture you share: GPU captures contain its textures
   and shaders, memory snapshots its file names. `captures/` and `exports/` stay local.
