# Total memory of Claude Buddy V2: the app process plus every msedgewebview2.exe process it started.
# Usage: powershell -File scripts/measure-ram.ps1 [-Seconds 60] [-IntervalSeconds 5]
#
# The number to compare with Task Manager is the PRIVATE working set ("Memory (private working set)"); the plain
# working set also counts DLL pages shared with other programs (Edge, other WebView2 apps) and overstates it.
param(
  [int]$Seconds = 0,          # 0 = one sample; otherwise keep sampling for this long and print the peak
  [int]$IntervalSeconds = 5,
  [string]$Exe = "claude-buddy"
)

function Get-Tree([int]$RootPid) {
  $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name
  $ids = [System.Collections.Generic.HashSet[int]]::new()
  [void]$ids.Add($RootPid)
  do {
    $before = $ids.Count
    foreach ($p in $all) { if ($ids.Contains([int]$p.ParentProcessId)) { [void]$ids.Add([int]$p.ProcessId) } }
  } while ($ids.Count -ne $before)
  $all | Where-Object { $ids.Contains([int]$_.ProcessId) }
}

function Sample {
  $app = Get-Process -Name $Exe -ErrorAction SilentlyContinue | Select-Object -First 1
  if (-not $app) { Write-Error "$Exe is not running"; return $null }
  $procs = Get-Tree $app.Id | ForEach-Object {
    $perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$($_.ProcessId)" -ErrorAction SilentlyContinue
    [pscustomobject]@{
      Pid       = [int]$_.ProcessId
      Name      = $_.Name
      PrivateMB = [math]::Round(((Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue).PrivateMemorySize64) / 1MB, 1)
      WorkingMB = [math]::Round(($perf.WorkingSetPrivate) / 1MB, 1)
    }
  }
  $procs
}

$peak = 0
$end = (Get-Date).AddSeconds($Seconds)
do {
  $rows = Sample
  if (-not $rows) { exit 1 }
  $rows | Sort-Object WorkingMB -Descending | Format-Table -AutoSize
  $total = ($rows | Measure-Object WorkingMB -Sum).Sum
  $count = @($rows).Count
  if ($total -gt $peak) { $peak = $total }
  "{0}  processes: {1}   total private working set: {2:N1} MB   (peak {3:N1} MB)" -f (Get-Date -Format HH:mm:ss), $count, $total, $peak
  if ((Get-Date) -ge $end) { break }
  Start-Sleep -Seconds $IntervalSeconds
} while ($true)
if ($peak -lt 100) { "PASS: under 100 MB" } else { "FAIL: over the 100 MB target" }
