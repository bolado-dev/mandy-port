# Reference

Official documentation for the tools in this toolkit, and the few terms that are easy
to misread. Nothing is copied here: follow the links.

## Documentation

| Tool | Link |
|---|---|
| Windows Performance Toolkit (WPR, WPA, xperf) | <https://learn.microsoft.com/windows-hardware/test/wpt/> |
| WPR command line | <https://learn.microsoft.com/windows-hardware/test/wpt/wpr-command-line-options> |
| WPA: CPU analysis | <https://learn.microsoft.com/windows-hardware/test/wpt/cpu-analysis> |
| Windows ADK download | <https://learn.microsoft.com/windows-hardware/get-started/adk-install> |
| GPUView | <https://learn.microsoft.com/windows-hardware/drivers/display/using-gpuview> |
| PIX on Windows | <https://devblogs.microsoft.com/pix/documentation/> |
| NVIDIA Nsight Graphics | <https://developer.nvidia.com/nsight-graphics> |
| NVIDIA Nsight Systems | <https://developer.nvidia.com/nsight-systems> |
| RAMMap | <https://learn.microsoft.com/sysinternals/downloads/rammap> |
| VMMap | <https://learn.microsoft.com/sysinternals/downloads/vmmap> |
| Process Explorer | <https://learn.microsoft.com/sysinternals/downloads/process-explorer> |
| Sysinternals licence terms | <https://learn.microsoft.com/sysinternals/license-terms> |
| PresentMon | <https://github.com/GameTechDev/PresentMon> |
| PresentMon console CSV columns | <https://github.com/GameTechDev/PresentMon/blob/main/README-ConsoleApplication.md> |

## Terms

- **Private bytes / commit**: memory the process has promised to back with RAM or
  pagefile. Counts against the system commit limit whether or not it is in RAM.
- **Working set**: the part of the process's address space that is in RAM right now,
  private or shared. Can exceed private bytes when large shared sections are touched.
- **Standby**: RAM holding cached pages that can be reused at once. It is available
  memory, not used memory.
- **Modified**: pages removed from a working set that must be written to disk before
  the RAM can be reused. A large or growing list is the clearest sign of pressure.
- **Hard fault**: a page had to be read from disk. Soft faults (a page found in RAM) are
  cheap and very frequent in Mandy because of its page protection scheme: do not read
  "page faults per second" as paging; read **page reads**.
- **CPU Usage (Sampled) vs (Precise)** in WPA: sampled says where running threads spent
  time (hotspots); precise is built from context switches and says exactly when each
  thread ran, waited and was readied, and by whom (waits).
- **Ready time**: runnable but not running. High ready time is CPU contention, not waiting.
- **GPU busy / GPU wait** (PresentMon): time within the frame's GPU span that the card
  was working / idle for this process. **GPU time** is their sum.
- **Hardware queue / context queue** (GPUView): what the card is executing / what a
  process has submitted and is waiting to be executed.
