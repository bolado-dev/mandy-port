<#
.SYNOPSIS
  Records every presented frame of Mandy with PresentMon and prints the distribution.
.DESCRIPTION
  Needs an elevated shell (or membership of "Performance Log Users"). Start Mandy and
  reach the scene first. Writes captures\<stamp>-presentmon-<tag>\frames.csv and
  stats.json (see Frame-Stats.ps1).
.EXAMPLE
  .\Capture-PresentMon.ps1 -Seconds 60 -Tag cell
#>
param(
    [int]$Seconds = 60,
    [int]$DelaySeconds = 0,
    [string]$ProcessName = 'victory.exe',
    [string]$Tag = ''
)
. "$PSScriptRoot\_common.ps1"
if (Invoke-ElevatedIfNeeded $PSCommandPath $PSBoundParameters) { return }

$exe = Get-ChildItem (Join-Path $ProfilingRoot 'PresentMon') -Filter 'PresentMon-*-x64.exe' -ErrorAction SilentlyContinue |
    Sort-Object Name | Select-Object -Last 1
if (-not $exe) { throw 'PresentMon is missing: run scripts\Get-Tools.ps1' }
if (-not (Get-MandyProcess)) { Write-Warning "$ProcessName is not running: the CSV will be empty." }

$dir = New-CaptureDir 'presentmon' $Tag
$csv = Join-Path $dir 'frames.csv'
$a = @('--process_name', $ProcessName, '--output_file', $csv, '--timed', $Seconds, '--terminate_after_timed',
    '--no_console_stats', '--session_name', 'MandyPresentMon', '--stop_existing_session')
if ($DelaySeconds -gt 0) { $a += '--delay'; $a += $DelaySeconds }
& $exe.FullName @a
Write-CaptureNote $dir @{ tool = 'PresentMon'; version = $exe.Name; seconds = $Seconds; process = $ProcessName }
if ((Test-Path $csv) -and (Get-Item $csv).Length -gt 0) {
    & "$PSScriptRoot\Frame-Stats.ps1" -Csv $csv -Json (Join-Path $dir 'stats.json')
} else { Write-Warning "No frames recorded in $csv" }
