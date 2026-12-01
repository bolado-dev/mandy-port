<#
.SYNOPSIS
  One memory snapshot: system and Mandy counters to JSON, plus optional VMMap and
  RAMMap snapshot files.
.DESCRIPTION
  Counters need no elevation and are read from the language-independent WMI classes
  (performance counter paths are localised on non-English Windows). -VMMap saves a
  .mmp of the Mandy process (same-user process: no elevation). -RAMMap saves a .rmp of
  physical memory and needs an elevated shell.

  Both Sysinternals tools show their licence dialog the first time they run for a user.
  Read and accept it once by launching them by hand; -AcceptEula passes the tools'
  own "-accepteula" switch if you have decided to accept from the command line.

  Take the same three snapshots every time: before (Mandy not running), loaded (world
  visible, about 90 s) and play (after 5 minutes).
.EXAMPLE
  .\Mem-Snapshot.ps1 -Tag before
.EXAMPLE
  .\Mem-Snapshot.ps1 -Tag play -VMMap -RAMMap
.EXAMPLE
  .\Mem-Snapshot.ps1 -Compare ..\captures\A\memory.json, ..\captures\B\memory.json
#>
param(
    [string]$Tag = 'snap',
    [switch]$VMMap,
    [switch]$RAMMap,
    [switch]$AcceptEula,
    [string[]]$Compare = @()
)
. "$PSScriptRoot\_common.ps1"

function Show-Compare([string[]]$files) {
    $a = Get-Content $files[0] -Raw | ConvertFrom-Json
    $b = Get-Content $files[1] -Raw | ConvertFrom-Json
    "{0,-34} {1,12} {2,12} {3,12}" -f 'MB', 'first', 'second', 'change'
    foreach ($group in 'system', 'mandy', 'gpu') {
        if (-not $a.$group -or -not $b.$group) { continue }
        foreach ($p in $a.$group.PSObject.Properties) {
            $x = $p.Value; $y = $b.$group.($p.Name)
            if ($x -is [ValueType] -and $y -is [ValueType]) {
                "{0,-34} {1,12:N0} {2,12:N0} {3,12:+#,0;-#,0;0}" -f "$group.$($p.Name)", $x, $y, ($y - $x)
            }
        }
    }
}
if ($Compare.Count -eq 2) { Show-Compare $Compare; return }

if ($RAMMap -and (Invoke-ElevatedIfNeeded $PSCommandPath $PSBoundParameters)) { return }

$dir = New-CaptureDir 'memory' $Tag
$mb = { param($v) [Math]::Round([double]$v / 1MB) }

$os = Get-CimInstance Win32_PerfFormattedData_PerfOS_Memory
$snap = [ordered]@{
    tag = $Tag
    system = [ordered]@{
        available_mb = [double]$os.AvailableMBytes
        committed_mb = & $mb $os.CommittedBytes
        commit_limit_mb = & $mb $os.CommitLimit
        standby_mb = & $mb ([double]$os.StandbyCacheNormalPriorityBytes + [double]$os.StandbyCacheReserveBytes + [double]$os.StandbyCacheCoreBytes)
        modified_mb = & $mb $os.ModifiedPageListBytes
        free_and_zero_mb = & $mb $os.FreeAndZeroPageListBytes
        file_cache_mb = & $mb $os.CacheBytes
        pool_nonpaged_mb = & $mb $os.PoolNonpagedBytes
        pool_paged_mb = & $mb $os.PoolPagedBytes
        page_reads_per_s = [double]$os.PageReadsPersec
        pages_input_per_s = [double]$os.PagesInputPersec
        page_writes_per_s = [double]$os.PageWritesPersec
        page_faults_per_s = [double]$os.PageFaultsPersec
    }
}
$proc = Get-MandyProcess
if ($proc) {
    $id = $proc.ProcessId
    $pf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$id"
    $snap.mandy = [ordered]@{
        pid = [int]$id
        private_mb = & $mb $pf.PrivateBytes
        working_set_mb = & $mb $pf.WorkingSet
        working_set_private_mb = & $mb $pf.WorkingSetPrivate
        virtual_mb = & $mb $pf.VirtualBytes
        page_file_mb = & $mb $pf.PageFileBytes
        page_faults_per_s = [double]$pf.PageFaultsPersec
        threads = [int]$pf.ThreadCount
        handles = [int]$pf.HandleCount
    }
    $gm = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -like "pid_$($id)_*" })
    if ($gm.Count -gt 0) {
        $ded = 0.0; $sh = 0.0; foreach ($g in $gm) { $ded += [double]$g.DedicatedUsage; $sh += [double]$g.SharedUsage }
        $snap.gpu = [ordered]@{ mandy_dedicated_mb = & $mb $ded; mandy_shared_mb = & $mb $sh }
    }
} else { Write-Warning 'victory.exe is not running: system counters only.' }
$ad = @(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUAdapterMemory -ErrorAction SilentlyContinue |
    Sort-Object DedicatedUsage -Descending | Select-Object -First 1)
if ($ad.Count -gt 0) {
    if (-not $snap.gpu) { $snap.gpu = [ordered]@{} }
    $snap.gpu.adapter_dedicated_mb = & $mb $ad[0].DedicatedUsage
    $snap.gpu.adapter_shared_mb = & $mb $ad[0].SharedUsage
}

$out = Join-Path $dir 'memory.json'
[IO.File]::WriteAllText($out, ($snap | ConvertTo-Json -Depth 4), (New-Object Text.UTF8Encoding($false)))
$snap.system.GetEnumerator() | ForEach-Object { "system.{0,-22} {1,10:N0}" -f $_.Key, $_.Value }
if ($snap.mandy) { $snap.mandy.GetEnumerator() | ForEach-Object { "mandy.{0,-23} {1,10:N0}" -f $_.Key, $_.Value } }
if ($snap.gpu) { $snap.gpu.GetEnumerator() | ForEach-Object { "gpu.{0,-25} {1,10:N0}" -f $_.Key, $_.Value } }
"-> $out"

$eula = if ($AcceptEula) { @('-accepteula') } else { @() }
if ($VMMap) {
    if (-not $proc) { Write-Warning 'VMMap skipped: no Mandy process.' }
    else {
        $exe = Join-Path $ProfilingRoot 'VMMap\vmmap64.exe'
        $mmp = Join-Path $dir 'mandy.mmp'
        # vmmap -p <pid> <file>: snapshots the process and exits. A 20 GB process takes 10-40 s.
        $p = Start-Process $exe -ArgumentList ($eula + @('-p', $proc.ProcessId, "`"$mmp`"")) -PassThru -Wait
        if (Test-Path $mmp) { "-> $mmp   (open: vmmap64.exe -o `"$mmp`")" } else { Write-Warning "VMMap wrote nothing (exit $($p.ExitCode))" }
    }
}
if ($RAMMap) {
    $exe = Join-Path $ProfilingRoot 'RAMMap\RAMMap64.exe'
    $rmp = Join-Path $dir 'system.rmp'
    # RAMMap <file.rmp>: scans physical memory, saves and exits. 32 GB takes 20-60 s.
    $p = Start-Process $exe -ArgumentList ($eula + @("`"$rmp`"")) -PassThru -Wait
    if (Test-Path $rmp) { "-> $rmp   (open: RAMMap64.exe -o `"$rmp`")" } else { Write-Warning "RAMMap wrote nothing (exit $($p.ExitCode))" }
}
