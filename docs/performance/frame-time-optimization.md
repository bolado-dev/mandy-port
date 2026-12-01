# Frame-time optimisation log

Target: 80 ms per frame, stable, in the reference scene (the prologue's cell, Series S
profile, RTX 4060 8 GB, Ryzen 7 5800X). Companion to
[frame-pipeline.md](frame-pipeline.md) (how a frame runs) and
`tools/profiling/BENCHMARK_PROTOCOL.md` (how to measure).

## Method used here

- Runs of 310 s through the project's measurement script, caches warm, no capture, no
  camera turns, nothing else running, one game at a time.
- The number compared is the **median of the 5-second frame lines from 230 s to
  310 s** (the stable scene). The first run of every batch is a warm-up and is
  discarded: across today's batches the first run was the slow one (147-150 ms against
  123-128 ms for the same build) and page reads were not the cause (median 0-7 a second).
- Variants are alternated within a batch. A device removal ends a run without a
  stable window; it is reported and the run is not counted.
- Profilers used: the layer's own sampler (`VICTORY_PROFILE=1`: per-thread stacks and
  waits, in ms per frame), its frame lines (`usual frame`, `a submission's preparing
  by part`, `the card's clock`), `VICTORY_GPU_TIMING=1` for the card by command, and
  `VICTORY_SUBMIT_STATS=1` (branch `local/fx-par`) for the submission steps. No
  elevated tool: the owner was away.

## Baseline (28 Nov 2026, `a1fbf37e`, the measurement scripts' switch set)

Stable-window median over the clean baseline runs of the day: **123-128 ms**
(st-off1 128.5, st-off2 124.1, bk-base2 128.5, pr-base2 125.4, rf-base2 127.0,
rf-warm 123.2).

### Where the frame goes (run pr-base2, frame 125 ms; `usual frame` of bk-base2, 120 ms)

| Thread | Per frame |
|---|---|
| Title render thread | 3 ms of work; 90.8 ms inside the present call waiting for the submit thread to drain |
| Submit thread (`victory-submit`) | at work 110.7 ms (user 74.2, kernel 10.2); 29 submissions; idle about 9-12 ms waiting for work |
| Title recording threads (5) | about 57 ms on a processor each (43 %); 59.7 ms summed waiting for the layer's `HostHeap::mirror` lock |
| Copy-back thread (`victory-relay`) | 53 ms landing 53 MB; 51 ms waiting for the card |
| Card | idle 26.8 ms (22.4 of it behind the submit thread); title's lists 58.0 ms in 207; layer's send-and-hash lists 22.9 ms in 16; layer's compare lists 10.9 ms in 15 |

The submit thread, by exclusive part (ms per frame, `a submission's preparing by
part` and `before a submission counted as started`):

| Part | ms |
|---|---|
| Syncing descriptor heaps (`descriptor::sync_heaps`): 199 changed heap pages, 205,483 records looked at, 11,361 mirrored | 23.3 |
| Refreshes (`Batch::flush`): journal's answer 11.3, copying 7.3, unwatched copies copied whole 1.8-2.0 | 21.3 |
| Lists' steps (`run_deferred`): textures 7-10, a copy's refresh before shaders write it 4.8-5.6 (5,334 a frame), title copies 1.9-3.4 | 21.0 |
| Write-watch asking and the look for title bytes under flights | 19.8 |
| Card copies' send and hash lists (`card_before`) | 9.4 |
| Settles before a submission starts | 7.8 |
| Snapshots and the wait for card results | 3.7 |
| Handing lists to the card | 1.4 |

Card by command (`VICTORY_GPU_TIMING=1`, run pf-gpu, diagnostic mode): the title's
commands sum to 59.5-59.9 ms a frame: dispatches 26.2 ms in 3,055, indirect draws
25.8 ms in 4,624, mesh 3.8 ms, alias copies 1.6 ms, draws 1.5 ms; the largest single
pass 2.9 ms.

### Critical path

The title can only start its next frame when the submit thread has drained the
current one (the render thread waits in present for it), and the submit thread is at
work about 90 % of the frame: **the submit thread's serial work sets the frame**. The
card is the second constraint: about 92 ms of work per frame (58 title + 34 layer)
with 27 ms idle, so anything under about 95 ms also needs less card work.

For 80 ms both must hold: the submit thread at or under about 75 ms of work and waits
per frame (from 110), and the card at or under about 78 ms (from 92): the title's own
lists are 58-60 ms of that.

## Experiments

| ID | Change | Runs (stable median, ms) | Result |
|---|---|---|---|
| F1 | `VICTORY_STEP_INDEX=1`, `CARD_SYNC_BATCH=1`, `JOIN_COPIES=1`, `CARD_REHASH_RUNS=1` together | bk-base2 128.5; bk-blk1 128.2; bk-blk2 lost the device | No gain. The card went from 77 % to 61 % busy with the frame unchanged: evidence that the card was not the limit at 128 ms. Not adopted |
| F2 | Submission work on helper threads (`local/fx-par`: `VICTORY_PAR_SYNC`, `PAR_FLUSH`, `PAR_COPY`, `PAR_FILL` = 1) | pr-base2 125.4; pr-par1 132.9, pr-par2 136.0 | Worse (copies 37 ms against 26 for the same bytes). Not adopted; branch left unmerged |
| F3 | `VICTORY_RECORD_FAST=1` (existing lock-free path for `HostHeap::mirror` on unchanged records) | rf-base2 127.0, rf-warm 123.2; rf-fast1 117.6, rf-fast2 119.1; again hd-warm 119.1, hd-rf1 118.0, hd-rf2 118.7 | **About -7 ms**, five runs within 1.5 ms. The card goes to 79-84 % busy. Adopted as the new base |
| F4 | F3 + `VICTORY_HEAP_SYNC_DRAWS=1` (new records of draws' tables left to the draws; buffer and placed-texture records wait for a draw) | hd-rf1 118.0, hd-rf2 118.7; hd-draws1 107.7; hd-draws2 lost the device | **107.7 ms in the one complete run** (heap pass 15 ms against 43; card 87 % busy). To be repeated and its image checked before adopting |
| F4b | F4 repeated | xa-warm 109.0, xa-base2 109.1 (xa-base1 lost the device) | Confirmed: 107.7-109.1 ms in three runs. Image checked at 250 s (run df-def1). Adopted |
| F5 | Large blocks of `XMemAllocDefault` on write-watched pages (code change, `VICTORY_XALLOC_WATCH_KB=1024`) | xa-watch1 111.4, xa-watch2 111.6 against 109.0-109.1 | No effect: no block of that size comes through that allocator (the switch's line never printed; bytes copied unchanged). Reverted |
| F6 | The scripts' switch set, `RECORD_FAST` and `HEAP_SYNC_DRAWS` moved into `DEFAULT_ENV`; runs with **nothing** set in the environment | dg-def1 102.8, dg-def2 105.4; later lt-warm 100.7, lt-base1 102.1, lt-base2 103.5 | **100.7-105.4 ms.** Lower than F4b because the scripts had been setting `VICTORY_CARD_HASH64=0` and `VICTORY_QUICK_FIND=0`: with the code's own defaults the layer's lists on the card take 6.5 + 3.5 ms a frame instead of 22.6 + 11.1. Commit `3689d8fb` |
| F7 | `VICTORY_ASK_BURST=1` | lr-burst1 125.5 | Worse. Not adopted |
| F8 | `VICTORY_LIGHT_REFRESH=1` (a refresh whose range the journal already knows unwritten asks nothing and copies nothing) | lt-light1 98.3, lt-light2 95.4, lt-light3 96.0 against lt-base1 102.1, lt-base2 103.5 (alternated); earlier lr-light1 97.4 | **About -6 ms**: 95.4-98.3 ms. Bytes copied to the card 100 -> 74 MB a frame, preparing 73 -> 62 ms. Staleness check pending before adopting |

Device removals today: st-off3, bk-blk2, rf-base1, hd-draws2 (4 of about 35 runs), in
every variant including the baseline, 71-160 s after launch, each preceded by a driver
error 10-15 s earlier and a list that had been on the card about 15 s: a card hang at a
scene change of the cinematic, not caused by the changes above. It is the main
obstacle to "stable" and is open.

### State after F6 (run dg-def2, frame 105 ms)

| Thread | Per frame |
|---|---|
| Title render thread | 3 ms of work; 68.1 ms in present waiting for the drain |
| Submit thread | at work 99.9 ms (user 64.7, kernel 13.8); preparing 74.3; waiting for the card 14.6 |
| Card | idle 31.5 ms (28.1 behind the submit thread); title's lists 58.5 ms; layer's send-and-hash 6.5 ms, compare 3.5 ms |

The submit thread by part: lists' steps 27.9, refreshes 22.0, write-watch asking and
the look under flights 17.0, settles before starting 8.3, card_before 7.5, syncing
heaps 7.2, snapshots 3.6, handing over 1.5. In the sampler's profile of the same
configuration (profile-28nov-b): `Shadow::update` 31.5 ms with what it calls,
`Batch::flush` 26.9, `watch::writes_as` 21.4 (the kernel's `GetWriteWatch` only 3.9 of
it: the rest is the journal, a `BTreeMap` of every page ever written that each asking
walks and copies out), `copy_mapped` 14.0 (`victory_fastcopy_at` 12.6 for about
100 MB), `stale_under_flights` 8.0, `card_before` 7.4, BLAKE3 5.1.

At this point the card has room (idle a quarter of the frame) and the submit thread is
the only limit again.

### Run-to-run spread

A machine sampler beside batch lt-* (CPU performance %, load, page reads, other
processes every 5 s) showed nothing unusual in six clean runs (CPU at 99 % of nominal
frequency, 36-42 % total load, page reads under 65 a second). Slow runs (the first of a
batch; lr-base2 at 120 ms with every CPU phase 15-20 % longer) are still unexplained:
no sampler was running for them.

## 28 Nov, afternoon

| ID | Change | Runs (stable median, ms) | Result |
|---|---|---|---|
| F8b | Staleness check of `VICTORY_LIGHT_REFRESH=1` (`VICTORY_REFRESH_CHECK=1`, run lc-check) | - | 70 "stale after its refresh three times in a row" warnings. Not adopted until a run without it shows how many of those are the check's own noise |
| F9 | Shader write marks (`local/fx-m2`, `VICTORY_WRITE_MARKS`) | observe: 0 pieces changed but not marked; m2-off2 113.8, m2-on2 111.8 | Exact, but the card was not the limit: no frame gain. Left on its branch |
| F10 | The journal's page map as a chunked table instead of a `BTreeMap` (watch.rs) | np-base2 107.1; np-new2 108.4 | No frame gain (the sampler's 6-8 ms of `BTreeMap` time did not show in the frame). Reverted |
| F11 | Pool of list upload buffers by size class (`VICTORY_UPLOAD_POOL=1`) | np-pool1 106.8 | No gain in the stable scene (64 uploads in it) nor while loading. Reverted |
| F12 | Shader loop limit 2^16 instead of 2^20 (`VICTORY_SHADER_LOOP_LIMIT`, cache cache-ll) | 11 runs: 2 device losses | No change to the loss rate. Not adopted |

**Measurement trap found:** the panel's live view (ffmpeg capture and encoding, decoding in
the browser) used more than one core and slowed the game by 25-30 ms a frame (batch pm-*:
130-160 ms for every variant, CPU 66-74 % against 36-48 %). The panel now pauses its live
view while `exp.ps1` runs (file `work\panel\stream-paused`).

**Device losses:** 12 in about 75 runs today (1 in 6), all 2-3.5 minutes after launch in
the cinematic, in every configuration. Caught once with DRED (run dred6): removal
0x887A0006, device state *hung*, no page fault; the hung list had stopped at command 253 of
1,226, an ExecuteIndirect between commands 194 and 638 of a G-buffer pass of mesh
pipelines (the nearest described command: mesh 6b57e37fe499c6e7 / pixel 573d1857e903fab5,
also bound in the loss of np-pool2). The pipelines differ between losses; vertex
ed734c953c0eac78 is bound in 5 of 12. Not solved.

**Graphics:** the 400-2,800 draws a frame dropped "without a host pipeline" are the title's
ray-tracing structure builder, which is off: no missing geometry. Two compute programs are
refused (02384a60fda6f2d0, 2da4beb386509b77: the glass resolve).
