<#
.SYNOPSIS
  Records an ETW trace of the whole system with Windows Performance Recorder, for WPA.
.DESCRIPTION
  Needs an elevated shell (relaunches itself elevated otherwise). Start Mandy first and
  reach the scene to measure; then run this. The trace lands in captures\<stamp>-wpr-<set>\.

  Sets (built-in WPR profiles, nothing custom to maintain):
    cpu      CPU                      sampled stacks (1 ms) + context switches + ready thread
    sync     CPU + GPU                the above + DxgKrnl queues/fences: CPU-GPU interplay
    memory   VirtualAllocation        VirtualAlloc/Free with stacks (commit growth by caller)
    resident ResidentSet              what is in RAM per process/page category (one snapshot)
    io       DiskIO + FileIO          loading and paging to disk
    general  GeneralProfile           first triage: a bit of everything
.EXAMPLE
  .\Capture-Wpr.ps1 -Set sync -Seconds 20 -Tag cell
.EXAMPLE
  .\Capture-Wpr.ps1 -Set cpu -Begin      # then, later:   .\Capture-Wpr.ps1 -End -Tag load
#>
param(
    [ValidateSet('cpu', 'sync', 'memory', 'resident', 'io', 'general')] [string]$Set = 'cpu',
    [int]$Seconds = 20,
    [string]$Tag = '',
    # Log to a file instead of the in-memory ring: nothing is lost on long captures, costs disk writes.
    [switch]$FileMode,
    [switch]$Begin,
    [switch]$End,
    [switch]$Cancel
)
. "$PSScriptRoot\_common.ps1"
if (Invoke-ElevatedIfNeeded $PSCommandPath $PSBoundParameters) { return }

$wpr = Join-Path $WptDir 'wpr.exe'
if (-not (Test-Path $wpr)) { $wpr = "$env:WINDIR\System32\wpr.exe" }
$profiles = @{
    cpu      = @('CPU')
    sync     = @('CPU', 'GPU')
    memory   = @('VirtualAllocation')
    resident = @('ResidentSet')
    io       = @('DiskIO', 'FileIO')
    general  = @('GeneralProfile')
}

if ($Cancel) { & $wpr -cancel; return }

function Start-Trace {
    $a = @(); foreach ($p in $profiles[$Set]) { $a += '-start'; $a += $p }
    if ($FileMode) { $a += '-filemode' }
    & $wpr @a
    if ($LASTEXITCODE -ne 0) { throw "wpr -start failed ($LASTEXITCODE). A trace may already be running: .\Capture-Wpr.ps1 -Cancel" }
    Write-Host "Recording: $($profiles[$Set] -join ' + ')$(if ($FileMode) { ' (file mode)' })"
}
function Stop-Trace {
    $dir = New-CaptureDir "wpr-$Set" $Tag
    $etl = Join-Path $dir 'trace.etl'
    & $wpr -stop $etl "Mandy $Set $Tag"
    if ($LASTEXITCODE -ne 0) { throw "wpr -stop failed ($LASTEXITCODE)" }
    Write-CaptureNote $dir @{ tool = 'wpr'; set = $Set; profiles = $profiles[$Set]; seconds = $Seconds; file_mode = [bool]$FileMode }
    "{0:N0} MB  {1}" -f ((Get-Item $etl).Length / 1MB), $etl
    "Open:  & '$WptDir\wpa.exe' '$etl'"
}

if ($Begin) { Start-Trace; return }
if ($End) { Stop-Trace; return }
if (-not (Get-MandyProcess)) { Write-Warning 'victory.exe is not running: the trace will not contain Mandy.' }
Start-Trace
Start-Sleep -Seconds $Seconds
Stop-Trace
