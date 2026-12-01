# captures

Raw output of the capture scripts, one folder per capture:
`<yyyyMMdd-HHmmss>-<kind>-<tag>\` with the trace or snapshot and a `capture.json`
(what was running, which `VICTORY_*` switches).

Everything here except this file is ignored by git. Traces are large (a 20 s WPR CPU
trace is 300-800 MB; GPUView 1-3 GB) and GPU captures contain game content: keep them
local and delete them once the conclusion is written down.
