# Frame pipeline: source audit of one frame in Mandy

> Audit of 2026-11-28 at commit `a1fbf37e`. Assembled from three read-only source audits (notes kept outside the repository). 559 `file:line` references were checked mechanically after writing: every file exists and every line is within its file; for 516 a function or symbol named on the same line of this document appears within 30 lines of the cited line; the other 43 are rows that cite several places at once and were not checked one by one. Line numbers drift with every commit: search for the function name.


This document is a source audit of the complete execution path of one title frame in Mandy (binary and crates are named `victory`). It follows the path from the title's D3D12.X call to host command recording, deferred steps, submission, the host queue and card, copy-back into title memory, and present. It describes what the code does. It does not propose or recommend optimizations.

## 1. Scope, method, and how to read the marks

### 1.1 Method

The text is built from three read-only audit passes of the source tree (notes A: recording and draw pipeline; B: memory coherence; C: submission, synchronization, present, threads). Each pass read the code and recorded `path:line` and function names. Nothing was built, run, or edited. A few points where the notes disagreed or needed a check were settled by reading the source (listed in section 1.4). All paths are repo-relative. Line numbers are as read; a line number prefixed with `~` is approximate (about +-5 lines).

### 1.2 Status marks

| Mark | Meaning |
|---|---|
| CONFIRMED | The code at that location was read and says what the row says. |
| INFERRED | Concluded from surrounding code, comments, or names; the code was not read to the end of the claim. INFERRED is never upgraded in this document. |

In tables the mark is a column. In prose it appears as "(inferred)". Where a statement has no mark it is CONFIRMED by a citation next to it.

### 1.3 Switches the measurement scripts set are OFF by default in the code

This is the most important caveat for reading the performance numbers in this document.

Notes B and C found that the following switches, which the project's measurement scripts always set, are OFF by default in the code. None of them is in `DEFAULT_ENV` at `apps/victory/src/main.rs:137-171`:

`VICTORY_ASYNC_SUBMIT`, `VICTORY_QUEUE2`, `VICTORY_COPY_FAST`, `VICTORY_REFRESH_EDGES`, `VICTORY_WATCH_4K`, `VICTORY_GUARD_CACHE`, `VICTORY_GUARD_WALK`, `VICTORY_ALIAS_BACK`, `VICTORY_TEXTURE_NO_WAIT`, `VICTORY_INDIRECT_BATCH`, `VICTORY_MERGE_RUNS`, `VICTORY_HEAP_SYNC_BATCH`.

I re-read `DEFAULT_ENV` for this audit. It contains only: `VICTORY_TEXTURE_LRU`=1, `VICTORY_TEXTURE_LRU_DEMAND`=1, `VICTORY_CARD_ROOM_RELEASE_S`=20, `VICTORY_TILE_HEAP_MB`=16, `VICTORY_TILES_SMALL_WHEN_FULL_MB`=256, `VICTORY_TEXTURE_ORDER`=gone, `VICTORY_TEXTURE_ALIVE_WHEN_FULL`=1, `VICTORY_MERGE_MASK`=1, `VICTORY_FILL_AHEAD`=learn, `VICTORY_SECTION_MB`=2, `VICTORY_PLACED_SHAPES`=1, `VICTORY_TEXTURE_USE`=1 (`apps/victory/src/main.rs:137-171`, applied before any thread starts at `main.rs:174-179`). `VICTORY_MERGE_RUNS` has a code default of 512 (note B, `crates/victory-gpu/src/host.rs:4820`, `stale_under_flights`), the scripts raise it.

Consequence: a launch without the scripts' environment follows different paths from the measured ones. Where the paths differ this document describes the default path first, then the scripts' path. The measurements cited in this document were all taken with the measurement scripts' switch set (the scripts' set). The value the scripts give to `VICTORY_QUEUE2` is not recorded in the notes (the code defines bits 1 and 2 of its value, section 9.6), so the exact QUEUE2 path of the measured runs is not verified.

Defaults that decide the path (all CONFIRMED, notes B and C):

| Switch | Code default | Effect on the frame path | Source |
|---|---|---|---|
| `VICTORY_RELAY` | on (unless `=0` or `keeps()`) | Flights are not waited for; landing runs on `victory-relay`. Forces `late_stage()` = 3 when `VICTORY_LATE_WAIT` is unset; 0 under `VICTORY_GPU_TIMING` | `crates/victory-gpu/src/shadow.rs:1264` `relay`; `crates/victory-gpu/src/host.rs:3213` `late_stage` |
| `VICTORY_ASYNC_SUBMIT` | off | Without it, the title thread that calls ExecuteCommandLists runs `Host::submit` itself. With it, the thread `victory-submit` does | `crates/victory-gpu/src/queue.rs:424` `behind` (also needs `host::late()` and `cuts()`) |
| `VICTORY_PRESENT_QUEUED` | off | Present is run on the submit thread only when set (needs ASYNC_SUBMIT) | `crates/victory-gpu/src/queue.rs:638` `queue_present` |
| `VICTORY_QUEUE_WAIT`, `VICTORY_SPLIT_WAITS`, `VICTORY_CUT_WAITS`, `VICTORY_WAIT_FORCE` | on | Value-wait handling in the queue | `crates/victory-gpu/src/queue.rs:131-181` |
| `VICTORY_INDIRECT_BATCH`, `VICTORY_INDIRECT_WINDOW` | off | Default ExecuteIndirect path is the per-call clamp dispatch | `crates/victory-gpu/src/draw.rs:544` `batching`, `:341` `windows` |
| `VICTORY_ASK_ONCE`, `VICTORY_CARD_BUFFERS`, `VICTORY_CARD_HASH64`, `VICTORY_LOOKUP_CACHE`, `VICTORY_TEXTURE_GUARD`, `VICTORY_HEAP_SYNC`, `VICTORY_HEAP_TEXTURES`, `VICTORY_DSTORAGE_AT_SUBMIT` | on | See sections 6 and 11 | notes B, A |

### 1.4 The configuration this audit describes

Two configurations are described. Where they do not differ the text says nothing.

- **Default**: environment without the measurement scripts: `DEFAULT_ENV` above, relay and late submission on, ASYNC_SUBMIT off, so the title thread that calls Execute runs `Host::submit`.
- **Scripts' set**: the default plus the twelve switches in section 1.3, notably ASYNC_SUBMIT on (thread `victory-submit` runs submissions), INDIRECT_BATCH on (batched ExecuteIndirect), COPY_FAST on (CPU copy instead of `ReadProcessMemory`), WATCH_4K and REFRESH_EDGES on (4 KiB change tracking, partial-edge copies), GUARD_CACHE, GUARD_WALK, ALIAS_BACK on (cheaper guard bookkeeping and write-back through a private view), TEXTURE_NO_WAIT on.

Differences between the notes that were settled for this document:

| Point | Note statements | Resolution |
|---|---|---|
| Call site of `descriptor::sync_heaps` in `Host::submit` | B: `crates/victory-gpu/src/host.rs:7912`; C: `:7921` | Read `host.rs`: the call is at `crates/victory-gpu/src/host.rs:7921`. Note A did not trace its caller; it is called once per submission (not per frame). |
| `victory-submit` spawn | A: `queue.rs:424`; C: spawn `queue.rs:430` inside `behind()` | Both correct: `behind` is `crates/victory-gpu/src/queue.rs:424`; the spawn is `:430`. |
| Number of title recording threads | A: comments say five (`pipeline/make.rs:~226`) and six (`shadow.rs:~5690`); C: RE notes say five | Not settled by code. The code does not identify recording threads (section 5). |
| Config switches described as "adopted" in project docs | B: all OFF in code | Confirmed by reading `DEFAULT_ENV` (above). |
| `VICTORY_TEXTURE_USE` doc comment "off by default" | B: stale; set to 1 by `DEFAULT_ENV` | Confirmed at `apps/victory/src/main.rs:170`. |

## 2. Complete frame execution diagram

The diagram shows the path with thread ownership. Solid arrows are calls on the same thread, dashed arrows are hand-offs through a queue, condvar or fence. The submit steps run on `victory-submit` in the scripts' set and on the calling title thread in the default.

```mermaid
flowchart TD
  subgraph TITLE["Title threads (render thread and recording threads)"]
    A1["frame::wait<br/>ORIGIN tick, FRAME += 1"]
    A2["D3D12.X vtable calls<br/>list.rs METHODS slots"]
    A3["state::draw_indexed / dispatch<br/>execute_indirect"]
    A4["State::prepare_for -> bind<br/>host_pipeline_for, make::ready"]
    A5["Shadow::refresh -> defer_refresh<br/>Step::Refresh"]
    A6["queue::execute -> execute_now<br/>submit_cut, list::detach_parts"]
    A7["queue::present -> present_title<br/>release_held_now, present_now"]
    A8["Host::present_now<br/>CopyResource, execute_own, Present(0,0)"]
    A9["framelog::frame"]
  end
  subgraph PIPEW["victory-pipelines-N"]
    P1["make::next -> Pending::make<br/>HostPipeline::new, translate"]
  end
  subgraph SUBMIT["Submit role: victory-submit (scripts) or the calling title thread (default)"]
    S1["release_held_now -> drain"]
    S2["Host::execute_late -> Host::submit"]
    S3["run_deferred steps<br/>Batch::flush, Shadow::update"]
    S4["card_before<br/>SYNC list on direct queue"]
    S5["ExecuteCommandLists + Signal(host fence)<br/>card_sent"]
    S6["push Flight to LINE<br/>RELAY_MOVED.notify_one"]
  end
  subgraph CARD["Host direct queue and card"]
    C1["title lists + own hash/compare lists<br/>present copy list"]
  end
  subgraph RELAY["victory-relay"]
    R1["relay_worker -> relay_land"]
    R2["relay_card_back / relay_hand_back<br/>write into title memory"]
    R3["Late::Write, Late::Signal -> fence::set"]
  end
  subgraph LATE["victory-late-wait"]
    L1["late_helper -> land(), release_held"]
  end
  A1 --> A2 --> A3 --> A4 --> A5
  A4 -.->|"start, wait on DONE condvar"| P1
  P1 -.->|"pipeline made"| A4
  A5 --> A6
  A6 -.->|"Held::Value/Run, wake WORK condvar"| S1
  S1 --> S2 --> S3 --> S4 --> S5 --> S6
  S5 -.->|"ExecuteCommandLists"| C1
  S6 -.->|"RELAY_MOVED"| R1
  C1 -.->|"host fence value"| R1
  R1 --> R2 --> R3
  R3 -.->|"title fence set, event"| A2
  R1 -.->|"line.poke"| L1
  L1 -.->|"release_held"| S1
  A6 --> A7 --> A8
  A8 -.->|"execute_own flight"| C1
  A8 --> A9
```

## 3. Source-level call graph

All files below are in `crates/victory-gpu/src/` unless a full path is given. Columns: stage, function, file:line, crate/module, caller -> callee, thread, sync/async, inputs -> outputs, data structures, locks/waits, cache, status. "Default" and "scripts" mark where the path differs.

### 3.1 Entry, objects, recording

| Stage | Function | file:line | Crate/module | Caller -> callee | Thread | Sync/async | Inputs -> outputs | Data structures | Locks / waits | Cache | Status |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Import binding | `LoadedImage::bind_imports` | `crates/victory-loader/src/windows.rs:227` | victory-loader | loader -> `resolver.resolve` | loader (before title) | sync | imports -> IAT slots | `ThunkBlock` | none noted | none | CONFIRMED |
| Resolve | `HleResolver::resolve` | `crates/victory-hle/src/lib.rs:46` | victory-hle | bind_imports -> `registry::lookup` | loader | sync | (dll, symbol) -> HLE fn or host fn | `REGISTRY = modules::all()` | none | none | CONFIRMED |
| Device creation | `create_device` | `crates/victory-hle/src/modules/d3d12x.rs:12` | victory-hle d3d12x | title `D3D12XboxCreateDevice` -> `device::create` | title | sync | -> single static device | `device()` static, `NEWER` flag | none | none | CONFIRMED |
| Device vtable | `device::create`, `static FUNCTIONS: Table<160>` | `crates/victory-gpu/src/device.rs:128`, `:407` | victory-gpu device | title -> vtable slots (`queue::create`, `pipeline::create_graphics`, `list::create_list`, ...) | title | sync | -> our `#[repr(C)]` objects | `Object`, `Table` (`object.rs:44`) | none | none | CONFIRMED. Slots 57 and 67 (`unknown_pipeline`, `device.rs:359`) return E_NOTIMPL |
| List creation | `new_list` via `create_allocator`, `create_list`, `create_list_x` | `list.rs:506`, `:520`, `:543`, `:561` | victory-gpu list | title -> `host().new_list()` | recording thread | sync | -> `List` + `State::default()` | `List`, `HostList` (`host.rs:1631`), `State` (`draw.rs`) | `Mutex<State>` per list (`list.rs:117-121`) | idle list pool `IDLE` (`list.rs:226`) | CONFIRMED |
| Host list | `new_list`, `make_list` | `host.rs:5986`, `:6032` | host | `new_list` -> `CreateCommandAllocator`, `CreateCommandList` | recording | sync | -> `HostList` | allocator + list per host list; prelude pair lazy (`lazy_prelude`, `host.rs:1746`) | none | pool | CONFIRMED |
| Method dispatch | `with_state` | `list.rs:145` | list | slot fn -> `State` method | recording | sync | list -> `&mut State`, host list | `State` | State mutex | none | CONFIRMED |
| State setters | `set_pipeline`, `state::heaps`, `state::*_table/_constants/_view`, `state::index_buffer/vertex_buffers`, `state::targets` | `list.rs:1453`, `:1547`, `:1553-1593`, `:1596`, `:1600`, `:1616`; `draw.rs:1535`, `:1553-1561`, `:1576-1590`, `:1595` | list, draw | slot -> `State::set_*` | recording | sync | title state -> stored in `State`; `set_targets` issues host `OMSetRenderTargets` | `State.roots`, `target_formats` | State mutex | none | CONFIRMED |
| Barrier | `barrier`, `host_barrier` | `list.rs:752`, `:688` | list | slot 26 -> host `ResourceBarrier` | recording | sync | title barrier -> host barrier (+`UAV_BARRIER` for buffers) | - | State mutex | none | CONFIRMED |
| Buffer copy | `copy_buffer_region` -> `HostList::defer_copy` | `list.rs:821`; `host.rs:9427` | list, host | slot 15 -> `Step::Copy` | recording | deferred to submit | -> `Step::Copy` in `Deferred.copies` | `Deferred` (`host.rs:3092`), `Step` (`host.rs:3067`) | State mutex | none | CONFIRMED |
| Texture copies | `copy_resource`, `copy_texture_region`, `resolve`, `read_back` | `list.rs:860`, `:942`, `:1185`, `:1111` | list | slots 17, 16, 19 | recording | sync/deferred | recorded on host list | - | - | - | INFERRED (bodies not read) |
| Clears | `clear_rtv`, `clear_dsv` | `list.rs:1262`, `:1310` | list | slots 52, 51 | recording | sync | `list.transition` + barrier + host clear | - | - | - | CONFIRMED (rtv); INFERRED (dsv) |
| Close / reset | `close`, `reset`, `HostList::close`, `HostList::reset` | `list.rs:632`, `:639`; `host.rs:8668`, `:8719` | list, host | slot 9, 10 -> host close/reset | recording | sync | close finishes extras and calls `Close`; reset clears `Deferred`, `allocator.Reset()`, `list.Reset` | - | State mutex | pool | CONFIRMED |
| Value waits | `write32/64`, `wait_value(64)`, `wait_for`, `cut`, `Part` | `list.rs:1948-2098`, `:311`, `:135` | list | memory-value wait -> `cut` | recording | sync | cuts the host list into `Part`s | `Part` (`earlier`, `gate`) | State mutex | none | CONFIRMED |
| Replay after cut | `State::replay` | `draw.rs:1723` | draw | `cut` -> replay state on fresh list | recording | sync | re-issues topology, targets, viewports, scissors, blend, stencil, depth bounds | `State` | - | none | CONFIRMED |

### 3.2 Draw, indirect, dispatch, mesh

| Stage | Function | file:line | Crate/module | Caller -> callee | Thread | Sync/async | Inputs -> outputs | Data structures | Locks / waits | Cache | Status |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Draw entry | `state::draw_indexed`, `State::draw_indexed`; `State::draw` | `list.rs:1678`; `draw.rs:4725`, `:4620` | list, draw | slot 13/12 -> `prepare` | recording | sync | draw args -> host `DrawIndexedInstanced` | `State` | State mutex | none | CONFIRMED |
| Prepare | `prepare`, `prepare_for` | `draw.rs:1860`, `:1865` | draw | `draw_indexed` -> `host_pipeline_for`, `bind` | recording | sync | -> bool (false = draw dropped) | `target_formats` | pipeline wait (7) | variants `make::for_formats` | CONFIRMED |
| Pipeline lookup | `host_pipeline_for`, `host_pipeline` | `pipeline.rs:512`, `:498` | pipeline | `prepare_for` -> `make::ready` / `for_formats` | recording | sync, may block | `Pipeline` -> `Option<made pipeline>` | `Pending` (`pipeline/make.rs`) | `DONE` condvar wait | made-once per `Pending` | CONFIRMED |
| Bind | `bind` | `draw.rs:1966` | draw | `prepare_for`, `dispatch` -> host set heaps/root/PSO | recording | sync | `State` -> host binds | `HostHeap`, `list.keep` | may wait via `early_textures`, tables | descriptor host heap | CONFIRMED |
| Early textures | `early_textures`, `early_budgets` | `draw.rs:2748`, `:103` | draw | `bind` -> texture work | recording | sync, budgeted | default 12 ms; 1500 ms for bake draws (comment/default as read) | - | time budget | - | CONFIRMED |
| Tables | `State::tables`, `table_entry`, `readable`, `HostHeap::dynamic` | `draw.rs:4246`, `:4211`, `:5412`; `descriptor/host.rs:1525` | draw, descriptor | `bind` per stage | recording | sync | title tables -> host dynamic slots or direct | `HostHeap` (1<<21 or 1,000,000 views + `DYNAMIC` 1<<18) | host heap locks (`LOCKS`) | slot mirror | CONFIRMED |
| Memory by address | `memory_ready`, `heap_buffers` | `draw.rs:1833`, `:2412` | draw | `bind` -> `Shadow::refresh`, heap pass | recording | sync | raw-address shaders: title memory directory; heap pass once per `frame::current()` | `SHADOW` directory (`memory.rs`) | - | `FRAME` static | CONFIRMED |
| Vertex/index | `shadow::find_any`, `Shadow::refresh`, `HostList::defer_refresh` | `shadow.rs:5607`, `:3525`; `host.rs:9463` | shadow, host | `prepare_for` -> `Step::Refresh` | recording | deferred to submit | range -> `Step::Refresh` (deduplicated per list) | `BUFFERS`, `Shadow`, `Deferred.copies` | `BUFFERS` RwLock | `lookup_cache` (`shadow.rs:5706`) | CONFIRMED |
| ExecuteIndirect | `list::execute_indirect`, `State::execute_indirect` | `list.rs:1742`; `draw.rs:4770` | list, draw | slot 59 (61 newer) -> `bound_split` | recording | sync + deferred | args and count addresses -> clamped scratch -> host `ExecuteIndirect` | `signature::layout`, `host_signature` (`draw.rs:5285`) | State mutex | cached host signatures | CONFIRMED |
| Clamp (default) | `indirect::bound_split`, `validate_layout`, `clamp_into`, `record_clamp_split` | `indirect.rs:403`, `:366`, `:442`, `:483` | indirect | `execute_indirect` -> host compute dispatch of clamp shader | recording | sync | records -> device scratch buffer | `list.indirect_scratch`, `list.budget()` | - | - | CONFIRMED |
| Batched (scripts) | `execute_batched`, `batched`, `open_batch`, `batch_eligible` | `draw.rs:5133`, `:5149`; `indirect.rs:1402`, `:1301` | draw, indirect | with INDIRECT_BATCH | recording | sync | one clamp dispatch per batch into `HostList.indirect_batch` | `IndirectBatch` (`draw.rs:572`) | - | - | CONFIRMED |
| Dispatch | `state::dispatch`, `State::dispatch` | `list.rs:1646`; `draw.rs:3711` | list, draw | slot 14 (78 DispatchX) -> `bind(compute)` -> host `Dispatch` | recording | sync | -> host `Dispatch` | - | pipeline wait | - | CONFIRMED |
| Mesh | `state::dispatch_mesh`, `State::dispatch_mesh` | `list.rs:1652`, `:1663`; `draw.rs:4107` | list, draw | slot 127 / 98 -> host `DispatchMesh` | recording | sync | x groups only | - | pipeline wait | - | CONFIRMED |

### 3.3 Shader and pipeline

| Stage | Function | file:line | Crate/module | Caller -> callee | Thread | Sync/async | Inputs -> outputs | Data structures | Locks / waits | Cache | Status |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Create | `create_stream`, `create_graphics`, `create_compute(_x)` | `pipeline.rs:751` | pipeline | title -> `copy` (`:613`) -> `shader` (`:109`) | title | sync, cheap | bytecode -> blake3 key, bytes kept | `SHADERS` map | map lock | key = full blake3 | CONFIRMED |
| Hand out | `hand_out`, `make::Pending::new`, `make::early` | `pipeline.rs:623`; `pipeline/make.rs:219` | pipeline, make | creation -> optional early queue | title | sync | -> `Pipeline` object | `Pending` | queue mutex | `library::wanted_early` | CONFIRMED |
| First use | `make::ready`, `make::start`, `make::wait` | `pipeline/make.rs:133`, `:344`, `:240` | make | draw/dispatch -> condvar queue | recording | blocks up to budget | -> pipeline or None | `requested`/`early` deques, `DONE` condvar | wait budget | `library::note_used` (`library.rs:728`) | CONFIRMED |
| Workers | `workers`, `Pending::make`, `drained` | `pipeline/make.rs:374`, `:68`, `:413` | make | worker loop | `victory-pipelines-N` | async | -> `HostPipeline::new` | - | `DONE` notify | `library::save` | CONFIRMED |
| Make | `HostPipeline::new`, `Shader::translated`, `translate` | `pipeline/host.rs:520`; `pipeline.rs:145`, `:189` | pipeline | worker -> `shader_cache::host_shader` | worker | async | container -> DXIL | `OnceLock` | - | `shader_cache.rs:96`, `crates/victory-pipeline/src/cache.rs:48` | CONFIRMED |
| Translate | `victory_shader::emit::translate` | `crates/victory-shader/src/emit/mod.rs:324` | victory-shader | cache miss -> translator | worker | async | GFX10 -> DXIL | - | - | `VSH1` entries | CONFIRMED |
| Host PSO | `root_signature`, `library::pipeline`, `CreateGraphicsPipelineState`, `CreateComputePipelineState` | `pipeline/host.rs:1109`, `:862`, `:713`; `library.rs:535` | pipeline | -> `LoadGraphicsPipeline` else create + `StorePipeline` | worker | async | -> host PSO | `ID3D12PipelineLibrary1` (file-mapped) | - | library | CONFIRMED |

### 3.4 Memory coherence and submission

| Stage | Function | file:line | Crate/module | Caller -> callee | Thread | Sync/async | Inputs -> outputs | Data structures | Locks / waits | Cache | Status |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Queue execute | `queue::execute`, `execute_now` | `queue.rs:1119`, `:1131` | queue | title Execute (slot 10) -> `submit_cut` / `Host::execute_late` | title | sync | lists -> held or sent | `Queue{held}` (`queue.rs:1031`) | `queue.held` mutex | - | CONFIRMED |
| Cut and hold | `submit_cut`, `list::detach_parts`, `release_held`, `wake` | `queue.rs:191`, `:388`, `:441`; `list.rs:381` | queue, list | `execute_now` -> `Held::Value/Run` -> `WORK` condvar | title | async hand-off (scripts) | host side detached from title list | `Held`, `WAITING`, `WORK` | `held`, `WAITING`, `WORK` mutexes | - | CONFIRMED |
| Submit worker | `worker`, `release_held_now`, `drain` | `queue.rs:449`, `:790`, `:832` | queue | `WORK` wake -> `Host::execute_late` | `victory-submit` | async | held items -> sent flights | `Held::Wait/Value/Run/Signal/Present` | `RELEASING` mutex for whole drain | - | CONFIRMED |
| Submit | `Host::execute_late`, `Host::submit` | `host.rs:7599`, `:7879` | host | `drain`/`execute_now` -> steps, `ExecuteCommandLists` | submit role | sync within role | runs -> `Sent{number,card,back,..}` | `Host.submitted: Mutex<u64>` | submission lock `lock_submitted` (`host.rs:5034`) | - | CONFIRMED |
| Settle checks | `late_blocked`, `relay_wait`, `settle`, `stale_under_flights` | `host.rs:3909`, `:5303`, `:7728`, `:4820` | host | `submit` start | submit role | blocks | -> wait until flights landed | `LINE` | relay wait / fence event | `MERGE_RUNS` | CONFIRMED |
| Heap sync | `descriptor::sync_heaps` | `descriptor.rs:247`; called `host.rs:7921` | descriptor | `submit` | submit role | sync | write-watch of placed heaps -> mirrored slots | `HostHeap` | write watch | fingerprints | CONFIRMED |
| Steps | `HostList::run_deferred`, `Batch::add`, `Batch::flush`, `Batch::update` | `host.rs:9899`, `:10190`, `:10340` | host | `submit` -> `Shadow::update` | submit role | sync (serial) | `Step`s -> copies into shadows/title memory | `Batch` (one span per Shadow) | submission lock | `ask_once` | CONFIRMED |
| Change detection | `watch::ask_once`, `ask_ahead`, `writes_light`, `ask_kernel` | `watch.rs:469`, `:205`, `:1038`, `:891` | watch | `Batch::flush` -> `GetWriteWatch(RESET)` | submit role | sync | pages -> dirty list | `JOURNAL` | - | burst epoch | CONFIRMED |
| Copy | `Shadow::update`, `copy_stale`, `copy_stale_fine`, `copy_mapped` | `shadow.rs:4513`, `:4669`, `:4740`; `host.rs:10498` | shadow, host | `update` -> `ReadProcessMemory` / `fastcopy` | submit role | sync | title bytes -> `Shadow.data` | `Shadow.copied`, `Card::dirty` | - | - | CONFIRMED |
| Card sync | `Host::card_before`, `rehash`, `card_pass` | `host.rs:6324`, `:2765` | host | `submit` -> SYNC list executed on direct queue (`host.rs:6656`) | submit role | sync (submitted, not waited) | `Card::staging` -> `shadow.buffer`, hash passes | `Card`, `before` hashes | submission lock | on-card hash | CONFIRMED |
| Send | `ExecuteCommandLists`, `Signal`, `card_sent` | `host.rs:8053-8060`; `host.rs:6103` | host | `submit` -> host queue | submit role | async to card | lists -> card | host `fence`, card clock fence | - | - | CONFIRMED |
| Flight | push `Late::Run(Flight)` | `host.rs:7639` | host | `execute_late` -> `LINE`, `RELAY_MOVED` | submit role | async | -> relay thread | `LINE`, `Late::{Run,Write,Signal}` | `LINE` lock | - | CONFIRMED |
| Landing | `relay_worker`, `relay_land`, `relay_card_back`, `relay_hand_back`, `Shadow::relay_merge`, `copy_back_done` | `host.rs:5390`, `:7310`, `:6880`, `:5458`; `shadow.rs:3856`, `:4076` | host, shadow | `RELAY_MOVED` -> merge into title memory | `victory-relay` | async | GPU-written bytes -> title memory | `Flight`, `readback` buffers | does not take submission lock | - | CONFIRMED |
| Write to title | `host::write_mapped`, `watch::writing` (default); `watch::write_back` (ALIAS_BACK) | `host.rs:10690`; `watch.rs:2490` | host, watch | `relay_merge` -> `WriteProcessMemory`/`NtWriteVirtualMemory` | `victory-relay` | sync | merged bytes -> title memory | - | - | - | CONFIRMED |
| Late actions | `Late::Write`, `Late::Signal`, `fence::set`, `card_done`, `bury` | `host.rs:7384`, `:7389`, `:6812` | host, fence | `relay_land` -> title fence | `victory-relay` | async | -> title events | title `Fence{value,waiters}` | - | - | CONFIRMED |
| Present | `queue::present`, `present_title`, `present_now`, `Host::present_now`, `Presenter` | `queue.rs:1627`, `:1646`, `:1698`; `host.rs:11522`, `:11686`, `:11671` | queue, host | title PresentX -> `Present(0,0)` | title render thread | sync | planes -> back buffer | `Presenter.ahead`, swap chain (2 buffers) | `RELEASING` wait, `relay_wait` | - | CONFIRMED |

## 4. Function-by-function explanation in frame order

Frame boundary note: there is no single end-of-frame function. `frame::current()` advances when the title waits for its ORIGIN event (`crates/victory-gpu/src/frame.rs:254-260`, `frame::wait`); `queue::FRAMES` advances in `present_now` (`queue.rs:1700`). See section 10.5.

1. **`LoadedImage::bind_imports`** (`crates/victory-loader/src/windows.rs:227`) writes import slots; `HleResolver::resolve` (`crates/victory-hle/src/lib.rs:46`) answers from the HLE registry first, so the title's D3D12.X calls land in this layer.
2. **`create_device` / `device::create`** (`crates/victory-hle/src/modules/d3d12x.rs:12`, `crates/victory-gpu/src/device.rs:128`) hand out the one static device. After this every title call is a vtable call into functions such as `list::create_list`.
3. **`frame::wait`** (`frame.rs`, slot 80) sleeps the title to the next absolute tick and advances `FRAME`. This starts the title's frame (note C, `frame.rs:200`, `:256`).
4. **List methods (`METHODS`, `list.rs:~2115-2170`)**: state setters only store into `State`; `set_targets`, viewports, barriers and clears issue host calls at once (`draw.rs:1595`, `list.rs:752`, `:1262`). Buffer copies and CPU-memory refreshes are pushed as `Step`s (`host.rs:9427`, `:9463`).
5. **`State::draw_indexed` -> `prepare_for` -> `bind`** (`draw.rs:4725`, `:1865`, `:1966`) bring the host list up to date and issue the host draw. `prepare_for` resolves the host pipeline (section 7), `bind` sets heaps, root signature, PSO, tables, root constants and root views, then vertex and index buffers get `Shadow::refresh` deferred steps.
6. **`State::execute_indirect`** (`draw.rs:4770`) validates the single-argument signature, records the clamp dispatch (default) or a batch slot (INDIRECT_BATCH), then issues host `ExecuteIndirect` (`draw.rs:~5100`).
7. **`State::dispatch`, `dispatch_mesh`** (`draw.rs:3711`, `:4107`) issue host `Dispatch` and `DispatchMesh`.
8. **`heap_buffers`** (`draw.rs:2412`) is the once-per-frame heap pass for shaders that pick views by computed index (section 8.5).
9. **`HostList::close`** (`host.rs:8668`) finishes extras and closes the host list.
10. **`queue::execute` -> `execute_now`** (`queue.rs:1119`, `:1131`) is the end of recording. With cuts or async submit it detaches the host list (`list::detach_parts`, `list.rs:381`) and holds it in `queue.held` as `Held::Value/Run`, then wakes the submit thread (`release_held`, `queue.rs:388`). Otherwise the calling thread goes to `Host::execute_late`.
11. **`release_held_now` -> `drain`** (`queue.rs:790`, `:832`) walk waiting queues. A `Held::Run` with `late()` is handed to `Host::execute_late` with the held lock dropped (`queue.rs:921-931`).
12. **`Host::execute_late`** (`host.rs:7599`) takes ready heap-worker lists, starts helper threads once, and calls `Host::submit(late=true)` (`host.rs:7879`).
13. **`Host::submit`** takes the submission lock, decides whether a flight blocks it (`late_blocked`, `host.rs:3909`), runs `descriptor::sync_heaps` (`host.rs:7921`), asks the write watch (`watch::ask_once`, `host.rs:7968`), checks `stale_under_flights` (`host.rs:4820`), runs the deferred steps (`run_deferred`, `host.rs:9899`), takes snapshots (`shadow::take_snapshots`, `shadow.rs:2015`), runs `card_before` (`host.rs:6324`) and sends (`host.rs:8053-8060`).
14. **`Batch::flush` -> `Shadow::update` -> `copy_stale`** (`host.rs:10340`, `shadow.rs:4513`, `:4669`) copy changed title pages into the host copy.
15. **`card_before`** (`host.rs:6324`) records and runs the SYNC list (copy staging to card, hash passes) on the direct queue, and queues a CHECK list after the title's lists.
16. **`execute_late` tail** (`host.rs:7639-7667`) pushes the `Flight` onto `LINE`, notifies `RELAY_MOVED`, enforces `late_most()` (256 lists, `VICTORY_LATE_WAIT_LISTS`), and calls `land()` (`host.rs:5202`).
17. **`relay_worker` / `relay_land`** (`host.rs:5390`, `:7310`) run on `victory-relay` after the host fence reaches the flight value: fetch and merge shader-written bytes into title memory, run read-backs, bottom-of-pipe writes, set title fences, give back card lists, bury retired objects.
18. **`late_helper`** (`host.rs:5214`) on `victory-late-wait` resets landed host lists (`land()`) and wakes the submit thread via `queue::release_held(false)`.
19. **`queue::present` -> `present_title` -> `present_now`** (`queue.rs:1627`, `:1646`, `:1698`) force-release held work, build the present copy list and call `Present(0,0)` (`host.rs:11671`).
20. **`framelog::frame`** (`framelog.rs:562`) takes per-frame deltas and prints the periodic lines.

## 5. Thread ownership

```mermaid
flowchart LR
  subgraph TT["Title-created threads (not named by the layer)"]
    RT["render thread = whichever calls PresentX"]
    REC["recording threads (count not verified)"]
  end
  subgraph LT["Layer threads"]
    SUB["victory-submit<br/>queue.rs:430 worker"]
    RLY["victory-relay<br/>host.rs:5282 relay_worker"]
    LW["victory-late-wait<br/>host.rs:5272 late_helper"]
    CC["victory-card-clock<br/>host.rs:6093"]
    PW["victory-pipelines-N<br/>pipeline/make.rs:380"]
    WIDE["victory-wide-N<br/>shadow.rs:1940"]
  end
  REC -->|"Held::Value/Run, WORK condvar"| SUB
  RT -->|"RELEASING mutex, release_held_now"| SUB
  SUB -->|"RELAY_MOVED, LINE_MOVED"| RLY
  SUB -->|"LINE_MOVED"| LW
  RLY -->|"line.poke"| LW
  LW -->|"release_held, WORK"| SUB
  SUB -->|"card_sent, sent condvar"| CC
  REC -->|"requested deque, DONE condvar"| PW
  RLY -->|"fence::set, SetEvent"| REC
```

| Thread | Spawn site (file:line) | Loop | Woken by | Blocks on | Status |
|---|---|---|---|---|---|
| Title render thread | not spawned by the layer; identified as the caller of PresentX (`crates/victory-gpu/src/queue.rs:1627`, `framelog.rs:576` stores thread id; `fence.rs:~287` `RENDER`, diagnostics) | title code | title | `RELEASING` in `release_held_now` (`queue.rs:796`), `relay_wait`, DXGI Present | CONFIRMED (identification only) |
| Title recording threads | not spawned by the layer | title code calls list methods | title | State mutex per list, pipeline wait (`DONE` condvar), `queue::lock` helpers | CONFIRMED (no thread-id dispatch, `list.rs:117-121`); count NOT verified (comments say five at `pipeline/make.rs:~226`, six at `shadow.rs:~5690`) |
| `victory-submit` | `crates/victory-gpu/src/queue.rs:430` (inside `behind()` `:424`) | `worker` `queue.rs:449`: wait `WORK`, `release_held_now(false)` | `wake()` from `release_held` (`queue.rs:441`) | `RELEASING`, `queue.held`, submission lock, `relay_wait` | CONFIRMED; exists only with ASYNC_SUBMIT |
| `victory-late-wait` | `crates/victory-gpu/src/host.rs:5272` | `late_helper` `host.rs:5214` | `LINE_MOVED` | with relay: `line.poke`; without relay: host fence event | CONFIRMED |
| `victory-relay` | `crates/victory-gpu/src/host.rs:5282` | `relay_worker` `host.rs:5390` | `RELAY_MOVED` | `GetCompletedValue`, `landable`, host-fence event for first flight; never takes the submission lock | CONFIRMED |
| `victory-card-clock` | `crates/victory-gpu/src/host.rs:6093` | `card_clock_watch` `host.rs:1105` | `sent` condvar | card clock fence event | CONFIRMED |
| `victory-pipelines-N` (2..8) | `crates/victory-gpu/src/pipeline/make.rs:380` | `next().make()` | queue condvar | translation, driver compile | CONFIRMED; priority BELOW_NORMAL |
| `victory-wide-N` (2..6) | `crates/victory-gpu/src/shadow.rs:1940` | copy/compare jobs | `Workers.more` | - | CONFIRMED; used with `VICTORY_WIDE_REFRESH` (off) |
| `dstorage N` | `crates/victory-hle/src/modules/dstorage.rs:576` | DirectStorage workers | requests | file read, `into_destination` | CONFIRMED (name); count not read |
| `victory-queue2-{down,up,-holds}` | `crates/victory-gpu/src/queue2.rs:198`, `:359` | lane waits | channel | lane fence events | CONFIRMED; only with QUEUE2 |
| `victory-heap` | `crates/victory-gpu/src/heap_worker.rs:222` | texture pass | `JOB.wake` | - | CONFIRMED; only `VICTORY_HEAP_WORKER=1` (off) |
| `victory-reaper` | `crates/victory-gpu/src/host.rs:420` | drop retired objects | `REAP` | - | CONFIRMED; only `VICTORY_REAPER` (off) |
| `victory-window`, `victory-caption`, `victory-stats`, `victory-library-trim`, `victory-spread`, `victory-profile`, `victory-shot`, `victory-memory-map` | `host.rs:12163`, `:11213`; `stats.rs:60`; `pipeline/library.rs:390`; `spread.rs:177`; `profile.rs:2899`; `shot.rs:790`; `copystat.rs:785` | various | various | - | CONFIRMED (spawn sites); mostly diagnostic or one-shot |
| Unnamed spawns (`fastcopy.rs:380`, `plaincopy.rs:370`, `inplace.rs:1339`, `watch.rs:3857/3875`) | file:line as listed | - | - | - | INFERRED (copy/probe helpers; not read) |

Without ASYNC_SUBMIT (default) `victory-submit` does not exist and every title thread that calls Execute performs the submission steps itself under the submission lock (notes B, C).

## 6. Memory coherence

### 6.1 Model

Title memory is not a registry. The title's buffers are host copies (`Shadow`, `crates/victory-gpu/src/shadow.rs:34`) found by address (`shadow::register`, `shadow.rs:5501`; `lookup`, `shadow.rs:5739-5900`). Resources in title memory have `GPU address == CPU address` (`create_placed`, `resource.rs:3302`). Buffers have no host object until first use (`hand_out_resource`, `resource.rs:2926-2931`). Buffers of at least 1 MiB up to 1024 MB in total get a card copy (`shadow.rs:171`, `:198`, `VICTORY_CARD_BUFFERS`, default on): a buffer in card memory plus a PC-memory staging buffer `Card::staging` that is the CPU-visible copy.

```mermaid
flowchart TD
  subgraph CPUGPU["CPU to GPU: title write detected, copied"]
    W1["Title store into title memory"]
    W2["write-watch dirty bit<br/>MEM_WRITE_WATCH (xmem.rs:153)"]
    W3["guard fault on_write (watch.rs:2877)<br/>for view/placeholder memory"]
    W4["draw.rs shadow.refresh -> Step::Refresh"]
    W5["watch::ask_once -> GetWriteWatch(RESET)"]
    W6["Batch::flush -> Shadow::update<br/>copy_stale / copy_stale_fine"]
    W7["copy_mapped -> Shadow.data"]
    W8["Host::card_before<br/>CopyBufferRegion staging -> card buffer, hash passes"]
  end
  subgraph GPUCPU["GPU to CPU: copy-back"]
    G1["Shadow::gpu_writes -> Step::GpuWrite"]
    G2["Shadow::writing snapshot 'before'"]
    G3["flight on card; Signal(host fence)"]
    G4["relay_land on victory-relay"]
    G5["relay_card_back fetch flagged 64 KiB pieces"]
    G6["relay_hand_back / Shadow::relay_merge"]
    G7["write_mapped into title memory<br/>(or write_back with ALIAS_BACK)"]
    G8["Late::Write, Late::Signal -> fence::set"]
  end
  W1 --> W2
  W1 --> W3
  W2 --> W5
  W3 --> W5
  W4 --> W5 --> W6 --> W7 --> W8
  G1 --> G2 --> G3 --> G4
  G4 --> G5 --> G7
  G4 --> G6 --> G7 --> G8
  W8 -.->|"title lists read buffer"| G3
```

### 6.2 CPU to GPU detection

Three mechanisms, chosen by memory kind (`watch.rs:1-30`, CONFIRMED):

| Mechanism | Memory kind | Where | Switches (default) | Status |
|---|---|---|---|---|
| Write-watch | private reservations with `MEM_WRITE_WATCH` | `GetWriteWatch(RESET)` in `writes_light` (`watch.rs:1038`), `ask_kernel` (`watch.rs:891`); folded into per-process `JOURNAL` (`watch.rs:955`, `:1010-1018`); unit 64 KiB (`PAGE`, `watch.rs:38`) | `VICTORY_WATCH_4K` (off; scripts: on) gives 4 KiB stamps (`watch.rs:68`) | CONFIRMED |
| Guards | view and placeholder memory, which cannot be write-watched | `protect_here` (`watch.rs:2247`) sets `PAGE_READONLY` per 64 KiB; vectored handler `on_write` installed by `install` (`watch.rs:2871-2911`); `open` (`watch.rs:2378`); `guard` (`watch.rs:1976`), `guard_at` (`watch.rs:1998`) | `VICTORY_GUARD_CACHE` (`watch.rs:1348`), `VICTORY_GUARD_WALK` (`:2104`), `VICTORY_ALIAS_BACK` (`:2440`), `VICTORY_LIGHT_REFRESH` (`:1464`): all off (scripts: first three on) | CONFIRMED |
| Explicit notices | kernel or other-view writes | `kernel_will_write` (`watch.rs:2582`), `writing` (`:2566`), `title_memory_written` (`:2644`), `title_memory_remapped` (`:2809`) | `VICTORY_PAGE_WRITES` bit 1 default | CONFIRMED |

Batching: `ask_ahead` (`watch.rs:205`), `ask_once` (`:469`, `VICTORY_ASK_ONCE` default on: one asking per submission), `ask_burst`/`burst` (`:522`, `:616`, off and needs `queue::behind()`), `epoch_moves` (`:634`: moved at submit, present, fence signal).

Allocation side in HLE: `XMemVirtualAlloc` ORs `MEM_WRITE_WATCH` when `base` is null and not a placeholder (`crates/victory-hle/src/modules/xmem.rs:153-155`); 64 KiB-page reservations without commit become placeholders that cannot be write-watched (`xmem.rs:131-141`); `XMemAllocatePhysicalPages` creates pagefile-backed sections (`xmem.rs:543`, section size `VICTORY_SECTION_MB`=2 via `DEFAULT_ENV`, `xmem.rs:471` `section_pages`); `XMemMapPhysicalPages` (`xmem.rs:825`) takes the `physical()` mutex and `title_memory_remapping()` write guard (`watch.rs:2754`), unmaps and maps views (`map`, `xmem.rs:1063`).

### 6.3 What is copied where (all on the submit role)

`shadow.refresh(list,addr,len)` at recording (`draw.rs:1336`, `:1905`, `:1923`, `:2237`, `:2387`, `:2557`, `:2700`) -> `Shadow::refresh` (`shadow.rs:3525`) -> `HostList::defer_refresh` (`host.rs:9463`). Nothing is copied at recording. At submission `run_deferred` (`host.rs:9899`) walks `Step`s in recorded order: `Refresh` goes into `Batch::add` (`host.rs:10190`), `Copy` copies a title buffer into title memory (`copy_mapped`, `true`), `Fill` copies title memory into list upload memory, `Run/Host` are closures, `GpuWrite` flushes then snapshots (`Shadow::writing`), `Texture` calls `Staging::refresh`. `Batch::flush` (`host.rs:10340`) calls `watch::ask_ahead` then `Shadow::update` (`shadow.rs:4513`, `update_free` `:4553`), which skips ranges in `pending` (shader-written, in flight), then `refresh_writes` -> `copy_stale` (`shadow.rs:4669`, whole 64 KiB pages) or `copy_stale_fine` (`:4740`, with REFRESH_EDGES or WATCH_4K). The move is `host::copy_mapped` (`host.rs:10498`, `:10517`): `ReadProcessMemory` (`read`, `host.rs:10655`), or `fastcopy` with `VICTORY_COPY_FAST=1` (`fastcopy.rs:96`), or `plaincopy`. A failed read falls back to `read_sparse`/`read_pieces` with `VirtualQuery`. Plain copies (under 1 MiB) end there: the card reads `data` over the bus. Card copies need the extra staging-to-card copy in `Host::card_before` (`host.rs:6324`, `:6572-6573`).

### 6.4 GPU to CPU copy-back

Declaration at recording: `Shadow::gpu_writes` (`shadow.rs:3587`; callers `draw.rs:2239`, `:5424`, `memory.rs:307`) -> `HostList::defer_gpu_write` -> `Step::GpuWrite`. `VICTORY_NO_COPY_BACK=1` skips it (experiment, off). At submission `Shadow::writing` (`shadow.rs:3621`) takes the snapshot `before` and adds the range to `pending`/`flights` (`shadow::preparing`, `host.rs:7985`). With relay on (default) every title submission is `Host::execute_late` (`host.rs:7599`), returns without waiting, and the result is a `Flight` in `LINE` (`host.rs:7640`).

Landing on `victory-relay` (`relay_worker`, `host.rs:5390`; `relay_land`, `host.rs:7310`):

1. `relay_card_back` (`host.rs:6880`): reads compare results, fetches flagged 64 KiB pieces of card copies with `CopyBufferRegion(readback <- shadow.buffer)` (`host.rs:7035` direct queue; `:7015` copy queue with QUEUE2 bit 1), merges with `Shadow::card_merge_relay` (`shadow.rs:5301`).
2. `relay_hand_back` (`host.rs:5458`) for non-card copies: `Shadow::relay_compared`, `shadow::find_all` (parallel compare of `data` vs `before`), `Shadow::relay_merge` (`shadow.rs:3856`): per differing stretch it reads the title bytes and keeps the GPU byte only where GPU differs from the snapshot, so a title write made meanwhile survives.
3. `copy_back_done` (`shadow.rs:4076`), `read_backs` (`host.rs:5818`), `card_done`, `Late::Write`, `Late::Signal` (`fence::set`), `FINISHED`, `bury` (`host.rs:361`).

How merged bytes enter title memory (CONFIRMED): default is `watch::writing` (open guards) plus `host::write_mapped` (`WriteProcessMemory`/`NtWriteVirtualMemory`, `host.rs:10690`). In this path the write-watch bit is set, so the next refresh sees it as a title write; a comment at `shadow.rs:4824-4850` says the old way copied those pages once more, sent and rehashed them. With `VICTORY_ALIAS_BACK=1` the write goes through the layer's own section view with `NtWriteVirtualMemory` (`watch::write_back`, `watch.rs:2490`) and guarded blocks are only marked not clean. `VICTORY_BACK_OWN_VIEW` (`put_back_own`, `shadow.rs:3938`), `VICTORY_OWN_ECHO` (`own.rs:260`), `REFRESH_COMPARE`, `COPY_CHANGED` exist and are off.

Waits that enforce ordering (CONFIRMED, note B): `late_blocked` (`host.rs:3909`) at submission start; `stale_under_flights` (`host.rs:4820`) with `merge_under_writes` (`shadow.rs:4202`); `late_most()` flights (`WHY_MOST`); `settle_for_present`/`settle_for_fence` (`host.rs:4999`, `queue.rs:1676-1678`, `fence.rs:109`). A direct title CPU read of shader-written memory has no hook; it relies on the fence or bottom-of-pipe write reaching the title only after landing (inferred, note B).

Fill-ahead (`host.rs:4088`, `VICTORY_FILL_AHEAD`=learn via `DEFAULT_ENV`): a read-only `Step::Fill`/`Copy` of title memory a flight may write is not waited for unless the page is hot. `VICTORY_MERGE_MASK`=1 (`DEFAULT_ENV`) keeps title writes under flights as byte masks.

### 6.5 Textures

| Item | Where | Status |
|---|---|---|
| Upload entry | `texture::upload` (`texture.rs:802`), callers `list.rs:887`, `:1042`, `:1144`, `draw.rs:5445`, `resource.rs:3990`; sets `Staging.dirty`, pushes `Step::Texture` | CONFIRMED |
| Refresh at submit | `Staging::refresh` (`texture.rs:1274`), `refresh_timed` (`texture.rs:1293-1360`): watched memory uses `watch::writes`; view memory uses guards (`VICTORY_TEXTURE_GUARD` default on) plus a hash every 8th frame by address (`hashed_now`); `refresh_hashed` (`:1364`) | CONFIRMED |
| Detile | `Staging::detile` (`texture.rs:1508`) via `victory_formats`: CPU detile into staging buffer | CONFIRMED |
| Upload copy | `CopyTextureRegion` staging to host texture (`texture.rs:911`, `:1029`, `:1177`), recorded in title's list so it runs in list order on the direct queue | CONFIRMED |
| No-wait read | `VICTORY_TEXTURE_NO_WAIT=1` (`texture.rs:506`, off; scripts: on): `try_read` the mapping lock, else read via kernel and retry next frame | CONFIRMED |
| Heap textures | `heap_textures` (`draw.rs:3181`), `VICTORY_TEXTURE_STAGE_MB` 192 per frame; thread `victory-heap` only with HEAP_WORKER | CONFIRMED |
| Use feedback | shaders store a stamp per sampled slot; `stamp_present` (`host.rs:11655`) each present; `texuse::take` (`draw.rs:3125`); `sampled_within` orders the upload queue (`draw.rs:3323-3334`); `VICTORY_TEXTURE_USE`=1 via `DEFAULT_ENV` | CONFIRMED |
| Residency | `targets_room_kept`, `keep_idle_ms`, `room_percent` (`resource.rs:1563`, `:1606`, `:1624`); LRU (`resource.rs:2080`); tiled levels `UpdateTileMappings` (`tiles.rs:670`) | CONFIRMED |

### 6.6 DirectStorage

`at_submit` (`crates/victory-hle/src/modules/dstorage.rs:1063-1078`, `VICTORY_DSTORAGE_AT_SUBMIT` default on) starts requests at the title's submit. Workers `dstorage N` (`dstorage.rs:565-580`, count not read) run `into_destination` (`dstorage.rs:1311`). A plain destination: `kernel_will_write` (opens guards), fill, `title_memory_written(...,false)`. A page destination: `page_window` -> fill -> unmap -> `xmem::pages_written` (`xmem.rs:818`) -> `title_memory_written(at,bytes,true)` at every address that shows those pages (`shown_at`, `xmem.rs:779`). Fallback `write_physical` (`xmem.rs:722`) with `VICTORY_DSTORAGE_RETRIES` (12).

### 6.7 Coherence points in one submission, in order

1. Recording: `shadow::find/find_any` -> `refresh`/`gpu_writes`; `texture::upload`; descriptor writes.
2. `queue::execute` (`queue.rs:215-232`) -> `Host::execute_late` (`host.rs:7599`); `heap_worker::take_ready`; `watch::title_submission`.
3. `Host::submit` (`host.rs:7879`): `lock_submitted`; `settle(WHY_SYNC)` if not late, else `late_blocked` -> `relay_wait`/`settle`; `descriptor::sync_heaps` (`host.rs:7921`); `sweep()`; `descriptor::make_waiting`; `shadow::preparing(n)`; `watch::burst_begin`.
4. `watch::ask_once(spans)` (`host.rs:7968`), then `stale_under_flights` (+ `merge_under_writes`, possible `settle(WHY_STALE)`).
5. `run_deferred` per list (`host.rs:8021`): fills, copies, runs, refresh batching, texture refreshes, `GpuWrite` snapshots; `Batch::flush`.
6. `batch.flush`, `ask_once_end`, `burst_end`; `shadow::take_snapshots` (`shadow.rs:2015`).
7. `card_before` (`host.rs:6324`): SYNC list executed on the direct queue; CHECK list queued after the title's lists.
8. `ExecuteCommandLists(lists)` + `Signal` (`host.rs:8057`), `card_sent`. Not waited (late).
9. Between lists: the title's own queue/fence logic; `Step::Run` triggers `ask_once_end` + `unknown_written`.
10. After execution (relay thread): `relay_land` -> title memory updated -> `Late::Write/Signal`.
11. Present: `present_title` (`queue.rs:1646`): `watch::epoch_moves`, `settle_for_present` twice around `release_held_now`, `present_now`.

### 6.8 Worked chains

**Chain A: title writes 4 KiB into a vertex buffer, then draws** (note B, CONFIRMED except the guard re-arming sequence, which is not verified).

1. Title store. Write-watched memory: kernel sets the dirty bit (`xmem.rs:153`). View memory: first write to a guarded block faults, `on_write` (`watch.rs:2877`) -> `open` -> `GuardFaults`, block noted written.
2. Title records `IASetVertexBuffers` and the draw: `draw.rs:1902-1923`; `find_any` (`shadow.rs:5607`) finds or makes the `Shadow`; `Shadow::refresh` -> `defer_refresh`: `Step::Refresh` only, nothing copied.
3. Title `ExecuteCommandLists` -> `queue::execute` -> `Host::execute_late` -> `submit`: settle checks (`late_blocked`), `ask_once` (`GetWriteWatch` RESET over all refreshed ranges).
4. `run_deferred` -> `Batch::add`; `Batch::flush` -> `Shadow::update` -> `refresh_writes` returns the page written after `copied[page]`; `copy_stale` (whole 64 KiB page) or `copy_stale_fine` (4 KiB with WATCH_4K); `copy_mapped` reads title bytes into `Shadow.data`, `copied[page]=now`, `changed()`, `card_changed()`.
5. Plain copy (under 1 MiB): done, the card reads `data` over the bus. Card copy: `card_before` records the SYNC list: `CopyBufferRegion(shadow.buffer <- staging)` then hash passes, executed on the direct queue (`host.rs:6656`) before the title's lists.
6. Title's lists and `Signal` executed (`host.rs:8057`); the draw reads the vertex buffer.

**Chain B: a compute shader writes a buffer the title later reads** (note B, CONFIRMED).

1. Recording: root UAV or table UAV -> `Shadow::gpu_writes` -> `Step::GpuWrite` (also `memory.rs` for raw-address shaders).
2. Submit: `run_deferred` flushes that copy's refresh, `Shadow::writing` takes the snapshot (non-card) or `card_make_before` plus compare list (card copy); range added to `pending` and flight `back`.
3. Flight sent late: lists plus `Signal`; `LINE` gets `Flight`, `Late::Write`, `Late::Signal(title fence)`. Later submissions refresh around `pending` ranges, merge title changes (`merge_under_writes`) or settle (WHY_STALE/READ).
4. The fence reaches the flight value; `victory-relay` wakes, `relay_land`: card copy -> flagged pieces fetched with `CopyBufferRegion` into readback buffers, `card_merge_relay`; plain copy -> `relay_compared` + `find_all` + `relay_merge`; bytes written to title memory (`write_back` / `write_mapped`); `copy_back_done` releases the range to refreshes.
5. Only then `Late::Signal` -> `fence::set` and bottom-of-pipe `Late::Write` reach the title; the title reads after its fence or event.
6. An unrelated later refresh of those pages sees a write-watch bit from step 4 on the default path and may re-copy, re-send and re-hash them unless `OWN_ECHO` or `ALIAS_BACK` is set (effect inferred, code confirmed).

## 7. Shader and pipeline path

```mermaid
sequenceDiagram
  participant T as Title thread
  participant PL as pipeline.rs
  participant MK as make.rs
  participant W as victory-pipelines-N
  participant SC as shader_cache / victory-shader
  participant LB as library.rs (pipeline library)
  participant D as Host driver
  T->>PL: create_stream / create_graphics / create_compute
  PL->>PL: copy(stage, bytecode) -> shader(): blake3 key, bytes kept
  PL->>MK: hand_out -> Pending::new, make::early (if wanted_early)
  Note over T,MK: draw or dispatch, first use
  T->>PL: host_pipeline_for(pipeline, target_formats)
  PL->>MK: make::ready -> library::note_used
  alt not yet made
    MK->>W: start(p, REQUESTED) queue + condvar
    T->>MK: wait(p, frame) on DONE condvar, shared budget
    W->>PL: HostPipeline::new -> Shader::translated
    PL->>SC: shader_cache::host_shader(container)
    SC-->>PL: DXIL (cache hit) or emit::translate (miss)
    W->>LB: library::pipeline(name, load, create)
    LB->>D: LoadGraphicsPipeline / CreateGraphicsPipelineState
    W-->>MK: made.get_or_init, notify DONE
    MK-->>T: pipeline or None after budget
  end
  T->>T: None -> draw dropped, DROPPED++
```

Facts (all CONFIRMED, note A):

- **Creation is cheap and runs on the title thread.** `create_stream` (`pipeline.rs:751`) -> `copy` (`pipeline.rs:613`) -> `shader` (`pipeline.rs:109`): the full blake3 hash is the key of the `SHADERS` map; the first 16 hex digits appear in logs; container bytes are kept, nothing is translated. A comment at `pipeline.rs:6-8` says about 60,000 pipelines are created in the first 20 s and a few dozen are drawn.
- **Early queue.** `make::early` (`pipeline/make.rs:219`) queues a pipeline at priority EARLY if `library::wanted_early(key)` records it from an earlier run; `library::note_used` (`library.rs:728`) feeds the next run's list.
- **First use.** `make::ready` (`pipeline/make.rs:133`) -> `start` (`:344`) -> `wait` (`:240`).
- **What can block the title thread.** `wait` blocks on the `DONE` condvar until the pipeline is made or the slice ends. Also `early_textures` (`draw.rs:2748`, budget 12 ms default) and `heap_buffers` are not pipeline waits but run in the same `bind`.
- **Wait budget.** `VICTORY_PIPELINE_WAIT_MS` default 500 ms per title frame (`pipeline/make.rs:111-292`, logged once at first use). Shared across all threads by default (`shared_budget`, `:234`; `VICTORY_PIPELINE_WAIT_SHARED=0` makes it per-thread): a thread takes what is left of the frame's budget, waits until its pipeline is made or its slice ends, and gives back unused time. Budget 0 never waits. Time waited goes to `framelog::T::PipelineWaitUs`.
- **A draw without a pipeline.** Past the budget a draw or dispatch whose pipeline is not ready is dropped (module comment `pipeline/make.rs:10-13`). In code `prepare_for` returns false and `DROPPED++` (`draw.rs:1295`); dispatch does `once!` + `DROPPED++`. Nothing is retried or deferred for that draw; a later draw finds the pipeline made. A shader that does not translate sets `made = Some(None)` and its draws are dropped every time (`pipeline.rs:~178`). Pipelines created without a stream have `graphics=None` and the host refuses "graphics state not kept (plain description)" (`pipeline.rs:12-16`, `pipeline/host.rs:~738`); compute pipelines are fine. Slots 57 and 67 of the device table are not implemented, so the title goes without those pipelines (`device.rs:359`).
- **Workers.** `workers()` (`pipeline/make.rs:374`) starts `clamp(available_parallelism/2, 2, 8)` threads at BELOW_NORMAL priority. The queue has two deques, `requested` served before `early`. `drained()` (`:413`) logs and calls `library::save` at most every 20 s (`library.rs:592`).
- **Make.** `HostPipeline::new` (`pipeline/host.rs:520`) accepts vertex, pixel, mesh and compute. `Shader::translated` (`pipeline.rs:145`) -> `translate` (`pipeline.rs:189`): `probe_view_limit`, `Container::parse`, `native_programs`, `shader_cache::host_shader` (`shader_cache.rs:96`). With a cache dir `cached` (`shader_cache.rs:126`) -> `victory_pipeline::Cache::get_or_convert` (`crates/victory-pipeline/src/cache.rs:48`); key = converter id + version + input; atomic write-then-rename. On miss `victory_shader::emit::translate` (`crates/victory-shader/src/emit/mod.rs:324`). Then `root_signature` (`pipeline/host.rs:1109`), `library::name` (`library.rs:524`), `library::pipeline` (`library.rs:535`) -> `LoadGraphicsPipeline`/`LoadComputePipeline` (file-mapped `ID3D12PipelineLibrary1`), on miss `CreateGraphicsPipelineState` (`pipeline/host.rs:862`), `CreateComputePipelineState` (`:713`) or `mesh_pipeline`, then `StorePipeline`.
- **Format variants.** If the nine bound target formats differ from the pipeline's declared ones (`host::formats_differ`, `pipeline/host.rs:160`), `make::for_formats` (`pipeline/make.rs:174`) builds a variant chain (`VICTORY_TARGET_VARIANTS=0` disables).

Measured warm start (28 Nov 2026): 3,091 shader cache hits and 0 misses per run; 0 host pipelines compiled; about 99 % of shader lookups and 98 % of host pipelines done before the first world frame. Run tu-use2 (28 Nov 2026, streaming phase 55-116 s after launch): 1,000-3,400 draws per frame dropped "without a host pipeline" with none being made (about 260-270 when stable). That figure is a count of drops, not a time.

## 8. Command preparation and recording

### 8.1 Ordinary draw (note A, CONFIRMED)

`list.rs:1678 state::draw_indexed` -> `count_draw` -> `list.rs:145 with_state` -> `draw.rs:4725 State::draw_indexed` (`gather_ends` `:3683`; rectangle-topology check `completes_rects` `:4662`; `State::draw` also has `rectangles` `:4668`, CPU expansion for the RECTANGLES topology) -> `prepare` (`:1860`) -> `prepare_for` (`:1865`): `pipeline::host_pipeline_for` -> `make::ready` / `for_formats`; rejects compute/mesh kind mismatch -> `bind` (`:1966`): batch bookkeeping, `early_textures` (`:2748`), host `SetDescriptorHeaps` if changed, `SetGraphicsRootSignature` if changed, `SetPipelineState` if changed, `list.keep(pso/root)`, per stage `State::tables` (`:4246`), `memory_ready` (`:1833`), user-data dwords from `host_word`/`user_value` (`:1784`, `:1754`) into `SetGraphicsRoot32BitConstants`, root CBV/SRV by `root_view` (`:1322`) or `root_srv_table` (`:2322`), special slots `SLOT_MEMORY` and `SLOT_STRIDES` via `heap_buffers` (`:2412`), root UAVs `root_uav` (`:2209`) -> per used vertex slot `shadow::find_any` + `Shadow::refresh` (deferred step) + host `IASetVertexBuffers`; the same for the index buffer; `list::ensure_state(RENDER_TARGET)` per target and depth transitions -> host `DrawIndexedInstanced`, `DRAWN++`. On any false: `DROPPED++`.

### 8.2 ExecuteIndirect

`list::execute_indirect` (`list.rs:1742`): `signature::layout` gives stride and arguments; only single-argument signatures are supported (draw 0, indexed 1, dispatch 2, mesh 10, 105 treated as 2); others are dropped (`INDIRECT++`, one info line per signature at `list.rs:~1790`). `State::execute_indirect` (`draw.rs:4770`): skip checks, `pipeline::host_pipeline`, `shadow::find_any` for arguments and the 4-byte count, `host_signature` (`draw.rs:5285`), `count_indirect` (`draw.rs:1469`).

- **Default path** (INDIRECT_BATCH and INDIRECT_WINDOW unset): `args.refresh` (deferred step) and counter refresh; `indirect::bound_split` (`indirect.rs:403`) -> `validate_layout` (`:366`) -> `clamp_into` (`:442`) -> `record_clamp_split` (`:483`) records on the host list a compute dispatch of an HLSL clamp shader that copies and clamps the records into a device-local scratch buffer and charges a per-list budget buffer (`BUDGET` 2^27, `MOST_DRAW` 2^23, `GROUPS` 2^20, `indirect.rs:60-64`). That dispatch replaces the compute root signature and pipeline, so `State` zeroes `host_pipeline` and `host_roots[1]`. Then `prepare` / `prepare_for(mesh)` / `bind(compute)` and host `ExecuteIndirect(signature, max, scratch, at, count_buffer, count_off)` (`draw.rs:~5100`).
- **Scripts' path (`VICTORY_INDIRECT_BATCH=1`)**: `execute_batched` / `batched` (`draw.rs:5133`, `:5149`; `IndirectBatch` `:572`; `open_batch` `indirect.rs:1402`; `batch_eligible` `:1301`; `encode_job` `:1282`): one clamp dispatch per batch stores each job's records into `HostList.indirect_batch`; executions read their slot with no count buffer. A batch closes at a `Boundary` (dispatch, store-capable draw, list change, buffer growth). Dispatch kind is never batched.
- **Windows** (`VICTORY_INDIRECT_WINDOW=1`, off): `Window` `draw.rs:280`, `bound_ahead` `indirect.rs:428`. Batching takes precedence (doc comment `draw.rs:~525`).
- At list close: `indirect_common`, `batch_common`, `card_budget_out` (`HostList::close`, `host.rs:8668`).

### 8.3 Dispatch and DispatchMesh

Dispatch: `state::dispatch` (`list.rs:1646`) -> `State::dispatch` (`draw.rs:3711`): `batch_boundary(Dispatch)`, `gather_ends`, skip/builder/ray checks (`is_builder`, `builder_runs`, `idle_without_rays`), `pipeline::host_pipeline` -> `make::ready`, `bind(list, p, true)`, `group_split(p)`, host `Dispatch`, `DISPATCHED++`, `ambient` (`draw.rs:3803`). Mesh: `State::dispatch_mesh` (`draw.rs:4107`) = `prepare_for(.., mesh=true)`, cast to `ID3D12GraphicsCommandList6`, `mesh_scissor`, `DispatchMesh(x,1,1)` (y/z not equal to 1 warns once; DispatchMeshX with `indirect != 0` is dropped). Host mesh pipelines need `host.mesh_shaders()` (`pipeline/host.rs:~536`).

### 8.4 Descriptors

- A title heap is `descriptor::Heap` (`descriptor.rs:49`): view slots 32 bytes, sampler 16, RTV/DSV 128; handles are raw addresses (`descriptor.rs:1-8`). `create_heap` (`:1528`) registers shader-visible heaps in `SHADER_HEAPS` and write-watches placed ones.
- Host heap: `Heap::host()` (`descriptor.rs:82`) builds `HostHeap::new` lazily at first draw use (comment: about 1M views costs over 100 MB commit). Size 1<<21 views if the host accepts, else 1,000,000 (`probe_view_limit`, `descriptor/host.rs:1260`), plus `DYNAMIC` = 1<<18 slots (`:1305`) for per-draw tables.
- Writing a view: `create_cbv/srv/uav` (`descriptor.rs:1300-1323`) -> `record` (`:1158`, writes a 12-byte `[VIEW_TAG, index, generation]` record into title memory) -> `mirror` (`:221`) -> `HostHeap::mirror` (`descriptor/host.rs:2588`) makes the host descriptor, or queues the index in `Heap.pending` if the host heap does not exist yet. RTV/DSV only record `RtvRecord`; host views are made at `set_targets`.
- `CopyDescriptors`: `copy` (`descriptor.rs:1460`) -> `copy_simple` (`:1444`): `memmove` plus `mirror` per destination.
- Raw writes into placed heaps: `sync_heaps` (`descriptor.rs:247`, `VICTORY_HEAP_SYNC` default on) reads write-watch pages, fingerprints and mirrors changed slots (`mirror_copied`). It is called once per submission at `host.rs:7921`. `VICTORY_HEAP_SYNC_BATCH` is off by default (scripts: on).

### 8.5 Per-frame heap pass

Inside `bind`, when a stage has root SRV `SLOT_STRIDES`, `State::heap_buffers` (`draw.rs:2412`) runs. Per list once (`list.first_use`); the pass body once per frame (static `FRAME` compared with `frame::current()`, `draw.rs:2436`): slots written since the last pass (all every 16 passes) are re-mirrored and copied (`buffer_copy`), spans per `Shadow` get `shadow.refresh`, then `heap_worker::kick(heap)` else `State::heap_textures` (`draw.rs:3181`, `VICTORY_HEAP_TEXTURES` default on, `VICTORY_TEXTURE_STAGE_MB` 192 per frame). Counters `HEAP_BUFFER_PASSES` (`draw.rs:1179`), `HEAP_BUFFER_MICROS`, `HEAP_PASS_PARTS`. The `VICTORY_LOOKUP_CACHE` is not a descriptor cache; it is `lookup_cache()` in `shadow.rs:5688-5719`, a per-thread memory of which `Shadow` covers an address range (default on).

Measured: in run tu-use2 (28 Nov 2026, streaming phase 55-116 s) the per-frame heap pass took 96-240 ms (39-47 ms when stable).

### 8.6 List and allocator pooling

Each `HostList` owns one `CreateCommandAllocator(DIRECT)` and one `CreateCommandList(DIRECT)` (`host.rs:5986`, `:6032`); a prelude pair is made lazily (`host.rs:1746`; `VICTORY_LAZY_PRELUDE=0` makes it with the list). At submission the host side is detached (`list::detach`, `list.rs:463`; `detach_parts`, `:381`; `Detached`, `:190`) because the queue may run it after the title resets its list; the title list takes `fresh_list()` (`list.rs:250`). Pool `IDLE` (`list.rs:226`): at most 512 lists / 256 MB (`IDLE_MOST` `:242`); `recycle` (`list.rs:270`) calls `host.reset()` after the submission has landed; `VICTORY_LIST_POOL=0` disables (`pools()` `:244`). Title allocators are dummies (`allocator_reset`, `list.rs:618`, no-op). `HostList::reset` (`host.rs:8719`) calls `allocator.Reset()` then `list.Reset`; it is called from `recycle` (after landing, via `land()` `host.rs:5202`) and from the title's own `reset` (`list.rs:639`). That no other reset site races is inferred (not audited, note C).

## 9. Submission and synchronization

### 9.1 Sequence (scripts' set: ASYNC_SUBMIT on)

```mermaid
sequenceDiagram
  participant R as Title render / recording threads
  participant S as victory-submit
  participant Y as victory-relay
  participant Q as Host direct queue and card
  R->>R: queue::execute -> execute_now -> submit_cut
  R->>R: list::detach_parts -> Held::Value/Run in queue.held
  R-->>S: release_held -> wake (WORK condvar)
  S->>S: worker -> release_held_now (RELEASING mutex)
  S->>S: drain: Held::Wait / Value (late_met) / Run
  S->>S: Host::execute_late -> submit: lock_submitted
  S->>S: late_blocked / relay_wait or settle
  S->>S: sync_heaps, run_deferred, Batch::flush, take_snapshots
  S->>Q: card_before SYNC list (ExecuteCommandLists)
  S->>Q: ExecuteCommandLists(title lists + CHECK) + Signal(host fence)
  S-->>Y: push Flight to LINE, RELAY_MOVED.notify_one
  Q-->>Y: fence value reached (GetCompletedValue)
  Y->>Q: relay_card_back fetch (CopyBufferRegion readback)
  Y->>Y: merge into title memory, Late::Write, Late::Signal
  Y-->>R: fence::set (title fence) / SetEvent
  R->>R: present_title: release_held_now(false), release_held(true)
  Note over R,S: render thread blocks on RELEASING while S drains
  R->>Q: present copy list via execute_own, Present(0,0)
```

Default (ASYNC_SUBMIT off): the same `execute_late` / `submit` steps run on the title thread inside `queue::execute` (`queue.rs:1131`), under the submission lock; there is no wake or `RELEASING` hand-off (note B, C). Comment at `queue.rs:402-407` says that before the submit thread existed the render thread was inside `queue::execute` 202 ms of 292 ms (run 213); a comment quotes this, it is not one of the measurements in this document.

### 9.2 Locks

| Lock | Where | Held across | Status |
|---|---|---|---|
| `queue.held` mutex (per queue) | `queue.rs:832` `drain`, `:191` `submit_cut`, `:1471` `signal`, `:1498` `wait` | pop/push of `Held`; dropped around `execute_late` (`queue.rs:921-931`) | CONFIRMED |
| `WAITING`, `WORK` | `queue.rs` | queue list, condvar flag | CONFIRMED |
| `RELEASING` static mutex | `queue.rs:790` `release_held_now` | whole drain loop; one releaser at a time | CONFIRMED |
| Submission lock `Host.submitted: Mutex<u64>` | `host.rs:5034` `lock_submitted` | everything from `lock_submitted` to send, including all steps and `card_before` | CONFIRMED |
| `LINE` and its condvars `RELAY_MOVED`, `LINE_MOVED` | `host.rs:7640`, `:5282`, `:5272` | flight list | CONFIRMED |
| `settle` takes the submission lock | `host.rs:4993`; `VICTORY_SETTLE_UNLOCKED=1` (`host.rs:5100`, off) removes it | - | CONFIRMED |
| `physical()` mutex and `title_memory_remapping()` write guard | `xmem.rs:831`, `watch.rs:2754` | remap (title thread) vs readers of title memory | CONFIRMED |
| Per-list `Mutex<State>` | `list.rs:117-121` | one recording call | CONFIRMED |
| `BUFFERS` RwLock | `shadow.rs:5739` | address lookup | CONFIRMED |
| `queue.rs:124 fn lock` | poison-ignoring `Mutex::lock` helper, not one lock | - | CONFIRMED |

### 9.3 Fences

| Fence | Created | Signalled | Waited by | Status |
|---|---|---|---|---|
| Title fences (software `Fence{value:AtomicU64,waiters}`) | `fence.rs:43` `create` (`device.rs:433`) | title `Signal` (`fence.rs:139`, immediate); queue Signal (`queue.rs:1471`): immediate, `Held::Signal`, or `Late::Signal` set by `relay_land`/`settle` via `fence::set` (`host.rs:7384`, `:7848`) | title thread on its own event (`SetEventOnCompletion` pushes to `waiters`, `fence.rs:121`); null event (blocking): `queue::wait_for_queued_present` then `host::settle_for_fence()` (`fence.rs:104-109`), else returns E_NOTIMPL | CONFIRMED |
| `Host.fence` (host direct queue) | `host.rs:1421` | `Signal` after each send (`host.rs:8058`, `:8108`) and fetch lists (`host.rs:7040`, `:7140`) | `settle` (`host.rs:7770`), `late_helper` (`host.rs:5248`), `relay_wait_for` (`host.rs:5334`), `relay_worker` (`host.rs:5445`), sync submit (`host.rs:8113`); a single `Host.event` used under the submission lock | CONFIRMED |
| Card clock fence | `host.rs:6084` | `card_sent` (`host.rs:6103`) | `victory-card-clock` (`host.rs:1105`) | CONFIRMED |
| Relay fetch fence | `host.rs:6841` | `host.rs:7040` | relay thread (`host.rs:7047`) | CONFIRMED |
| Queue2 lane fences, `order`, `reached` | `queue2.rs:177`, `:345-346` | `Lane::send` (`queue2.rs:269`), `sent_up` (`:445`), `hold` | queue2 threads; CPU for down job in `relay_land`/`card_back` | CONFIRMED (only with QUEUE2) |
| Test-only fences | `indirect.rs:1669`, `:3999`; `tails.rs:723`; `device.rs:545`; `inplace.rs:731`; `tiles.rs:983` | - | - | CONFIRMED for indirect/tails (`#[cfg(test)]`); INFERRED for the others |

### 9.4 Every blocking point on the frame path

| # | Blocking point | Thread | Condition | Where | Status |
|---|---|---|---|---|---|
| 1 | Pipeline wait (`DONE` condvar) | recording thread | pipeline not made at first use | `pipeline/make.rs:240` `wait`; budget 500 ms per frame, shared | CONFIRMED |
| 2 | Per-list State mutex | recording | concurrent calls on one list | `list.rs:145` | CONFIRMED |
| 3 | `early_textures` budget (12 ms default) | recording | texture pass in `bind` | `draw.rs:2748`, `:103` | CONFIRMED |
| 4 | `heap_buffers` pass | first recording thread per frame | once per `frame::current()` | `draw.rs:2412` | CONFIRMED |
| 5 | `queue.held`, `WAITING` mutexes | title in `execute_now` | contention | `queue.rs:191` | CONFIRMED |
| 6 | `RELEASING` | render thread in `present_title` | submit thread draining | `queue.rs:796`, `:1646` | CONFIRMED (code); weight see section 13 |
| 7 | Submission lock | submit role, `settle` callers | any holder | `host.rs:5034` | CONFIRMED |
| 8 | `late_blocked` -> `relay_wait` / `settle` | submit role | a refresh-free read of flight-written memory (`WHY_READ`), `Step::Run` (`WHY_RUN`) | `host.rs:3909`, `:5303` | CONFIRMED |
| 9 | `stale_under_flights` -> `settle(WHY_STALE)` | submit role | title wrote a page shaders of an unlanded flight may write and merge not possible | `host.rs:4820` | CONFIRMED |
| 10 | `late_most()` flights (256 lists) | submit role | too many in the air (`WHY_MOST`) | `host.rs:7639-7667` | CONFIRMED |
| 11 | `card_results_low()` -> `settle(WHY_MOST)` | submit role | compare results buffer low | `host.rs` (note C step in `submit`) | CONFIRMED |
| 12 | Bottom-of-pipe writes without `late_writes()` -> `settle(WHY_WRITES)` | submit role | - | `host.rs:7639-7667` | CONFIRMED |
| 13 | Held value waits | submit role | `Held::Value` not met (`late_met`, `host.rs:4921`, may `settle_now(WHY_VALUE)`) | `queue.rs:832` | CONFIRMED |
| 14 | `sweep()` forced settle | submit role | present-ahead and more than 1.5 s since last sweep | `host.rs:225`, `:7932` | CONFIRMED |
| 15 | Title blocking fence wait | title | null event `SetEventOnCompletion` | `fence.rs:104-109` -> `settle_for_fence` | CONFIRMED |
| 16 | `settle_for_present` x2 | render thread | line not empty | `queue.rs:1676-1678`, `host.rs:4999` | CONFIRMED |
| 17 | `XMemMapPhysicalPages` | title | `physical()` mutex, remapping guard excludes readers | `xmem.rs:825-831` | CONFIRMED |
| 18 | `ResizeBuffers` path | render thread | size/format change | `host.rs:11543-11547` (`settle_now(WHY_SYNC)`) | CONFIRMED |
| 19 | `Present` itself | render thread | DXGI flip, 2 buffers | `host.rs:11671` | CONFIRMED (call); what it blocks on INFERRED |
| 20 | Non-late path (`VICTORY_GPU_TIMING`, `RELAY=0`) | submit role | `WaitForSingleObject(INFINITE)` after each group | `host.rs:8099-8118` | CONFIRMED |
| 21 | QUEUE2 landing/fetch waits | relay/submit | lane event | `queue2.rs:288` `Lane::wait` | CONFIRMED (only with QUEUE2) |

Reason codes for settles (`WHY_*`, `host.rs:3849-3857`): SYNC 2, CARD_DONE 3, VALUE 4, STALE 5, READ 6, RUN 7, MOST 8, WRITES 9, FENCE 10. With relay on, `settle` does not wait for the card by itself but waits via `relay_wait(why,true,..)` until `line.line.is_empty() && !line.settling` (`host.rs:7732-7739`).

### 9.5 Lifetimes and reuse

- Host command lists: allocator reset happens in `HostList::reset` (`host.rs:8719`), called from `list::recycle` (`list.rs:270`) after the flight has landed (`land()` `host.rs:5202`). `Detached{host,_uploads,_state}` (`list.rs:274`) keeps upload memory and descriptor slots until recycle.
- Retired objects: `host::retire`/`retire_resource` (`host.rs:257-289`) drop at once if `STARTED<=FINISHED`, else park in `RETIRED` tagged with `STARTED`; `bury(finished)` (`host.rs:361`) drops those up to `finished`, called after every landing (`relay_land` `host.rs:7389`, `settle` `:7853`, sync `:8148`). Optional `victory-reaper` (`VICTORY_REAPER`, off, `host.rs:411-490`).
- Present copy lists: `Presenter.ahead: Vec<(HostList,u64)>` reused when `flown <= FINISHED` (`host.rs:11581-11588`).
- Card lists: `card_done(plan)` gives back sync and check lists at landing (`host.rs:6812`); allocator resets at `host.rs:6526`, `:6719` are inferred card work lists.
- Read-backs and bottom-of-pipe writes run in line order at landing (`read_backs` `host.rs:5818`).

### 9.6 Optional second queue pair (QUEUE2, default 0)

Two COPY queues, "down" (bit 1) and "up" (bit 2), each with its own fence (`queue2.rs:170-177`, `Lane::new`), created lazily by `second()` (`queue2.rs:511`); buffers only. Up: `card_before` (`host.rs:6474-6505`) sends changed title bytes into a landing buffer in card memory on the copy queue, the direct queue waits on the up fence (`queue2.rs:460-468`) and copies landing to the card copy. Down: fetches of shader-written pieces (`host.rs:7013-7018`, `:7113-7121`, `:7491-7498`) wait for the direct fence value behind the flight (`queue2.rs:263`); the CPU waits its fence by event (`Lane::wait`, `queue2.rs:288`). A comment at `queue2.rs:1-17` gives the reason (the fetch stood behind every flight). Its value in the measurement scripts is not recorded in the notes.

## 10. Presentation path

### 10.1 Planes and composition

`queue::present` (slot 30, `queue.rs:1627`) wraps `present_title` (`queue.rs:1646`), then `framelog::add(PresentUs)` and `framelog::frame()` (`queue.rs:1638-1639`). `shown()` reads planes (`queue.rs:1341`; `MOST_PLANES=4`, `MOST_RESOURCES=4`). `present_now` (`queue.rs:1698`) picks the host texture of the base resource and calls `Host::present_now` (`host.rs:11522`), which builds a closed host list: transition texture to COPY_SOURCE, back buffer PRESENT to COPY_DEST, `CopyResource(back, texture)`; if there are other planes, back to RENDER_TARGET and `record_over` (`host.rs:11415`; shader `OVER_PASS`, `host.rs:11244`: fullscreen triangle, `SampleLevel` with static LINEAR/CLAMP sampler, premultiplied-alpha blend ONE/INV_SRC_ALPHA, placement from the source rect only); back to COPY_SOURCE; optional `fpsbox::draw` (`VICTORY_FPS_COUNTER`); barriers back to PRESENT; `texuse::stamp_present` (`host.rs:11655`). A comment at `queue.rs:1316-1318` says the plane is scaled to the whole screen and, per comment, the interface plane is 3840x2160 and the first plane 1920x1080; the real run's sizes are not verified.

### 10.2 Swap chain

Built on first call (`presenter`, `host.rs:11686`): `CreateSwapChainForHwnd(&self.queue, hwnd, ..)` with Width/Height equal to the base resource size, `BufferCount = BUFFERS = 2` (`host.rs:10849`), `DXGI_SWAP_EFFECT_FLIP_DISCARD`, `BufferUsage=RENDER_TARGET_OUTPUT`, `SampleDesc 1`, Flags 0. Format mapping `swap_format` (`host.rs:10839`): 27..32 to R8G8B8A8_UNORM, 87/90/91 to B8G8R8A8, 23..25 to R10G10B10A2, 9..14 to R16G16B16A16_FLOAT. Window is `title_window()` or `window()` (thread `victory-window`, `host.rs:12161`). No `SetMaximumFrameLatency`, waitable object or `ALLOW_TEARING` appears in `host.rs` (grep, note C). On size or format change: `settle_now(WHY_SYNC)` then `ResizeBuffers(2,..)` (`host.rs:11543-11547`).

### 10.3 Present call

The present copy list is sent by `execute_own` (`host.rs:7675`) = `submit(late=true)` as a flight by default (`late_free_present`, `host.rs:3267`), else `self.execute(&[copy])` and waited. Then `swap_chain.Present(0, DXGI_PRESENT(0))` (`host.rs:11671`): sync interval 0, flags 0; an error is logged once (`host.rs:11672-11676`), not turned into `fail`; `Meter::frame` (`host.rs:11678`).

### 10.4 Pacing and what the render thread blocks on

Pacing is the title's, via `frame.rs`: the title sets the interval through device slot 78 `frame::set_interval(length_us)` (0 gives 16667 us; `VICTORY_FRAME_SCALE` multiplies, `frame.rs:62-69`); `frame::wait` (slot 80) sleeps to the next absolute tick (`next_tick`); the ORIGIN event advances `FRAME` (`frame.rs:254-260`). The host `Present(0,0)` is not paced by the layer. The 33.333 ms value is title-supplied, not in code (note C).

In `present_title` (`queue.rs:1646`, default path) the render thread: calls `watch::epoch_moves(MOVED_BY_PRESENT)`; `note_planes`; if `present_queued()` queues and returns (off by default); else `release_held_now(false)` (waits on `RELEASING` if the submit thread drains), then `release_held(forces())` which forces `release_held_now(true)`; `T::PresentLineUs` ("lines and settling") covers this portion; then `present_now` (`T::PresentShowUs`, "copy and show"). Two `settle_for_present` calls surround `release_held_now` (`queue.rs:1676-1678`, note B). With `VICTORY_PRESENT_QUEUED=1` (off, needs ASYNC_SUBMIT, present-ahead, no `VICTORY_CAPTURE*`) `queue_present` puts `Held::Present(n)` at the end of every queue line (`queue.rs:638`), the title returns at once, and `run_present` (`queue.rs:691`) runs `present_now` on the submit thread.

Measured (run tu-off1, 28 Nov 2026, "usual frame" line): render thread ran 7 ms; 93.1 ms in the present call, of which lines and settling 90.8 ms and copy and show 2.3 ms; 2.7 ms in submit calls. Run cy-chg6 (26 Nov 2026): about 97 ms blocked in Present. What `Present` itself blocks on (DXGI queue depth versus the layer's own settle) is not measured separately: the split above says most of the present call is "lines and settling", which is the layer's `release_held`/settle portion, but which of those waits dominates is not measured.

### 10.5 Frame boundary

At the end of a title PresentX (default path): `present_title` -> `present_now` (`FRAMES+=1`; power-of-two frame log; `host.present` -> `Meter::frame` `host.rs:10898`: gap of 1 s or more gives "a frame of a second or more"; every 1 s or more per-frame lines; every 5 s or more memory/texture/heap-queue/driver lines and the " fps, " line, `host.rs:11058-11160`) -> back in `queue::present`: `framelog::frame()` -> `cardmeter::collect()`, per-frame deltas, every 5 s "frame times", "usual frame", "long frame" lines (`framelog.rs:562-622`). The once-per-second `sweep()` runs inside a submission's preparing (`host.rs:7930`), not at present. No frame-end hook for texture-queue service or trims was found; many `frame::current()` consumers (about 48) read it lazily (inferred, note C).

## 11. Existing optimization mechanisms

Described as the code or its comments say; no effect is claimed beyond that. "Scripts" = set by the measurement scripts.

| Mechanism | Switch | Default | Where in code | What it avoids (code/comments) |
|---|---|---|---|---|
| Late submission with relay landing | `VICTORY_RELAY`, `VICTORY_LATE_WAIT` | on (stage 2 / late 3) | `shadow.rs:1264`; `host.rs:3213`, `:7599` | Waiting for the card at each title submission; flights land on `victory-relay` |
| Submit thread | `VICTORY_ASYNC_SUBMIT` | off (scripts on) | `queue.rs:424`, `:430` | Title thread running submission steps; a comment at `queue.rs:402-407` says the render thread was in `queue::execute` 202 of 292 ms before |
| Present sent ahead | `late_free_present` | on with late | `host.rs:3267` | Waiting for the present copy list |
| Queued present | `VICTORY_PRESENT_QUEUED` | off | `queue.rs:638`, `:691` | Title waiting in present |
| Copy queues | `VICTORY_QUEUE2` | 0 (scripts set it) | `queue2.rs`; `host.rs:6474-6505` | Fetch standing behind every flight (comment `queue2.rs:1-17`) |
| Per-submission write-watch ask | `VICTORY_ASK_ONCE` | on | `watch.rs:469` | One `GetWriteWatch` asking per submission |
| Ask burst | `VICTORY_ASK_BURST` | off | `watch.rs:522`, `:616` | Reusing askings across an epoch |
| 4 KiB write tracking | `VICTORY_WATCH_4K` | off (scripts on) | `watch.rs:68` | Copying whole 64 KiB pages for small writes |
| Partial-edge copies | `VICTORY_REFRESH_EDGES` | off (scripts on) | `shadow.rs:4740` | Copying whole pages at range edges |
| CPU fast copy | `VICTORY_COPY_FAST` | off (scripts on) | `fastcopy.rs:96`; `host.rs:10498` | `ReadProcessMemory` for title-to-copy moves |
| Guard cache / walk / alias back | `VICTORY_GUARD_CACHE`, `_GUARD_WALK`, `_ALIAS_BACK` | off (scripts on) | `watch.rs:1348`, `:2104`, `:2440` | Repeated `VirtualQuery`/`VirtualProtect`; guard faults on copy-back writes |
| Light refresh | `VICTORY_LIGHT_REFRESH` | off | `watch.rs:1464`; `shadow.rs:4601` | Lock and kernel asking for a range |
| Merge of title writes under flights | `VICTORY_MERGE_MASK`, `VICTORY_MERGE_RUNS` | 1 (`DEFAULT_ENV`); 512 (scripts raise) | `shadow.rs:4202`; `host.rs:4820` | Settling for "title memory changed under shader writes" |
| Fill-ahead | `VICTORY_FILL_AHEAD` | learn (`DEFAULT_ENV`) | `host.rs:4088` | Waiting for flights before a read-only fill of title memory |
| Lookup cache | `VICTORY_LOOKUP_CACHE` | on | `shadow.rs:5688-5719` | Repeated address-range lookups |
| Card copies and 64-thread hash | `VICTORY_CARD_BUFFERS`, `VICTORY_CARD_HASH64` | on | `shadow.rs:171`; `host.rs:2744` | Bus reads of large buffers; hashing cost per piece |
| Compare-before-send variants | `REFRESH_COMPARE`, `COPY_CHANGED`, `OWN_ECHO` | off | `shadow.rs:2571`, `:4990`; `own.rs:260` | Re-sending pages the layer's own landing wrote |
| Indirect batching | `VICTORY_INDIRECT_BATCH` | off (scripts on) | `draw.rs:544`, `:5133` | One clamp dispatch per call |
| Indirect windows | `VICTORY_INDIRECT_WINDOW` | off | `draw.rs:341` | - |
| Heap sync batching | `VICTORY_HEAP_SYNC_BATCH` | off (scripts on) | `descriptor.rs` (switch read there, note A) | Per-draw heap sync |
| Heap worker | `VICTORY_HEAP_WORKER` | off | `heap_worker.rs:222` | Texture pass on the recording thread |
| Texture stage cap | `VICTORY_TEXTURE_STAGE_MB` | 192 | `draw.rs:3181` | Unbounded per-frame staging |
| Texture no-wait | `VICTORY_TEXTURE_NO_WAIT` | off (scripts on) | `texture.rs:506` | Waiting for the mapping lock |
| Texture use feedback, LRU, tiles | `VICTORY_TEXTURE_USE`, `_LRU`, `_TILE_HEAP_MB` | 1 / 1 / 16 (`DEFAULT_ENV`) | `texuse.rs`; `resource.rs:2080`; `tiles.rs:670` | Uploads of textures not sampled; re-creation after release (comment `main.rs:131-137`) |
| Sections of 2 MiB | `VICTORY_SECTION_MB` | 2 (`DEFAULT_ENV`) | `xmem.rs:471` | Page-by-page remapping (comment `main.rs:152-155`) |
| Pipeline library and shader cache | `VICTORY_SHADER_CACHE_KEY`, library switches | on | `shader_cache.rs:96`; `library.rs:535` | Translation and driver compile at run time |
| Early pipelines, worker pool, shared wait budget | `VICTORY_PIPELINE_WAIT_MS`, `_WAIT_SHARED` | 500, on | `pipeline/make.rs:111-292` | Title waiting for compiles |
| List pool, lazy prelude | `VICTORY_LIST_POOL`, `VICTORY_LAZY_PRELUDE` | on | `list.rs:226`, `:244`; `host.rs:1746` | Creating lists and allocators each frame |
| Fast cores | `VICTORY_FAST_CORES` | on | `framelog.rs:237` `keep_on_fast_cores` | Scheduling on slow cores |
| DirectStorage at submit | `VICTORY_DSTORAGE_AT_SUBMIT` | on | `dstorage.rs:1063-1078` | Request start latency |
| Recording speedups | `VICTORY_RECORD_FAST` | off | note A | - |

## 12. Existing instrumentation and gaps

### 12.1 What is counted or timed

| Area | Counter / line | Where | Notes |
|---|---|---|---|
| Frame totals | `framelog::T` cumulative atomics: `PresentUs`, `PresentLineUs`, `PresentShowUs`, `ExecuteUs`, `WorkerUs/UserUs/KernelUs`, `Submissions`, `PrepareUs`, `CardWaitUs`, `CardIdleUs`, `CopyUs/CopyBytes`, `CopyBackUs/Bytes`, `Remap*`, `RefreshUs`, `Uploads`, `PipelineWaitUs`, `GuardFaults`, `PaceUs`, `Disk*`, `CardSync/Check/ListsUs` | `framelog.rs:26-116`; deltas at `framelog::frame()` (`framelog.rs:562`) | Always compiled; the 5-second lines need `framelog::on()` (`VICTORY_FRAME_LOG`) or a diagnostics build |
| "usual frame" line | mean of plain frames, fields listed in note C | `framelog.rs:415`, `:544`; long frame = frame > max(1.5*usual, usual+40 ms) (`:520`) | Render thread ran, in present call, in submit calls, submit thread at work, card idle, etc. |
| Recording | `T::RecordNs/RecordCalls`, `H::RecordNs` | `list.rs:145` `with_state` via `copystat::recorded` (`copystat.rs:1062`) | Diagnostics only |
| Draws | `DRAWN`, `DROPPED`, `DISPATCHED`, `DRAWS`, `DISPATCHES`, `INDIRECT` | `draw.rs:1144`, `:1295`, `:1307`; `list.rs:1807`, `:1799` | Counts, no time |
| Heap pass | `HEAP_BUFFER_PASSES`, `HEAP_BUFFER_MICROS`, `HEAP_PASS_PARTS` | `draw.rs:1179` | - |
| Pipelines | `KEPT`, `DROPS`, `WAITING`, `PEAK`, `VARIANTS`, library `MADE`/`LOADED`, shader cache `HITS`/`MISSES`, `PipelineWaitUs` | `pipeline.rs:87`; `make.rs`; `shader_cache.rs` | - |
| Memory sync | `watch::sync_line`, `late_line`, `shadow::back_line`, `exact_line`, `placed_line`, `own::line`, `cycle::line`, `fill_ahead::line` | `watch.rs:364`; `host.rs:5510-5560`; `shadow.rs:2172`, `:6201`, `:232` | Per-second lines |
| Submission | `SUBMISSION_US[0..1]`, `PREP_PARTS[0..5]` (ask/settle, run_deferred, flush, snapshots, card_before, send) | `host.rs:1011`; `host.rs` submit | Preparing = `prepared-started` minus nested settles |
| Card | card clock (`CARD_CLOCK_US[0..2]`, "% busy" = 1 - idle/ms), `cardmeter` timestamps read about 1 s after recording (`AFTER`=1000 ms) | `host.rs:1135`; `cardmeter.rs` | Card meter on only in diagnostics builds unless set |
| Per-command card time | `VICTORY_GPU_TIMING` ("the card's time by command", slow host list over 50 ms) | `host.rs:2284` | Diagnostic; disables `late` (`host.rs:3216`) |
| Sampling profiler | `VICTORY_PROFILE=1` (+`_AFTER`, `_HZ`, `_EVERY`, `_OUT`) | `profile.rs:2899` | Diagnostics builds |
| Copy statistics | `copystat::C` (copies, refreshes, watches, guard faults, snapshots, back compared, ...) | `copystat.rs:11` | `diagnostics` feature only |
| Device loss | `fail()` logging, `TRAIL`, DRED (`removal_data`) | `host.rs:1261`, `:8235`, `:8249` | `VICTORY_D3D12_DRED` diagnostics builds |
| Driver errors | `drvwatch` (`EvtSubscribe`) | `drvwatch.rs:71` | `VICTORY_DRIVER_WATCH=0` disables |

### 12.2 Instrumentation gaps (opportunities to measure)

These are stages for which the notes list no counter or timer. They are listed as places where measurement is absent today.

- Recording time exists only in diagnostics builds (`RecordNs`); per-thread recording-thread identities are not recorded (the layer does not name them).
- Time inside individual `Step` kinds (`Copy`, `Fill`, `Run`, `Texture`) is not split in the "preparing" total except through the `PREP_PARTS` six buckets and `copystat` in diagnostics builds.
- Time the render thread spends on `RELEASING` is not a separate counter; it is inside `PresentLineUs`, mixed with `settle_for_present` waits.
- What `Present(0,0)` blocks on (DXGI) is not isolated; `PresentShowUs` covers copy list plus `Present`.
- The wait in `late_blocked`/`relay_wait` is counted by `WHY_*` reasons in `late_line`, but time per reason on the submit thread is not shown in the "usual frame" line (the line shows total "waiting for the card").
- The relay thread's own phases (fence wait, card fetch, merge, write-back) feed one `CopyBackUs` figure; no per-phase times in the notes.
- Frame-end work for texture queue service has no hook, so there is no per-frame boundary stat for it (inferred, note C).
- Descriptor `sync_heaps` has `SYNCED`/`SYNC_PARTS` counters (`descriptor.rs:456`), but its time is not in the "usual frame" fields (not verified).
- DirectStorage worker time is not in the frame fields beyond `Disk*` counters.

## 13. Performance-critical paths

Each cell is a cited measurement ("measured (run X, date)") or "not measured". All runs: Ryzen 7 5800X, RTX 4060 8 GB, Series S profile, the prologue's cell scene, scripts' switch set unless stated. The runs below were taken in the scripts' set, so they describe the scripts' path (section 1.4), not the default.

| Stage | CPU | GPU | Synchronization | Memory | Repeated work |
|---|---|---|---|---|---|
| Title recording (list calls, draws, indirect) | Title render thread about 6 ms of work (measured, run cy-chg6, 26 Nov 2026); render thread ran 7 ms (measured, run tu-off1, 28 Nov 2026). About 48,000 recording calls per frame at about 7.3 us, 353 ms CPU summed over the recording threads (measured, reverse-engineering run, 27 Nov 2026) | Title commands on the card about 55 ms per frame in diagnostic mode: dispatches 24.8 ms in 2,088, indirect draws 23.2 ms in 4,761, mesh 4.2 ms, plain draws about 1.5 ms (measured, run with `VICTORY_GPU_TIMING=1`, 25 Nov 2026; game about 2.5x slower in that mode) | Title render thread about 48 % of its frame in `WaitForSingleObject` on its recording threads (measured, 27 Nov 2026) | Not measured | 48,000 calls per frame (measured, 27 Nov 2026) |
| Pipeline lookup and make | Not measured | Not measured | 3,091 cache hits, 0 misses, 0 host pipelines compiled (measured, warm start, 28 Nov 2026); drops 1,000-3,400 draws per frame in streaming phase, about 260-270 stable (measured, run tu-use2, 28 Nov 2026) | Not measured | Not measured |
| Heap pass and descriptors | Per-frame heap pass 96-240 ms in streaming phase, 39-47 ms when stable (measured, run tu-use2, 28 Nov 2026); heap sync not separately measured | Not measured | Not measured | Not measured | Once per frame by design (`draw.rs:2436`) |
| Submit-thread steps | Submit thread about 127 ms working per frame (user 88, kernel 19) (measured, run cy-chg6, 26 Nov 2026); 125.0 ms at work (user 88.8, kernel 13.8), 30 submissions per frame (measured, run tu-off1, 28 Nov 2026); list steps 32.5 ms, refreshes 19.3 ms, write-watch plus looking under flights 15.1 ms, `card_before` 6.3 ms (measured, run cy-chg6) | Not measured | Waiting for the card 6 ms (measured, run cy-chg6); 13.2 ms (measured, run tu-off1); 18.8-21.3 ms (measured, runs st-off1/st-off2, 28 Nov 2026); preparing 79.1 ms (run tu-off1), 66.0-69.2 ms (runs st-off1/st-off2) | Copies about 39 ms for 119 MB per frame (cy-chg6); 25.7-29.5 ms for 96-97 MB (st-off1/2); textures 6.1-7.2 ms (st-off1/2) | Copies come from four regions: a 1,791 MB pool 34 MB per frame, an arena 22.4 MB, the 32-bit heap 18.6 MB, a 20 MB buffer only the card writes that is uploaded and fetched whole (measured, reverse-engineering run, 27 Nov 2026) |
| Card execution | Not applicable | Card about 72 % busy: title lists about 65 ms plus the layer's own hash/compare passes about 35 ms, about 32 ms idle waiting for the submit thread (measured, run cy-chg6); card 76-78 % busy (measured, runs st-off1/st-off2) | Idle share depends on the submit thread (measured, cy-chg6) | Not measured | Own hash/compare passes about 35 ms per frame (measured, cy-chg6) |
| Copy-back and landing | Copy-back about 64 ms for 61 MB per frame on the relay thread (measured, run cy-chg6); 53.8-54.7 ms (measured, runs st-off1/st-off2) | Fetches on direct queue; not separately measured | Relay runs in parallel with the submit thread (code); weight on frame not measured | 61 MB per frame (cy-chg6) | About 613 guard faults per frame, about 394 in the 32-bit heap (measured, 27 Nov 2026) |
| Memory remap / streaming | Not measured per call | Not measured | Not measured | Streaming phase: copies 53-90 ms for 130-199 MB, textures 16-50 ms, frame 200-370 ms (measured, run tu-use2, 28 Nov 2026) | Not measured |
| Present | Render thread about 97 ms blocked in Present, typical frame 139 ms (measured, run cy-chg6); 93.1 ms in the present call: lines and settling 90.8, copy and show 2.3 (measured, run tu-off1); frame 124.1-128.5 ms (measured, runs st-off1/st-off2) | Not measured | Time on `RELEASING` vs `settle_for_present` vs DXGI not separated | Not measured | Not measured |
| Whole machine | CPU 45-75 % (measured, run cy-chg6) | - | - | - | - |

## 14. The five most important areas to profile next

These are profiling targets with open questions. No change is proposed.

1. **What the render thread waits on inside the present call.**
   - Question: of the 90.8 ms "lines and settling", how much is waiting on the `RELEASING` mutex while the submit thread drains, how much is `settle_for_present` / `relay_wait`, and how much is DXGI?
   - Why: measured, run tu-off1 (28 Nov 2026): 93.1 ms in the present call, of which lines and settling 90.8 ms; run cy-chg6: about 97 ms blocked in Present. The code puts `release_held_now`, `release_held(true)` and two `settle_for_present` inside that interval (`queue.rs:1646`, `:1676-1678`), and `PresentLineUs` does not split them.
   - Tool: WPA CPU precise with wait analysis (`CSwitch`/ready thread) on the render thread; GPUView for the present and queue packets; PresentMon for present-to-present intervals; built-in framelog "usual frame" fields as the cross-check.

2. **The submit thread's serial work per frame.**
   - Question: how is the 125-127 ms of work distributed between `run_deferred` steps, write-watch asking, `copy_mapped`, `descriptor::sync_heaps`, `card_before` and lock waits, and which Win32 calls (`GetWriteWatch`, `VirtualQuery`, `VirtualProtect`, `ReadProcessMemory`) account for the 19 ms kernel time?
   - Why: measured, run cy-chg6: submit thread 127 ms working (user 88, kernel 19); list steps 32.5 ms, refreshes 19.3, write-watch plus looking under flights 15.1, `card_before` 6.3; the structural fact is that all of it runs serially under the submission lock (`host.rs:5034`, `:7879`).
   - Tool: WPA CPU sampled (call stacks by thread `victory-submit`, split user/kernel); the built-in `PREP_PARTS` buckets and `copystat` lines (diagnostics build) as the in-process cross-check.

3. **Card busy time split between the title's commands and the layer's own passes, and the idle gap.**
   - Question: which of the layer's own lists (SYNC/hash, CHECK/compare, present copy, fetch) take the roughly 35 ms, and why is the card idle about 32 ms waiting for the submit thread?
   - Why: measured, run cy-chg6: card about 72 % busy (title 65 ms, layer 35 ms, idle 32 ms); measured, `VICTORY_GPU_TIMING=1` run (25 Nov 2026): title commands sum to about 55 ms in a slower diagnostic mode, no pass above 3 ms. The two measurements are in different modes and are not directly comparable.
   - Tool: GPUView (queue packet timeline, gaps between sends); PIX or Nsight GPU capture for per-pass time of the layer's own lists; built-in cardmeter "card by own clock" fields.

4. **The copy-back path on the relay thread.**
   - Question: where do the 54-64 ms per frame go (fence wait, card fetch, `relay_compare`, merge, write to title memory), and how many pages are re-detected by the next refresh after the write?
   - Why: measured, run cy-chg6: about 64 ms for 61 MB per frame; runs st-off1/st-off2: 53.8-54.7 ms. The code comment at `shadow.rs:4824-4850` says writes by landing set the write-watch bit (default path), which was the reason for `OWN_ECHO`/`ALIAS_BACK`. Whether this is the case in the scripts' set and by how much is not measured.
   - Tool: WPA CPU precise/sampled on `victory-relay`; the `watch::sync_line` and `own::line` counters; VMMap/RAMMap for the memory side.

5. **The streaming phase: heap pass, dropped draws and remapping.**
   - Question: why does the frame grow to 200-370 ms in 55-116 s after launch, how much of that is the heap pass, texture upload, remaps (`XMemMapPhysicalPages` under the `physical()` mutex) and the draws dropped for lack of a host pipeline?
   - Why: measured, run tu-use2 (28 Nov 2026): frame 200-370 ms, copies 53-90 ms for 130-199 MB, textures 16-50 ms, heap pass 96-240 ms, 1,000-3,400 draws per frame dropped without a host pipeline. The structure: remap holds a mutex and a write guard that excludes readers (`xmem.rs:825-831`, `watch.rs:2754`).
   - Tool: WPA CPU sampled and precise on title threads and submit thread; VMMap/RAMMap for page and commit state; Startup-Timeline and Frame-Stats scripts of `tools/profiling`; built-in framelog "remapping" and heap-pass lines.

## 15. Not verified and open questions

Merged from the three notes; none of these appears as fact in the sections above.

| Item | Source note |
|---|---|
| Runtime count of title recording threads (comments say five and six); which title thread calls which method (only the render thread is identified, through `present`) | A, C |
| Bodies of `copy_texture_region`, `resolve`, `clear_dsv` | A |
| Caller and frequency of `descriptor::sync_heaps` as a once-per-frame event (it is called once per submission, `host.rs:7921`; frame frequency depends on submissions per frame, 30 in run tu-off1) | A |
| Everything the notes describe about `Step`s and the prelude at submission, beyond what note B/C read | A |
| "~" line numbers are approximate | A |
| Exact `dstorage::workers()` count | B |
| `guard_at`/`protect_here` internals (guard re-arming sequence after a copy) | B |
| `descriptor::host` TextureQueue ordering | B |
| `resource::room()` | B |
| Non-relay `card_back` path (`host.rs:7438`) | B |
| Resolved after the audit: the measurement runs set `VICTORY_QUEUE2=1` (fetches on the copy queue, uploads not; confirmed by the run logs' line "copy queues on the card beside the direct queue (VICTORY_QUEUE2=1) fetches=true uploads=false"). The switch list comes from the project's measurement scripts, which are outside this repository | B, checked against logs |
| The arena table (i0..i8) mapping to code; `address_range` distinguishes only the 32-bit heap and the above-4 GiB arenas | B |
| Whether the title ever reads shader-written memory without a fence (no hook found) | B |
| Actual measured weight of the `RELEASING` wait in present and of DXGI blocking in `Present` | C |
| Back buffer size of the real run (a comment says 1080p first plane, 3840x2160 interface); the 33.333 ms interval is title-supplied | C |
| Threads in `victory-hle` and `victory-loader` and the unnamed `victory-gpu` spawns were listed by name only | C |
| Whether a frame-end hook exists for texture-queue servicing and trims beyond the lazy `frame::current()` consumers | C |
| Test-only status of the `inplace.rs`/`tiles.rs` fences; card work allocator resets at `host.rs:6526`, `:6719`, `:7032`, `:7135`, `:7504`, `:9183` only skimmed | C |
| That no other host-list reset site races with `recycle` | C |
| Effect of write-watch re-detection after landing (chain B step 6) in the scripts' set | B (inferred) |
