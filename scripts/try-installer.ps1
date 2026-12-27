# Installs, starts and removes what package.ps1 made, once for each program in it. Only for the
# build machine: here it would replace the Walrust of whoever runs it.
$ErrorActionPreference = "Stop"
if (-not $env:CI) { throw "Only for the build machine" }
Set-Location "$PSScriptRoot\.."
foreach ($kind in @(
    @{ Arguments = @(); Machine = 0x8664 },
    @{ Arguments = @("/OLDER=1"); Machine = 0x014c }
)) {
    $folder = Join-Path $env:RUNNER_TEMP "walrust-installed"
    $arguments = @("/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/DIR=$folder") + $kind.Arguments
    $setup = Start-Process "dist\walrust-setup.exe" $arguments -Wait -PassThru
    if ($setup.ExitCode) { throw "The installer ended with $($setup.ExitCode)" }
    $exe = Join-Path $folder "walrust.exe"
    $bytes = [IO.File]::ReadAllBytes($exe)
    $machine = [BitConverter]::ToUInt16($bytes, [BitConverter]::ToInt32($bytes, 0x3c) + 4)
    if ($machine -ne $kind.Machine) { throw "The wrong program was installed: $machine" }
    $app = Start-Process $exe "--demo" -PassThru
    Start-Sleep 15
    if ($app.HasExited) { throw "It does not start: $($app.ExitCode)" }
    Stop-Process -Id $app.Id
    $app.WaitForExit()
    $remove = Join-Path $folder "unins000.exe"
    Start-Process $remove "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART" -Wait
    # It goes on in a copy of itself for a moment.
    for ($i = 0; $i -lt 40 -and (Test-Path $exe); $i++) { Start-Sleep -Milliseconds 500 }
    if (Test-Path $exe) { throw "It is still there after removing it" }
    "{0:x}: installed, started and removed" -f $machine
}
