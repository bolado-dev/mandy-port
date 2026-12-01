<#
.SYNOPSIS
  Fetches the portable profiling tools into tools\profiling from their official
  sources and checks who signed them.
.DESCRIPTION
  The executables are NOT committed: the Sysinternals licence does not allow
  redistribution, and the repository ignores *.exe. This script is the reproducible
  way to get them:

    RAMMap, VMMap, Process Explorer   https://download.sysinternals.com/files/<Name>.zip   (Microsoft)
    PresentMon (console, pinned)      https://github.com/GameTechDev/PresentMon/releases   (Intel)

  Each executable must carry a valid Authenticode signature from the expected
  publisher or it is deleted. PresentMon is pinned to a version and SHA-256.
  Sysinternals zips are "latest": the version you get is printed (and goes in
  TOOL_INVENTORY.md if it changed).
.EXAMPLE
  .\Get-Tools.ps1            # only what is missing
.EXAMPLE
  .\Get-Tools.ps1 -Force     # fetch everything again
#>
param([switch]$Force)
. "$PSScriptRoot\_common.ps1"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$presentMon = @{
    Version = '2.6.0'
    Url     = 'https://github.com/GameTechDev/PresentMon/releases/download/v2.6.0/PresentMon-2.6.0-x64.exe'
    Sha256  = 'B2A706BC6AD475749E3B7E3409263AA1E6906D45BDCF993F6DBC0F660188F1AF'
}
$sysinternals = @(
    @{ Dir = 'RAMMap'; Zip = 'RAMMap.zip'; Probe = 'RAMMap64.exe' },
    @{ Dir = 'VMMap'; Zip = 'VMMap.zip'; Probe = 'vmmap64.exe' },
    @{ Dir = 'ProcessExplorer'; Zip = 'ProcessExplorer.zip'; Probe = 'procexp64.exe' }
)

function Assert-Signed([string]$Path, [string]$Publisher) {
    $s = Get-AuthenticodeSignature $Path
    if ($s.Status -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch "CN=$Publisher") {
        Remove-Item $Path -Force
        throw "$Path : signature '$($s.Status)' by '$($s.SignerCertificate.Subject)', expected a valid one by $Publisher. Deleted."
    }
}

foreach ($t in $sysinternals) {
    $dir = Join-Path $ProfilingRoot $t.Dir
    if (-not $Force -and (Test-Path (Join-Path $dir $t.Probe))) { continue }
    New-Item -ItemType Directory -Force $dir | Out-Null
    $tmp = Join-Path $env:TEMP ('mandy-prof-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory $tmp | Out-Null
    try {
        Invoke-WebRequest "https://download.sysinternals.com/files/$($t.Zip)" -OutFile (Join-Path $tmp $t.Zip)
        Expand-Archive (Join-Path $tmp $t.Zip) $dir -Force
    } finally { Remove-Item $tmp -Recurse -Force }
    Get-ChildItem $dir -Filter *.exe | ForEach-Object { Assert-Signed $_.FullName 'Microsoft Corporation' }
}

$pmDir = Join-Path $ProfilingRoot 'PresentMon'
$pm = Join-Path $pmDir "PresentMon-$($presentMon.Version)-x64.exe"
if ($Force -or -not (Test-Path $pm)) {
    New-Item -ItemType Directory -Force $pmDir | Out-Null
    Invoke-WebRequest $presentMon.Url -OutFile $pm
    $hash = (Get-FileHash $pm -Algorithm SHA256).Hash
    if ($hash -ne $presentMon.Sha256) { Remove-Item $pm -Force; throw "PresentMon SHA-256 is $hash, expected $($presentMon.Sha256). Deleted." }
    Assert-Signed $pm 'Intel Corporation'
}

& "$PSScriptRoot\Check-Tools.ps1"
