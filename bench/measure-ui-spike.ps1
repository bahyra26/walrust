# Runs the UI spike under one renderer and prints memory/CPU after scrolling. Closes only its own process.
param([string]$Exe, [string]$Backend, [string]$Shot, [string]$Log)
$env:SLINT_BACKEND = $Backend
$p = Start-Process $Exe -ArgumentList "`"$Shot`"" -PassThru -RedirectStandardOutput $Log -RedirectStandardError "$Log.err"
function Show-Mem($label) {
  $c = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$($p.Id)"
  "{0} {1}: private WS {2:n1} MB, WS {3:n1} MB, commit {4:n1} MB" -f $Backend, $label, ($c.WorkingSetPrivate/1MB), ($c.WorkingSet/1MB), ($c.PrivateBytes/1MB)
}
Start-Sleep 5; Show-Mem "scrolling"
Start-Sleep 11
$a = (Get-Process -Id $p.Id).TotalProcessorTime; Start-Sleep 5
$b = (Get-Process -Id $p.Id).TotalProcessorTime
Show-Mem "idle"
"$Backend idle CPU: {0:n0} ms over 5 s" -f ($b-$a).TotalMilliseconds
Stop-Process -Id $p.Id
Get-Content $Log, "$Log.err"
