<#
.SYNOPSIS
  Start-up timeline of one or more Mandy runs, read from their logs. Changes nothing
  in the runtime: it only reads `victory.log` (stderr of `victory run`).
.DESCRIPTION
  For each run prints one line and, with -Json, writes the numbers:

    device   s until "host D3D12 device ready"
    library  s until the host pipeline library is loaded (and its size)
    world    s until the first 5-second line with more than 300 draws per frame
             (state C, "world loaded"; resolution 5 s)
    stable   s from which every 5-second sample stays within -Band percent of the
             run's final-minute median (state E, "stable gameplay")
    warm-up  stable minus world (state D)
    read     MB DirectStorage had read when the world appeared
    shaders  shader cache hits / misses at the end (misses = translated in this run)
    made     host pipelines made in this run (library saves that added pipelines)
    long     frames of a second or more: before the world / after it
    final    median ms per frame of the last minute

  All times are seconds after the first log line; the layer writes that line after the
  executable is read, prepared and mapped (about a second: see docs/performance).
.EXAMPLE
  .\Startup-Timeline.ps1 -Dirs (Get-ChildItem D:\data -Directory -Filter 'run-exp-sb-*').FullName
#>
param(
    [Parameter(Mandatory = $true)] [string[]]$Dirs,
    [double]$Band = 15,
    [string]$Json = ''
)
$inv = [Globalization.CultureInfo]::InvariantCulture
function Get-Stamp([string]$l) {
    if ($l.Length -gt 27 -and $l[4] -eq '-' -and $l[10] -eq 'T') {
        $d = [datetime]::MinValue
        $z = $l.IndexOf('Z'); if ($z -lt 0 -or $z -gt 32) { return $null }
        if ([datetime]::TryParse($l.Substring(0, $z), $inv, [Globalization.DateTimeStyles]::None, [ref]$d)) { return $d }
    }
    return $null
}
function Get-Median($v) { $s = @($v | Sort-Object); if ($s.Count) { $s[[int][Math]::Floor($s.Count / 2)] } else { $null } }

$all = @()
foreach ($dir in $Dirs) {
    $log = Join-Path $dir 'victory.log'
    if (-not (Test-Path $log)) { "{0}: no log" -f (Split-Path $dir -Leaf); continue }
    $t0 = $null; $o = [ordered]@{ run = (Split-Path $dir -Leaf) }
    $fps = New-Object System.Collections.ArrayList
    $long = New-Object System.Collections.ArrayList
    $ds = New-Object System.Collections.ArrayList
    $saves = 0; $made = 0; $hits = $null; $misses = $null; $errors = 0; $last = 0.0
    $r = [IO.File]::OpenText($log)
    while ($null -ne ($l = $r.ReadLine())) {
        $t = Get-Stamp $l; if (-not $t) { continue }
        if (-not $t0) { $t0 = $t; $o.first_log_line = $t.ToString('s') }
        $s = ($t - $t0).TotalSeconds; $last = $s
        if ($l.Contains('shader translated')) { continue }
        if (-not $o.device_s -and $l.Contains('host D3D12 device ready')) { $o.device_s = [Math]::Round($s, 1) }
        elseif ($l.Contains('host pipeline library loaded')) { $o.library_s = [Math]::Round($s, 1); if ($l -match 'bytes=(\d+)') { $o.library_mb = [Math]::Round([double]$Matches[1] / 1MB) } }
        elseif ($l.Contains('no host pipeline library yet')) { $o.library_s = [Math]::Round($s, 1); $o.library_mb = 0 }
        elseif ($l.Contains('title pipelines to start early')) { if ($l -match 'pipelines=(\d+)') { $o.early_pipelines = [int]$Matches[1] } }
        elseif ($l.Contains(' fps, ')) { if ($l -match ' fps, ([\d.]+) ms/frame.*?(\d+) draws/frame') { [void]$fps.Add(@($s, [double]::Parse($Matches[1], $inv), [int]$Matches[2])) } }
        elseif ($l.Contains('a frame of a second or more')) { if ($l -match 'or more: (\d+) ms') { [void]$long.Add(@($s, [int]$Matches[1])) } }
        elseif ($l.Contains('dstorage: last')) { if ($l -match 'total_mb=(\d+)') { [void]$ds.Add(@($s, [int]$Matches[1])) } }
        elseif ($l.Contains('host pipeline library saved')) { $saves++; if ($l -match 'added=(\d+)') { $made += [int]$Matches[1] } }
        elseif ($l.Contains('shaders from the cache and translated so far')) { if ($l -match 'hits=(\d+).*?misses=(\d+)') { $hits = [int]$Matches[1]; $misses = [int]$Matches[2] } }
        elseif ($l.Contains('device removed') -or $l.Contains('panicked') -or $l.Contains('unhandled exception')) { $errors++ }
    }
    $r.Close()
    $o.log_seconds = [Math]::Round($last, 1)
    $w = @($fps | Where-Object { $_[2] -gt 300 })
    if ($w.Count) {
        $world = $w[0][0]; $o.world_s = [Math]::Round($world, 1)
        $tail = @($w | Where-Object { $_[0] -ge $last - 60 })
        $final = Get-Median ($tail | ForEach-Object { $_[1] })
        $o.final_median_ms = $final
        # stable: the earliest sample after which no sample leaves the band around the final median
        $stable = $null
        for ($i = $w.Count - 1; $i -ge 0; $i--) {
            if ([Math]::Abs($w[$i][1] - $final) -le $final * $Band / 100) { $stable = $w[$i][0] } else { break }
        }
        if ($stable) { $o.stable_s = [Math]::Round($stable, 1); $o.warm_up_s = [Math]::Round($stable - $world, 1) }
        $o.stable_window_s = if ($stable) { [Math]::Round($last - $stable, 1) } else { 0 }
        $d = @($ds | Where-Object { $_[0] -le $world }); if ($d.Count) { $o.read_mb_at_world = $d[-1][1] }
        $o.long_frames_before_world = @($long | Where-Object { $_[0] -lt $world - 5 }).Count
        $la = @($long | Where-Object { $_[0] -ge $world - 5 })
        $o.long_frames_after_world = $la.Count
        $o.long_frames_after_world_s = [Math]::Round((($la | ForEach-Object { $_[1] }) | Measure-Object -Sum).Sum / 1000, 1)
        # ms per frame by 30-second step after launch, to see the approach to the stable state
        $o.median_ms_by_30s = [ordered]@{}
        foreach ($g in ($w | Group-Object { [int]([Math]::Floor($_[0] / 30) * 30) })) { $o.median_ms_by_30s["$($g.Name)"] = Get-Median ($g.Group | ForEach-Object { $_[1] }) }
    }
    $o.shader_cache_hits = $hits; $o.shader_cache_misses = $misses
    $o.pipeline_library_saves = $saves; $o.pipelines_made = $made; $o.errors = $errors
    $all += [pscustomobject]$o
    "{0,-34} device {1,4} | library {2,4} s {3,5} MB | world {4,5} | stable {5,5} (warm-up {6,5}) | read {7,5} MB | shaders {8}/{9} | made {10,4} | long {11}/{12} ({13} s) | final {14} ms | errors {15}" -f `
        ($o.run -replace '^run-exp-', ''), $o.device_s, $o.library_s, $o.library_mb, $o.world_s, $o.stable_s, $o.warm_up_s, $o.read_mb_at_world, `
        $o.shader_cache_hits, $o.shader_cache_misses, $o.pipelines_made, $o.long_frames_before_world, $o.long_frames_after_world, $o.long_frames_after_world_s, $o.final_median_ms, $o.errors
    if ($o.median_ms_by_30s) { "     ms/frame by 30 s: " + (@($o.median_ms_by_30s.Keys | ForEach-Object { "$_`:$([int]$o.median_ms_by_30s[$_])" }) -join '  ') }
}
if ($Json) { [IO.File]::WriteAllText($Json, ($all | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding($false))) }
