<#
.SYNOPSIS
  One elevated profiling sitting of the stable scene: PresentMon, then a WPR CPU
  trace, then a WPR CPU+GPU trace, one after another (never two ETW captures at once).
.DESCRIPTION
  Run it from an elevated PowerShell (it relaunches itself elevated otherwise) BEFORE
  or AFTER starting Mandy: it waits for the game process and until that process is
  -AfterSeconds old (default 230: the scene is stable from about 215 s), then captures.
  Total about 2 minutes: the game must stay up until -AfterSeconds + 130 s.
  Everything lands in captures\<stamp>-...-<tag>\ ; reading the traces afterwards needs
  no elevation.
.EXAMPLE
  .\Profile-Session.ps1 -Tag base
#>
param(
    [int]$AfterSeconds = 230,
    [int]$PresentMonSeconds = 60,
    [int]$CpuSeconds = 20,
    [int]$SyncSeconds = 15,
    [string]$Tag = 'session',
    [switch]$Signalled,
    [int]$WaitForGameMinutes = 30
)
. "$PSScriptRoot\_common.ps1"
if (Invoke-ElevatedIfNeeded $PSCommandPath $PSBoundParameters) { return }

# Which game: with -Signalled (for sittings shared with whoever launches the game) only
# the one named in captures\session-target.txt, written after this script started
# (one line: the game's process id); otherwise the first game seen.
$started = Get-Date
$targetFile = Join-Path (Join-Path $ProfilingRoot 'captures') 'session-target.txt'
Write-Host "Waiting for the game$(if ($Signalled) { ' named in session-target.txt' }), up to $WaitForGameMinutes min"
$deadline = (Get-Date).AddMinutes($WaitForGameMinutes); $p = $null
while (-not $p -and (Get-Date) -lt $deadline) {
    if ($Signalled) {
        $f = Get-Item $targetFile -ErrorAction SilentlyContinue
        if ($f -and $f.LastWriteTime -gt $started) {
            $id = [int]((Get-Content $targetFile -TotalCount 1).Trim())
            $p = Get-CimInstance Win32_Process -Filter "ProcessId=$id" -ErrorAction SilentlyContinue
        }
    } else {
        $p = Get-MandyProcess
        if ($p -and $p.CommandLine -notmatch ' run ') { $p = $null }
    }
    if (-not $p) { Start-Sleep 2 }
}
if (-not $p) { throw 'No game appeared.' }
$age = ((Get-Date) - $p.CreationDate).TotalSeconds
Write-Host ("Game pid {0}, {1:N0} s old; capturing at {2} s" -f $p.ProcessId, $age, $AfterSeconds)
if ($age -lt $AfterSeconds) { Start-Sleep -Seconds ([int]($AfterSeconds - $age)) }

function Test-Alive { [bool](Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue) }
if (Test-Alive) { & "$PSScriptRoot\Capture-PresentMon.ps1" -Seconds $PresentMonSeconds -Tag $Tag }
if (Test-Alive) { & "$PSScriptRoot\Capture-Wpr.ps1" -Set cpu -Seconds $CpuSeconds -Tag $Tag }
if (Test-Alive) { & "$PSScriptRoot\Capture-Wpr.ps1" -Set sync -Seconds $SyncSeconds -Tag $Tag }
if (-not (Test-Alive)) { Write-Warning 'The game exited before the session finished.' }
Write-Host 'Session finished. This window can be closed.'
