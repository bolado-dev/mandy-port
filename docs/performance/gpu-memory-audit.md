# GPU memory, residency and reloads: audit (28 Nov 2026)

Read-only audit of how Mandy manages card memory, cross-checked against the logs of the
day's runs. Detailed notes (outside the repository): `work/research_notes/memory/A-texturas-residencia.md`
(textures, residency) and `B-buferes-asignaciones.md` (buffers, allocations, D3D12).

## Hypotheses checked

| Hypothesis | Verdict | Evidence |
|---|---|---|
| Textures are evicted and reloaded in a loop (thrashing) | **No** | Stable scene (run dg-def2, 68 s): 100 copies let go (21 MB), 15 made again (6 MB). Loading (60-200 s): 13,192 let go, 523 made again (4 %), about 0.5 a frame |
| The memory budget is wrong | No | VRAM flat at 6,471 of 7,143 MB; the LRU needed 1,816 MB and freed 1,817 |
| Resources are re-created every frame | Partly | Texture copies no; list upload buffers yes (14,443 made in 5 min, 129 a second while streaming), but pooling them (F11) changed no frame time |
| Residency APIs are misused | Not used at all | No MakeResident / Evict / SetResidencyPriority / D3D12MA; textures are committed resources; GPU upload heaps unsupported (Resizable BAR off) |

## Where the waste is

1. **Texture refresh hashes what did not change**: 17.9 MB a frame hashed to find 0.4 MB
   changed (2 %), 6.4-7.5 ms a frame, part of it on the submitting thread.
2. **Speculative uploads**: 34 % of the bytes uploaded while loading (6.5 of 19.4 GB) went
   up as "not sampled lately"; 11,548 of 15,899 resident copies were never sampled.
3. **133 tiled textures read zeros** in the stable scene while 672 MB of the budget stay
   unused (graphics: not yet known whether they are sampled).
4. **Windows of title memory**: 834 windows of 4 MiB (3.4 GB of system RAM) back 82 % of the
   card copies; 568 released and remade in 5 minutes.
5. **Write-watch bookkeeping** (B-trees in `watch.rs`): 6-8 ms a frame of the submitting
   thread's samples; replacing the main one (F10) did not move the frame.

## Next

- Texture refresh: skip the hash for texture memory the title has not written since the
  last refresh (write-watch or guards on texture pages), measured on the submitting thread.
- The 133 zero-reading tiled textures: find whether they are sampled (texture-use marks
  say so) and why their tiles are not given memory with room to spare.
- Device losses (see frame-time-optimization.md): the main stability problem.
