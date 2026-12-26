# Memory and CPU of running apps, each with all of its child processes (WebView2 included).
# Only reads: starts and stops nothing. The defaults are Walrust and WhatsApp Desktop.
param([string[]]$Names = @("walrust", "WhatsApp.Root"), [int]$Runs = 3, [int]$Seconds = 4)
$rows = foreach ($run in 1..$Runs) {
  $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, CreationDate
  $trees = @{}
  foreach ($n in $Names) {
    $ids = [Collections.Generic.HashSet[int]]::new()
    $all | Where-Object { $_.Name -eq "$n.exe" } | ForEach-Object { [void]$ids.Add($_.ProcessId) }
    do {
      $before = $ids.Count
      foreach ($p in $all) {
        # Windows reuses process ids, so a child must be younger than its parent.
        if ($ids.Contains($p.ParentProcessId) -and -not $ids.Contains($p.ProcessId)) {
          $parent = $all | Where-Object ProcessId -eq $p.ParentProcessId
          if ($p.CreationDate -ge $parent.CreationDate) { [void]$ids.Add($p.ProcessId) }
        }
      }
    } while ($ids.Count -gt $before)
    $trees[$n] = $ids
  }
  $cpu = { param($ids) ($ids | ForEach-Object { (Get-Process -Id $_ -ErrorAction SilentlyContinue).TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum }
  $start = @{}; foreach ($n in $Names) { $start[$n] = & $cpu $trees[$n] }
  $clock = [Diagnostics.Stopwatch]::StartNew(); Start-Sleep $Seconds
  $perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process
  foreach ($n in $Names) {
    if (-not $trees[$n].Count) { continue }
    $mine = $perf | Where-Object { $trees[$n].Contains([int]$_.IDProcess) }
    [pscustomobject]@{
      App = $n; Processes = $trees[$n].Count
      PrivateMB = ($mine | Measure-Object WorkingSetPrivate -Sum).Sum / 1MB
      CommitMB = ($mine | Measure-Object PrivateBytes -Sum).Sum / 1MB
      CpuPercent = 100 * ((& $cpu $trees[$n]) - $start[$n]) / $clock.ElapsedMilliseconds
    }
  }
}
function Get-Median($values) { $s = @($values | Sort-Object); $s[[int][Math]::Floor(($s.Count - 1) / 2)] }
$rows | Group-Object App | ForEach-Object {
  "{0}: {1} processes, private {2:n1} MB, commit {3:n1} MB, CPU {4:n1}% of one core (median of {5})" -f $_.Name,
    (Get-Median $_.Group.Processes), (Get-Median $_.Group.PrivateMB), (Get-Median $_.Group.CommitMB), (Get-Median $_.Group.CpuPercent), $_.Count
}
