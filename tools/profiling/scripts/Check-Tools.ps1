<#
.SYNOPSIS
  Lists every profiling tool this toolkit uses: found or not, version, signer, path.
  TOOL_INVENTORY.md is written from this output; run it again after installing anything.
#>
. "$PSScriptRoot\_common.ps1"

function Find-First([string[]]$Patterns) {
    foreach ($p in $Patterns) {
        $f = Get-Item $p -ErrorAction SilentlyContinue | Sort-Object FullName | Select-Object -Last 1
        if ($f) { return $f }
    }
    return $null
}
$pf = $env:ProgramFiles
$tools = [ordered]@{
    'WPR (in-box)'       = @("$env:WINDIR\System32\wpr.exe")
    'WPR (toolkit)'      = @("$WptDir\wpr.exe")
    'WPA'                = @("$WptDir\wpa.exe")
    'xperf'              = @("$WptDir\xperf.exe")
    'GPUView'            = @("$WptDir\gpuview\GPUView.exe")
    'PIX'                = @("$pf\Microsoft PIX\*\WinPix.exe", "$pf\Microsoft PIX Preview\*\WinPix.exe", "$pf\Microsoft PIX*\*\WinPixEngineHost.exe")
    'Nsight Graphics'    = @("$pf\NVIDIA Corporation\Nsight Graphics *\host\windows-desktop-nomad-x64\ngfx-ui.exe")
    'Nsight Systems'     = @("$pf\NVIDIA Corporation\Nsight Systems *\host-windows-x64\nsys-ui.exe", "$pf\NVIDIA Corporation\Nsight Systems *\target-windows-x64\nsys.exe")
    'RAMMap'             = @("$ProfilingRoot\RAMMap\RAMMap64.exe")
    'VMMap'              = @("$ProfilingRoot\VMMap\vmmap64.exe")
    'Process Explorer'   = @("$ProfilingRoot\ProcessExplorer\procexp64.exe")
    'PresentMon'         = @("$ProfilingRoot\PresentMon\PresentMon-*-x64.exe")
    'VS diagnostics hub' = @("$pf\Microsoft Visual Studio\2022\*\Team Tools\DiagnosticsHub\Collector\VSDiagnostics.exe")
    'PerfView'           = @("$ProfilingRoot\PerfView\PerfView.exe")
}
$rows = foreach ($name in $tools.Keys) {
    $f = Find-First $tools[$name]
    if ($f) {
        $s = Get-AuthenticodeSignature $f.FullName
        [pscustomobject]@{
            Tool = $name; Found = 'yes'
            Version = $(if ($f.VersionInfo.ProductVersion) { $f.VersionInfo.ProductVersion } else { $f.VersionInfo.FileVersion })
            Signed = "$($s.Status) " + ($s.SignerCertificate.Subject -replace '^CN=([^,]+).*', '$1')
            Path = $f.FullName
        }
    } else { [pscustomobject]@{ Tool = $name; Found = 'NO'; Version = ''; Signed = ''; Path = $tools[$name][0] } }
}
$rows | Format-Table -AutoSize -Wrap | Out-String -Width 220
"elevated shell: $(Test-Admin)   (WPR, GPUView, PresentMon and RAMMap need one)"
$gpu = Get-CimInstance Win32_VideoController | Where-Object Name -match 'NVIDIA' | Select-Object -First 1
if ($gpu) { "GPU: $($gpu.Name), driver $($gpu.DriverVersion)" }
"OS: $((Get-CimInstance Win32_OperatingSystem).Caption) $([Environment]::OSVersion.Version)"
