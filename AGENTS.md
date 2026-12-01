# AGENTS.md: context for AI assistants

Read this before touching the code. It explains what Mandy Port is, how a frame flows through it, where the time goes, and the rules of the project. `CLAUDE.md` points here.

## What this is

Mandy Port runs the Xbox Series build of a console game on Windows PCs. It is a fork of VIctory (see `CREDITS.md` and `docs/fork-history.md`). It is an HLE compatibility layer written in Rust, not an emulator:

- The title's x86-64 code runs **natively, in process**. The loader (`crates/victory-loader`, `crates/victory-pe`) maps the console executable. The HLE (`crates/victory-hle`) answers its system calls: memory (`modules/xmem.rs`), files and DirectStorage, input (`modules/gameinput.rs`), threads, and the network (blocked).
- **D3D12.X** (the console's Direct3D) is served by the host's **D3D12** in `crates/victory-gpu`.
- **Shaders** (GFX10/RDNA2 machine code) are translated to **DXIL** by `crates/victory-shader` (`gfx10/` decodes, `ir.rs`, `structure.rs` control flow and masks, `emit/lower.rs` lowers to DXIL). Translations are cached on disk.
- `apps/victory` is the CLI (`run`, `translate --warm all`, `upscaler-check`); `xtask` holds repo checks, including the no-game-data policy.

No game data is in this repository, and none may be added (`xtask/src/policy.rs`, `.githooks/pre-commit`). Users supply their own legally obtained copy.

## The hard problem: unified memory

The console has one memory shared by CPU and GPU. A PC has RAM and VRAM joined by PCIe. The layer emulates unified memory:

- **Host copies.** For each piece of title memory the GPU reads, there is a host copy in a D3D12 resource. Before each submission the layer finds what the title wrote and refreshes those copies. It finds writes through write-watch, page guards (`watch.rs`), a dirty-page plane (`plane.rs`, `VICTORY_DIRTY_PLANE`) and a journal. `shadow.rs` and `host.rs` are the core.
- **Copy-back.** Shader writes go back to title memory on a relay thread (`host.rs`, `relay_*`). Static RE found that the CPU only reads GPU results through the engine's `CpuReadBack` buffers. So `VICTORY_WC_NO_BACK=1` with `VICTORY_WC_READBACK=1` leaves write-combined memory on the card and copies back only those buffers (`wc.rs`).
- **Title memory regions** (`zerocopy.rs` names them):
  - arena i2 (#3) and the pool of 64 KiB blocks (#367, ~1.8 GB) are write-combined; the CPU never reads them. #367 maps most pages twice (aliasing by lifetime phase).
  - The 32-bit heap (#8) is ~185 MB.
  - Two 16 GiB reserves hold resources.
- **Zero copy** (`VICTORY_ZERO_COPY`) places pools in GPU_UPLOAD heaps (Resizable BAR) at the title's addresses. Heaps must be ≤1 GiB and addresses below 40 bits. **The CPU must never read GPU_UPLOAD or write-combined memory** (~0.09 GB/s; it froze the relay). The #367 aliases still hang the card. `VICTORY_L0_POOLS=heap32` puts the 32-bit heap in system-memory L0 heaps instead, which is stable.

## How a frame flows

1. The title's render thread drives about 5 recording threads. They call our command-list methods (`list.rs`, `draw.rs`, `indirect.rs`), which record into `HostList` steps. **This is the current bottleneck**: ~10,800 calls per thread per frame at ~5.3 µs each, mostly building descriptor tables (`draw.rs`, `fn tables`). `VICTORY_LIST_PROFILE=1` prints the cost per method and phase.
2. The submitting thread prepares each submission. It refreshes host copies, runs fills, textures and descriptor-heap sync, then executes on the host queue. `VICTORY_SUBMIT_STATS=1` prints the "submit parts per frame" breakdown.
3. The relay thread lands shader writes and sets the title's fence values. The title keeps at most one frame in flight and waits by polling fence memory (MWAITX).
4. Present copies the title's back buffer to the swap chain. DLSS SR and frame generation are optional through Streamline (`streamline.rs`, `VICTORY_DLSS`, `VICTORY_FRAMEGEN`). The title's own upscaler is FSR4, Quality mode only (1280x720 → 1080p on the Series S profile).

Textures are host copies made level by level on demand (`tiles.rs`), evicted by LRU (`texuse.rs`, `texchurn.rs`) and picked bindlessly through the mirrored descriptor heap (`descriptor.rs`, `descriptor/host.rs`).

## Switches

Almost everything new sits behind a `VICTORY_*` environment variable that is **off by default**. A change becomes default only after measurement, through `DEFAULT_ENV` in `apps/victory/src/main.rs`. Grep a switch name to find its code and its doc comment.

Best measured configuration on an RTX 4060 8 GB with a Ryzen 7 5800X, Series S profile (~88 ms/frame median, image correct):

```
VICTORY_STEPS_COMPACT=1 VICTORY_LIGHT_REFRESH=1 VICTORY_GUARD_PRIVATE=1 VICTORY_HEAP32_FAST=1
VICTORY_TEXTURE_CHECK_FAST=1 VICTORY_DIRTY_PLANE=3 VICTORY_FILL_JOIN=1 VICTORY_TEXTURE_KEEP_SAMPLED_MS=3000
VICTORY_TEXTURE_STEADY=1 VICTORY_BIND_CACHE=1 VICTORY_FAST_HASH=1 VICTORY_LOOKUP_TLS=1 VICTORY_SUBMIT_STATS=1
VICTORY_ALLOC_COUNT=0 VICTORY_L0_POOLS=heap32 VICTORY_POOL_BITS=1 VICTORY_COPY_AHEAD=3
VICTORY_WC_NO_BACK=1 VICTORY_WC_READBACK=1 VICTORY_ROOM_SAMPLED=1 VICTORY_LRU_DRAWN_AGE=1
VICTORY_TILES_TAIL_ALWAYS=1 VICTORY_LATE_LAND=1
```

Known: without `VICTORY_SUBMIT_STATS=1` this configuration loses the device after 2-3 minutes. A timing race is suspected and has not been found.

Measured with no gain or broken (do not repeat without a new reason): `VICTORY_THIN` (device lost), `VICTORY_PRESENT_QUEUED`, `VICTORY_TABLE_DIRECT`, `VICTORY_HEAP_WINDOW`, `VICTORY_CBV_RAW`, `VICTORY_TABLE_CACHE` (slower, washed-out image), `VICTORY_RESERVE_QUIET` (correct, −9 ms of preparation, no frame gain), `VICTORY_TEXTURE_QUEUE_FAST`. `VICTORY_RENDER_SCALE` other than the default only works with DLSS, because FSR4 rejects other sizes and the title divides by zero.

## Build, run, measure

- Build: `cargo build --profile diag -p victory --features diagnostics`. The `diagnostics` feature is needed for automatic key presses (`VICTORY_KEYS`) and captures. Without it the game stays at the menu.
- Any change in `crates/victory-shader` invalidates the shader cache. Re-warm with `victory translate <game files> --warm all` (~5 min) before running.
- Hardware notes for NVIDIA: 32-lane waves (`VICTORY_HOST_WAVE=32`); the descriptor heap is capped at 1,000,000 (`VICTORY_VIEW_LIMIT=999999`); a view index past the heap hangs the GPU.
- Measuring: only one game instance fits in 8 GB of VRAM. Never compile while a measured run is going. Use the same scene every time: the idle prison cell after the prologue, last 90 s of a 7-minute run. Two runs filter a change; three adopt it. Read only the summary lines of `victory.log` (`fps, … ms/frame`, `submit parts per frame`, `list methods per frame`), never the whole log.
- `tools/profiling/` has WPR, PresentMon, RAMMap and VMMap helpers, and `BENCHMARK_PROTOCOL.md`.

## Rules for contributors and agents

- **Mandatory, before any work on a plan task:** claim it in [docs/task-status.md](docs/task-status.md). Set it to `en curso` with your name, the date and your branch, and commit and push that change alone before writing code. When you finish or stop, update its row with the state and the measured result. Never take a task someone else has `en curso`.

- No game files, dumps, shaders or extracted assets in commits.
- Every behaviour change goes behind an off-by-default switch until measured. Report numbers with the configuration and the commit.
- Large files: `host.rs`, `draw.rs`, `shadow.rs` and `emit/lower.rs` are huge. Search first, then read only the range you need.
- Look at an actual frame before claiming an image is correct. A loading-screen illustration is not the 3D world.

## Where to look next

The full phased plan (diagnosis, settings, ports, textures, memory, recording, GPU, stability) is in [docs/optimization-plan.md](docs/optimization-plan.md), in Spanish.

The open problems, in order of payoff:

1. Recording cost per call, mainly building descriptor tables for constant views 16-byte aligned and indices past the NVIDIA heap cap. Promising approach: shader-side descriptor records, as in the VIctory-xmem fork.
2. Zero copy for #367 with its aliases.
3. The device-lost race without `SUBMIT_STATS`.
4. Texture popping: usage marks miss textures read through descriptor tables.
