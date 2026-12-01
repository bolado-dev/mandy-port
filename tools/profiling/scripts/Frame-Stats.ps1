<#
.SYNOPSIS
  Frame-time distribution of a PresentMon CSV (1.x or 2.x column names).
.DESCRIPTION
  Prints frames, duration, mean, median, p90, p95, p99, worst, spread and stutter
  counts, and the medians of the CPU/GPU columns when the CSV has them. Percentiles are
  nearest-rank on the frame-time column. With -Json also writes the numbers to a file;
  with two CSVs (-Csv a -Against b) prints both and the difference.
.EXAMPLE
  .\Frame-Stats.ps1 -Csv ..\captures\20261128-101500-presentmon-cell\frames.csv
.EXAMPLE
  .\Frame-Stats.ps1 -Csv new.csv -Against base.csv
#>
param(
    [Parameter(Mandatory = $true)] [string]$Csv,
    [string]$Against = '',
    [string]$Json = '',
    # Frame-time targets to report the share of frames within.
    [double[]]$Targets = @(100, 80, 60, 45, 33.3)
)

function Get-Column($rows, [string[]]$names) {
    $have = $rows[0].PSObject.Properties.Name
    foreach ($n in $names) { if ($have -contains $n) { return $n } }
    return $null
}
function Get-Numbers($rows, [string]$col) {
    $inv = [Globalization.CultureInfo]::InvariantCulture
    $out = New-Object 'System.Collections.Generic.List[double]'
    foreach ($r in $rows) {
        $d = 0.0
        if ([double]::TryParse([string]$r.$col, [Globalization.NumberStyles]::Float, $inv, [ref]$d)) { $out.Add($d) }
    }
    return , $out
}
function Get-Pct($sorted, [double]$p) {
    if ($sorted.Count -eq 0) { return [double]::NaN }
    $i = [Math]::Ceiling($p / 100.0 * $sorted.Count) - 1
    return $sorted[[Math]::Max(0, [Math]::Min($sorted.Count - 1, [int]$i))]
}
function Get-Median($rows, [string[]]$names) {
    $c = Get-Column $rows $names
    if (-not $c) { return $null }
    $v = Get-Numbers $rows $c
    if ($v.Count -eq 0) { return $null }
    $v.Sort(); return [Math]::Round((Get-Pct $v 50), 2)
}

function Measure-Csv([string]$path) {
    $rows = @(Import-Csv $path)
    if ($rows.Count -eq 0) { throw "No rows in $path" }
    $col = Get-Column $rows @('MsBetweenPresents', 'FrameTime', 'MsBetweenSimulationStart', 'msBetweenPresents')
    if (-not $col) { throw "No frame-time column in $path (columns: $($rows[0].PSObject.Properties.Name -join ', '))" }
    $ft = Get-Numbers $rows $col
    $sum = 0.0; foreach ($x in $ft) { $sum += $x }
    $mean = $sum / $ft.Count
    $sq = 0.0; foreach ($x in $ft) { $sq += ($x - $mean) * ($x - $mean) }
    $sorted = New-Object 'System.Collections.Generic.List[double]' (, $ft); $sorted.Sort()
    $median = Get-Pct $sorted 50
    $stutter = 0; $long = 0; $longMs = 0.0
    foreach ($x in $ft) { if ($x -gt 2 * $median) { $stutter++ }; if ($x -gt 1000) { $long++; $longMs += $x } }
    $o = [ordered]@{
        file = $path; frame_time_column = $col; frames = $ft.Count
        seconds = [Math]::Round($sum / 1000, 1)
        mean_ms = [Math]::Round($mean, 2); median_ms = [Math]::Round($median, 2)
        p90_ms = [Math]::Round((Get-Pct $sorted 90), 2); p95_ms = [Math]::Round((Get-Pct $sorted 95), 2)
        p99_ms = [Math]::Round((Get-Pct $sorted 99), 2); worst_ms = [Math]::Round($sorted[$sorted.Count - 1], 2)
        stddev_ms = [Math]::Round([Math]::Sqrt($sq / $ft.Count), 2)
        fps_average = [Math]::Round(1000 / $mean, 2); fps_median = [Math]::Round(1000 / $median, 2)
        fps_1pct_low = [Math]::Round(1000 / (Get-Pct $sorted 99), 2)
        frames_over_2x_median = $stutter; frames_over_1s = $long; seconds_in_frames_over_1s = [Math]::Round($longMs / 1000, 1)
        within_target_pct = [ordered]@{}
        median_cpu_busy_ms = Get-Median $rows @('MsCPUBusy', 'CPUBusy')
        median_cpu_wait_ms = Get-Median $rows @('MsCPUWait', 'CPUWait')
        median_gpu_busy_ms = Get-Median $rows @('MsGPUBusy', 'GPUBusy')
        median_gpu_wait_ms = Get-Median $rows @('MsGPUWait', 'GPUWait')
        median_gpu_time_ms = Get-Median $rows @('MsGPUTime', 'GPUTime', 'msGPUActive')
        median_gpu_latency_ms = Get-Median $rows @('MsGPULatency', 'GPULatency')
        present_modes = (@($rows | Group-Object PresentMode | ForEach-Object { "$($_.Name)=$($_.Count)" }) -join ', ')
    }
    foreach ($t in $Targets) {
        $n = 0; foreach ($x in $ft) { if ($x -le $t) { $n++ } }
        $o.within_target_pct["$t"] = [Math]::Round(100.0 * $n / $ft.Count, 1)
    }
    return $o
}
function Show-Stats($o) {
    "{0}" -f $o.file
    "  frames {0} over {1} s   column {2}" -f $o.frames, $o.seconds, $o.frame_time_column
    "  frame time ms: median {0}  mean {1}  p90 {2}  p95 {3}  p99 {4}  worst {5}  stddev {6}" -f $o.median_ms, $o.mean_ms, $o.p90_ms, $o.p95_ms, $o.p99_ms, $o.worst_ms, $o.stddev_ms
    "  fps: median {0}  average {1}  1% low {2}" -f $o.fps_median, $o.fps_average, $o.fps_1pct_low
    "  stutter: {0} frames over 2x median, {1} over 1 s ({2} s in them)" -f $o.frames_over_2x_median, $o.frames_over_1s, $o.seconds_in_frames_over_1s
    "  within target: " + (@($o.within_target_pct.Keys | ForEach-Object { "<=$_ ms $($o.within_target_pct[$_])%" }) -join '  ')
    "  medians ms: CPU busy {0}  CPU wait {1}  GPU busy {2}  GPU wait {3}  GPU time {4}  GPU latency {5}" -f $o.median_cpu_busy_ms, $o.median_cpu_wait_ms, $o.median_gpu_busy_ms, $o.median_gpu_wait_ms, $o.median_gpu_time_ms, $o.median_gpu_latency_ms
    "  present modes: $($o.present_modes)"
}

$a = Measure-Csv $Csv
Show-Stats $a
if ($Json) { [IO.File]::WriteAllText($Json, ($a | ConvertTo-Json -Depth 4), (New-Object Text.UTF8Encoding($false))) }
if ($Against) {
    $b = Measure-Csv $Against
    Show-Stats $b
    "difference (first minus second):"
    foreach ($k in 'median_ms', 'p90_ms', 'p95_ms', 'p99_ms', 'mean_ms', 'stddev_ms') {
        "  {0,-10} {1,8:N2} ms  ({2:+0.0;-0.0}%)" -f $k, ($a[$k] - $b[$k]), (100.0 * ($a[$k] - $b[$k]) / $b[$k])
    }
}
