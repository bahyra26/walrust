# How long programs take until their window is there, how much work that is, and what they use
# once they are at rest. They take turns, so that all have the same conditions. Closes only
# what it started. bench\start.ps1 old\walrust.exe, target\release\walrust.exe
param([Parameter(Mandatory)][string[]]$Exes, [string[]]$Arguments = @("--demo"), [int]$Runs = 5, [int]$Settle = 8)
$rows = foreach ($run in 1..$Runs) {
    foreach ($exe in $Exes) {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $p = Start-Process -FilePath $exe -ArgumentList $Arguments -PassThru
        while ($p.MainWindowHandle -eq 0 -and $clock.ElapsedMilliseconds -lt 20000) { Start-Sleep -Milliseconds 5; $p.Refresh() }
        $shown = $clock.ElapsedMilliseconds
        Start-Sleep $Settle
        $p.Refresh(); $work = $p.TotalProcessorTime.TotalMilliseconds
        Start-Sleep 3
        $p.Refresh(); $idle = $p.TotalProcessorTime.TotalMilliseconds - $work
        $c = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$($p.Id)"
        [pscustomobject]@{ Exe = $exe; Shown = $shown; Work = $work; Idle = $idle; Private = $c.WorkingSetPrivate / 1MB; Commit = $c.PrivateBytes / 1MB; Peak = $p.PeakPagedMemorySize64 / 1MB }
        Stop-Process -Id $p.Id
    }
}
function Get-Median($values) { $s = @($values | Sort-Object); $s[[int][Math]::Floor(($s.Count - 1) / 2)] }
$rows | Group-Object Exe | ForEach-Object {
    $g = $_.Group
    "{0}: window after {1:n0} ms, {2:n0} ms of work, at most {3:n1} MB; at rest private {4:n1} MB, committed {5:n1} MB, {6:n0} ms of work in 3 s (median of {7})" -f $_.Name,
        (Get-Median $g.Shown), (Get-Median $g.Work), (Get-Median $g.Peak), (Get-Median $g.Private), (Get-Median $g.Commit), (Get-Median $g.Idle), $g.Count
}
