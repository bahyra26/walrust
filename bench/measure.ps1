# Starts Walrust, waits, and prints its memory and idle CPU. Closes only the process it started.
param([string]$Exe = "$PSScriptRoot\..\target\release\walrust.exe", [string[]]$Arguments = @(), [int]$Settle = 12)
$o = @{ FilePath = $Exe; PassThru = $true }
if ($Arguments.Count) { $o.ArgumentList = $Arguments }
$p = Start-Process @o
Start-Sleep $Settle
$a = (Get-Process -Id $p.Id).TotalProcessorTime; Start-Sleep 5
$b = (Get-Process -Id $p.Id).TotalProcessorTime
$c = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$($p.Id)"
"private WS {0:n1} MB, WS {1:n1} MB, commit {2:n1} MB, idle CPU {3:n0} ms over 5 s" -f ($c.WorkingSetPrivate/1MB), ($c.WorkingSet/1MB), ($c.PrivateBytes/1MB), ($b-$a).TotalMilliseconds
Stop-Process -Id $p.Id
