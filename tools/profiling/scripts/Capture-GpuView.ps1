<#
.SYNOPSIS
  Records a GPUView trace (GPU queues, DxgKrnl scheduling, context switches) with the
  Windows Performance Toolkit's own gpuview\log.cmd.
.DESCRIPTION
  Needs an elevated shell. Keep it short: 10-20 s of the "normal" level is 1-3 GB.
  The merged trace lands in captures\<stamp>-gpuview\Merged.etl; open it with GPUView
  (or WPA).
.EXAMPLE
  .\Capture-GpuView.ps1 -Seconds 15 -Level light -Tag cell
#>
param(
    [int]$Seconds = 15,
    # log.cmd levels: min < light < normal (default of log.cmd) < verbose
    [ValidateSet('min', 'light', 'normal', 'verbose')] [string]$Level = 'light',
    [string]$Tag = ''
)
. "$PSScriptRoot\_common.ps1"
if (Invoke-ElevatedIfNeeded $PSCommandPath $PSBoundParameters) { return }

$log = Join-Path $WptDir 'gpuview\log.cmd'
if (-not (Test-Path $log)) { throw "GPUView is not installed: $log (Windows Performance Toolkit, feature of the Windows ADK)" }
if (-not (Get-MandyProcess)) { Write-Warning 'victory.exe is not running: the trace will not contain Mandy.' }

$dir = New-CaptureDir 'gpuview' $Tag
Push-Location $dir
try {
    $arg = if ($Level -eq 'normal') { '' } else { $Level }
    cmd.exe /c "`"$log`" $arg"          # first call starts the sessions
    Start-Sleep -Seconds $Seconds
    cmd.exe /c "`"$log`""               # second call stops them and merges into Merged.etl
} finally { Pop-Location }
Write-CaptureNote $dir @{ tool = 'gpuview'; level = $Level; seconds = $Seconds }
$etl = Join-Path $dir 'Merged.etl'
if (Test-Path $etl) {
    "{0:N0} MB  {1}" -f ((Get-Item $etl).Length / 1MB), $etl
    "Open:  & '$WptDir\gpuview\GPUView.exe' '$etl'"
} else { Write-Warning "No Merged.etl in $dir : read log.cmd's output above." }
