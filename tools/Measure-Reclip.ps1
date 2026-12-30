#requires -Version 5.1
<#
.SYNOPSIS
Sample one running Reclip process locally. This script does not start recording.
.EXAMPLE
.\tools\Measure-Reclip.ps1 -Seconds 30 -Gpu -PrivateWorkingSet -Csv .\balanced.csv
.EXAMPLE
.\tools\Measure-Reclip.ps1 -Gallery -Seconds 15
.EXAMPLE
.\tools\Measure-Reclip.ps1 -Seconds 7200 -IntervalSeconds 10 -PrivateWorkingSet -Csv .\session.csv
#>
[CmdletBinding()]
param(
    [ValidateRange(1, 86400)][int]$Seconds = 30,
    [switch]$Gallery,
    [switch]$Gpu,
    [string]$Csv,
    [switch]$PrivateWorkingSet,
    [ValidateRange(1, 600)][int]$IntervalSeconds = 1
)

$ErrorActionPreference = 'Stop'
$name = if ($Gallery) { 'reclip-gallery' } else { 'reclip' }
$targets = @(Get-Process -Name $name -ErrorAction SilentlyContinue)
if ($targets.Count -ne 1) {
    throw "Expected one running $name process. Start Reclip and close any extra recording check."
}
$target = $targets[0]
if ($Csv -and (Test-Path -LiteralPath $Csv)) { throw "Choose a new CSV name. $Csv already exists." }

function Get-ReclipGpuSample {
    param([int]$ProcessId)
    # WDDM can report several independent engines. Taking the busiest one in
    # each category avoids adding percentages for unrelated engines or GPUs.
    $peaks = @{}
    $filter = "Name LIKE 'pid[_]${ProcessId}[_]%'"
    $counters = Get-CimInstance -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine `
        -Filter $filter -Property Name,UtilizationPercentage -OperationTimeoutSec 2
    foreach ($counter in $counters) {
        if ($counter.Name -notmatch "^pid_${ProcessId}_.*_engtype_(.+)$") { continue }
        $engine = $Matches[1]
        $load = $counter.UtilizationPercentage
        if ($null -eq $load -or $load -gt 100 -or $load -lt 0) { continue }
        foreach ($key in @('Busiest', $engine)) {
            if (-not $peaks.ContainsKey($key) -or $load -gt $peaks[$key]) {
                $peaks[$key] = $load
            }
        }
    }
    return $peaks
}

# Write each completed interval straight to disk. A long session can be
# interrupted without losing earlier rows or buffering the CSV in memory.
$writer = $null
$stream = $null
$readGpu = $Gpu.IsPresent
$readResident = $PrivateWorkingSet.IsPresent
$hasGpu = $false
$hasResident = $false
try {
    if ($Csv) {
        $path = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Csv)
        $stream = [System.IO.File]::Open($path, [System.IO.FileMode]::CreateNew,
            [System.IO.FileAccess]::Write, [System.IO.FileShare]::Read)
        $writer = [System.IO.StreamWriter]::new($stream, [System.Text.Encoding]::UTF8)
        $writer.AutoFlush = $true
    }

    $timer = [System.Diagnostics.Stopwatch]::StartNew()
    $lastTime = $timer.Elapsed.TotalSeconds
    $lastCpu = $target.TotalProcessorTime.TotalSeconds
    $samples = [Math]::Ceiling($Seconds / $IntervalSeconds)
    for ($index = 1; $index -le $samples; $index++) {
        # Anchor to the session start so the time spent reading counters
        # doesn't accumulate. Include the final, possibly shorter interval.
        $due = [Math]::Min($Seconds, $index * $IntervalSeconds)
        $wait = [Math]::Ceiling(1000 * ($due - $timer.Elapsed.TotalSeconds))
        if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
        $engines = @{}
        if ($readGpu) {
            try { $engines = Get-ReclipGpuSample -ProcessId $target.Id }
            catch {
                $readGpu = $false
                Write-Warning 'GPU counters unavailable. Continuing with CPU and memory.'
            }
        }
        # This is the resident private subset. PrivateMemorySize64 measures commit.
        $resident = $null
        if ($readResident) {
            try {
                $memory = @(Get-CimInstance -ClassName Win32_PerfRawData_PerfProc_Process `
                    -Filter "IDProcess = $($target.Id)" -Property IDProcess,WorkingSetPrivate -OperationTimeoutSec 2)
                if ($memory.Count -eq 1 -and $memory[0].IDProcess -eq $target.Id -and
                    $null -ne $memory[0].WorkingSetPrivate) {
                    $resident = [Math]::Round($memory[0].WorkingSetPrivate / 1MB, 2)
                }
            }
            catch {
                $readResident = $false
                Write-Warning 'Private working set unavailable. Continuing with the other readings.'
            }
        }
        $target.Refresh()
        if ($target.HasExited) { Write-Warning "$name closed. Sampling stopped."; break }
        $now = $timer.Elapsed.TotalSeconds
        $cpu = $target.TotalProcessorTime.TotalSeconds
        $busy = ($cpu - $lastCpu) / ($now - $lastTime)
        $row = [pscustomobject]@{
            Seconds         = [Math]::Round($now, 3)
            CpuMachinePct   = [Math]::Round(100 * $busy / [Environment]::ProcessorCount, 3)
            WorkingSetMiB   = [Math]::Round($target.WorkingSet64 / 1MB, 2)
            PrivateMiB      = [Math]::Round($target.PrivateMemorySize64 / 1MB, 2)
            BusiestGpuPct   = $engines['Busiest']
            VideoEncodePct  = $engines['VideoEncode']
            VideoDecodePct  = $engines['VideoDecode']
            CopyPct         = $engines['Copy']
            ThreeDPct       = $engines['3D']
            CpuOneCorePct   = [Math]::Round(100 * $busy, 3)
            PrivateWorkingSetMiB = $resident
            Handles         = $target.HandleCount
            Threads         = $target.Threads.Count
            ProcessId       = $target.Id
        }
        $lastCpu = $cpu
        $lastTime = $now
        if ($null -ne $resident) { $hasResident = $true }
        if ($null -ne $row.BusiestGpuPct) { $hasGpu = $true }
        if ($writer) {
            $lines = @($row | ConvertTo-Csv -NoTypeInformation)
            if ($index -eq 1) { $writer.WriteLine($lines[0]) }
            $writer.WriteLine($lines[1])
        }
        $row
        # Don't try to catch up with a burst of very short readings.
        if ($now -ge $Seconds) { break }
        $index = [Math]::Max($index, [int][Math]::Floor($now / $IntervalSeconds))
    }
}
finally {
    if ($writer) { $writer.Dispose() }
    if ($stream) { $stream.Dispose() }
    $target.Dispose()
}

if ($readResident -and -not $hasResident) {
    Write-Warning 'No private working set samples. Blank readings mean unavailable.'
}
if ($readGpu -and -not $hasGpu) {
    Write-Warning 'No matching GPU engine samples. Missing counters are unknown, even when the process is idle.'
}
