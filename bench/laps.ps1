# Whether memory keeps growing while the same things are done over and over. Build it first:
# cargo build --release --example laps. Closes only the process it started.
param([string]$Exe = "$PSScriptRoot\..\target\release\examples\laps.exe", [int]$Laps = 30)
$i = New-Object Diagnostics.ProcessStartInfo $Exe, "$Laps"
$i.UseShellExecute = $false; $i.RedirectStandardOutput = $true
$p = [Diagnostics.Process]::Start($i)
$seen = @()
while ($null -ne ($line = $p.StandardOutput.ReadLine())) {
    if ($line -notlike "lap *") { continue }
    Start-Sleep -Milliseconds 400
    $p.Refresh()
    if ($p.HasExited) { break }
    $seen += [pscustomobject]@{ MB = $p.PrivateMemorySize64 / 1MB; Handles = $p.HandleCount; Threads = $p.Threads.Count }
}
$p.WaitForExit()
function Show($name, $part) {
    "{0}: committed {1:n1} MB, {2:n0} handles, {3:n0} threads" -f $name,
        ($part | Measure-Object MB -Average).Average, ($part | Measure-Object Handles -Average).Average, ($part | Measure-Object Threads -Average).Average
}
"peak while in use: {0:n1} MB, {1} laps" -f ($p.PeakPagedMemorySize64 / 1MB), $seen.Count
# The first laps fill what is meant to be kept.
$third = [int][Math]::Max(1, ($seen.Count - 3) / 3)
Show "early laps" ($seen | Select-Object -Skip 3 -First $third)
Show "last laps " ($seen | Select-Object -Last $third)
