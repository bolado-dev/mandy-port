# RAMMap (Microsoft Sysinternals)

Physical memory of the whole machine: who holds each page of RAM and in which state.

- Location: `tools/profiling/RAMMap/RAMMap64.exe` (also `RAMMap.exe` 32-bit launcher, `RAMMap64a.exe` ARM64).
- Version on the reference machine: **1.63**, signed by Microsoft Corporation.
  SHA-256 of `RAMMap64.exe`: `E970913798481432CD590991577089E68510B861DC669DCAB24FEB06AAE0DF52`.
- Official source: <https://learn.microsoft.com/sysinternals/downloads/rammap>
  (file: <https://download.sysinternals.com/files/RAMMap.zip>).
- Not committed: the Sysinternals Software License Terms do not allow redistributing the
  executable. Get it with `..\scripts\Get-Tools.ps1` (official URL, signature checked).
- Needs an elevated shell. Shows its licence dialog on first run.

```powershell
.\RAMMap64.exe                      # interactive
.\RAMMap64.exe C:\path\system.rmp   # scan, save a snapshot, exit
.\RAMMap64.exe -o C:\path\system.rmp  # open a saved snapshot
```

The `-E...` switches empty working sets and standby lists. They change the machine's
state: do not use them before a benchmark run unless the protocol says so for every run.

Use and limits: [../WORKFLOWS.md](../WORKFLOWS.md#workflow-4-memory), [../TOOL_INVENTORY.md](../TOOL_INVENTORY.md).
