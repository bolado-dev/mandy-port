# Shared helpers for the profiling scripts. Dot-sourced, never run on its own.
# Windows PowerShell 5.1 compatible. Nothing here touches Mandy's runtime.

$script:ProfilingRoot = Split-Path $PSScriptRoot -Parent
$script:WptDir = 'C:\Program Files (x86)\Windows Kits\10\Windows Performance Toolkit'

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    ([Security.Principal.WindowsPrincipal]$id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

# Relaunches the calling script elevated (one UAC prompt, which only the person at
# the keyboard can approve) and returns $true; returns $false when already elevated.
function Invoke-ElevatedIfNeeded([string]$ScriptPath, [hashtable]$Bound) {
    if (Test-Admin) { return $false }
    $list = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-NoExit', '-File', "`"$ScriptPath`"")
    foreach ($k in $Bound.Keys) {
        $v = $Bound[$k]
        if ($v -is [switch]) { if ($v.IsPresent) { $list += "-$k" } }
        else { $list += "-$k"; $list += "`"$v`"" }
    }
    Write-Host "Not elevated: relaunching in an elevated window (approve the UAC prompt)."
    Start-Process powershell.exe -Verb RunAs -ArgumentList $list | Out-Null
    return $true
}

# captures\<yyyyMMdd-HHmmss>-<tag>\ : one folder per capture, ignored by git.
function New-CaptureDir([string]$Kind, [string]$Tag) {
    $name = (Get-Date -Format 'yyyyMMdd-HHmmss') + "-$Kind" + $(if ($Tag) { "-$Tag" } else { '' })
    $dir = Join-Path (Join-Path $script:ProfilingRoot 'captures') $name
    New-Item -ItemType Directory -Force $dir | Out-Null
    return $dir
}

# The running title host. The binary is still called victory.exe; "victory run ..." is
# the game, other victory.exe command lines (translate, warm) are tools.
function Get-MandyProcess([string]$Name = 'victory') {
    $all = @(Get-CimInstance Win32_Process -Filter "Name='$Name.exe'" -ErrorAction SilentlyContinue)
    $game = @($all | Where-Object { $_.CommandLine -match ' run ' })
    if ($game.Count -gt 0) { return $game[0] }
    if ($all.Count -gt 0) { return $all[0] }
    return $null
}

# Records what was captured and how, next to the capture, so it can be compared later.
function Write-CaptureNote([string]$Dir, [hashtable]$Info) {
    $Info['when'] = (Get-Date).ToString('s')
    $Info['machine'] = $env:COMPUTERNAME
    $p = Get-MandyProcess
    if ($p) { $Info['mandy_pid'] = $p.ProcessId; $Info['mandy_command_line'] = $p.CommandLine }
    $Info['victory_env'] = @{}
    Get-ChildItem Env: | Where-Object { $_.Name -like 'VICTORY_*' -and $_.Name -notmatch 'DIR$' } |
        ForEach-Object { $Info['victory_env'][$_.Name] = $_.Value }
    $json = $Info | ConvertTo-Json -Depth 5
    [IO.File]::WriteAllText((Join-Path $Dir 'capture.json'), $json, (New-Object Text.UTF8Encoding($false)))
}
