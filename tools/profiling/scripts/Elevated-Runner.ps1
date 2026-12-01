<#
.SYNOPSIS
  Runs the toolkit's elevated captures on request, from a window the machine's owner
  opened as administrator and can close at any time.
.DESCRIPTION
  Start it once in an elevated PowerShell:

      & '<repo>\tools\profiling\scripts\Elevated-Runner.ps1'

  It watches captures\requests\ for files named <id>.req, each one line of JSON, runs
  the request if it is one of the fixed actions below, writes what it printed to
  <id>.out and then creates <id>.done. Anything else is refused and logged. Nothing
  but these actions ever runs with the elevation; closing the window stops it.

  Actions (fields besides "action" in brackets):
    wpr          [set: cpu|sync|memory|resident|io|general, seconds 1-600, tag]
    wpr-begin    [set]            wpr-end [tag]          wpr-cancel
    gpuview      [seconds 1-120, level: min|light|normal|verbose, tag]
    presentmon   [seconds 1-600, tag]
    rammap       [tag]            (Mem-Snapshot -RAMMap -VMMap)
    aftermath    [args: words of letters, digits, - = _ . only] runs NVIDIA's
                 nv-aftermath-control.exe (GPU crash dumps; part of Nsight Graphics)
#>
param([int]$PollSeconds = 2)
. "$PSScriptRoot\_common.ps1"
if (-not (Test-Admin)) { throw 'Start this in a PowerShell opened as administrator.' }

# A click in a console window starts a selection that freezes the next write to it, and
# with it this loop (seen on its first day). Quick edit is turned off for this window.
try {
    Add-Type -Namespace Runner -Name Console -MemberDefinition @'
[DllImport("kernel32.dll")] public static extern System.IntPtr GetStdHandle(int n);
[DllImport("kernel32.dll")] public static extern bool GetConsoleMode(System.IntPtr h, out uint m);
[DllImport("kernel32.dll")] public static extern bool SetConsoleMode(System.IntPtr h, uint m);
'@
    $h = [Runner.Console]::GetStdHandle(-10); $mode = 0
    if ([Runner.Console]::GetConsoleMode($h, [ref]$mode)) { [void][Runner.Console]::SetConsoleMode($h, ($mode -band (-bnot 0x40)) -bor 0x80) }
} catch { }

$requests = Join-Path (Join-Path $ProfilingRoot 'captures') 'requests'
New-Item -ItemType Directory -Force $requests | Out-Null
$log = Join-Path $requests 'runner.log'
$aftermath = Get-ChildItem "$env:ProgramFiles\NVIDIA Corporation\Nsight Graphics *\host\windows-desktop-nomad-x64\nv-aftermath-control.exe" -ErrorAction SilentlyContinue |
    Sort-Object FullName | Select-Object -Last 1

function Write-RunnerLog([string]$text) {
    $line = '{0} {1}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $text
    Add-Content $log $line
    Write-Host $line
}
function Get-Tag($r) { $t = [string]$r.tag; if ($t -match '^[A-Za-z0-9-]{0,24}$') { $t } else { throw "bad tag" } }
function Get-Seconds($r, [int]$max) { $s = [int]$r.seconds; if ($s -lt 1 -or $s -gt $max) { throw "seconds must be 1-$max" }; $s }

function Invoke-Request($r) {
    switch ([string]$r.action) {
        'wpr' {
            $set = [string]$r.set
            if ($set -notin 'cpu', 'sync', 'memory', 'resident', 'io', 'general') { throw "bad set" }
            & "$PSScriptRoot\Capture-Wpr.ps1" -Set $set -Seconds (Get-Seconds $r 600) -Tag (Get-Tag $r)
        }
        'wpr-begin' {
            $set = [string]$r.set
            if ($set -notin 'cpu', 'sync', 'memory', 'resident', 'io', 'general') { throw "bad set" }
            & "$PSScriptRoot\Capture-Wpr.ps1" -Set $set -Begin
        }
        'wpr-end' { & "$PSScriptRoot\Capture-Wpr.ps1" -End -Tag (Get-Tag $r) }
        'wpr-cancel' { & "$PSScriptRoot\Capture-Wpr.ps1" -Cancel }
        'gpuview' {
            $level = [string]$r.level; if (-not $level) { $level = 'light' }
            if ($level -notin 'min', 'light', 'normal', 'verbose') { throw "bad level" }
            & "$PSScriptRoot\Capture-GpuView.ps1" -Seconds (Get-Seconds $r 120) -Level $level -Tag (Get-Tag $r)
        }
        'presentmon' { & "$PSScriptRoot\Capture-PresentMon.ps1" -Seconds (Get-Seconds $r 600) -Tag (Get-Tag $r) }
        'rammap' { & "$PSScriptRoot\Mem-Snapshot.ps1" -Tag (Get-Tag $r) -RAMMap -VMMap -AcceptEula }
        'aftermath' {
            if (-not $aftermath) { throw 'nv-aftermath-control.exe not found (Nsight Graphics)' }
            $words = @($r.args | ForEach-Object { [string]$_ })
            foreach ($w in $words) { if ($w -notmatch '^[A-Za-z0-9=_.\-]{1,64}$') { throw "bad argument: $w" } }
            & $aftermath.FullName @words 2>&1
        }
        default { throw "unknown action '$($r.action)'" }
    }
}

Write-RunnerLog "runner started (pid $PID); requests in $requests"
$beat = Get-Date
while ($true) {
  try {
    if (((Get-Date) - $beat).TotalMinutes -ge 10) { Write-RunnerLog 'still here'; $beat = Get-Date }
    foreach ($f in @(Get-ChildItem $requests -Filter '*.req' | Sort-Object CreationTime)) {
        $id = $f.BaseName
        $out = Join-Path $requests "$id.out"
        try {
            $r = Get-Content $f.FullName -Raw | ConvertFrom-Json
            Write-RunnerLog "$id : $($r.action)"
            $text = Invoke-Request $r 2>&1 | Out-String -Width 220
            [IO.File]::WriteAllText($out, $text)
        } catch {
            Write-RunnerLog "$id : refused or failed: $_"
            [IO.File]::WriteAllText($out, "refused or failed: $_")
        }
        Remove-Item $f.FullName -Force
        New-Item -ItemType File (Join-Path $requests "$id.done") -Force | Out-Null
    }
  } catch {
    Write-RunnerLog "loop error (the runner goes on): $_"
  }
  Start-Sleep $PollSeconds
}
