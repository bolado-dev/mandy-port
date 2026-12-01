# VMMap (Microsoft Sysinternals)

Virtual address space of one process: every region, its type, how much is committed and
how much of it is in RAM.

- Location: `tools/profiling/VMMap/vmmap64.exe` (also `vmmap.exe` 32-bit launcher, `vmmap64a.exe` ARM64).
- Version on the reference machine: **3.4**, signed by Microsoft Corporation.
  SHA-256 of `vmmap64.exe`: `0B3731C524E6BA716F15087D85EAE7E6225B6B51D4AE2FA6C142FF1523F57046`.
- Official source: <https://learn.microsoft.com/sysinternals/downloads/vmmap>
  (file: <https://download.sysinternals.com/files/VMMap.zip>).
- Not committed: the Sysinternals Software License Terms do not allow redistributing the
  executable. Get it with `..\scripts\Get-Tools.ps1` (official URL, signature checked).
- No elevation needed for a process of the same user started without elevation (Mandy);
  elevation is needed for elevated or other users' processes. Licence dialog on first run.

```powershell
.\vmmap64.exe                               # interactive: pick victory.exe in the dialog
.\vmmap64.exe -p victory.exe                # open on Mandy directly (or -p <pid>)
.\vmmap64.exe -p <pid> C:\path\mandy.mmp    # snapshot to a file and exit
.\vmmap64.exe -o C:\path\mandy.mmp          # open a saved snapshot
```

With two `victory.exe` processes alive (a `translate` or `warm` next to the game) use the
PID: `..\scripts\Mem-Snapshot.ps1 -VMMap` picks the one running the game.

Use and limits: [../WORKFLOWS.md](../WORKFLOWS.md#workflow-4-memory), [../TOOL_INVENTORY.md](../TOOL_INVENTORY.md).
