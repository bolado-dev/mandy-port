<#
.SYNOPSIS
  Asks the elevated runner (Elevated-Runner.ps1, started by the machine's owner) to run
  one of its fixed actions, waits for it and prints what it printed.
.EXAMPLE
  .\Request-Elevated.ps1 -Action wpr -Set cpu -Seconds 20 -Tag stable
.EXAMPLE
  .\Request-Elevated.ps1 -Action aftermath -ToolArgs '--help'
#>
param(
    [Parameter(Mandatory = $true)] [string]$Action,
    [string]$Set = '', [int]$Seconds = 0, [string]$Tag = '', [string]$Level = '',
    [string[]]$ToolArgs = @(),
    [int]$TimeoutSeconds = 900
)
. "$PSScriptRoot\_common.ps1"
$requests = Join-Path (Join-Path $ProfilingRoot 'captures') 'requests'
if (-not (Test-Path (Join-Path $requests 'runner.log'))) { throw 'No elevated runner has run here: start Elevated-Runner.ps1 as administrator.' }
$id = (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + $Action
$req = [ordered]@{ action = $Action; set = $Set; seconds = $Seconds; tag = $Tag; level = $Level; args = $ToolArgs }
$tmp = Join-Path $requests "$id.tmp"
[IO.File]::WriteAllText($tmp, ($req | ConvertTo-Json -Compress))
Rename-Item $tmp "$id.req"
$deadline = (Get-Date).AddSeconds($TimeoutSeconds)
while (-not (Test-Path (Join-Path $requests "$id.done"))) {
    if ((Get-Date) -gt $deadline) { throw "no answer in $TimeoutSeconds s: is the runner window still open?" }
    Start-Sleep 1
}
Get-Content (Join-Path $requests "$id.out")
