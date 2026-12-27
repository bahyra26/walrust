# Packs both programs into dist\ as portable zips, and one installer that holds the two, with
# their checksums. Build them first: scripts\build.ps1
$ErrorActionPreference = "Stop"
Set-Location "$PSScriptRoot\.."
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$made = @()
# The names of the zips are the same for every version: the website links to them, and
# Walrust looks for them when it updates itself.
foreach ($kind in @(
    @{ Name = "windows-x64"; Target = "x86_64-pc-windows-msvc"; Exe = "target\release\walrust.exe" },
    @{ Name = "windows7-x86"; Target = "i686-win7-windows-msvc"; Exe = "target\older\i686-win7-windows-msvc\release\walrust.exe" }
)) {
    $folder = "dist\walrust-$version-$($kind.Name)"
    if (Test-Path $folder) { Remove-Item -Recurse -Force $folder }
    [void](New-Item -ItemType Directory -Force $folder)
    Copy-Item $kind.Exe, LICENSE, README.md $folder
    python scripts\licenses.py "$folder\THIRD-PARTY-LICENSES.txt" $kind.Target
    if ($LASTEXITCODE) { throw "The licence list could not be written" }
    $zip = "walrust-$($kind.Name).zip"
    Compress-Archive -Path $folder -DestinationPath "dist\$zip" -Force
    $made += $zip
}
# The installer needs Inno Setup, which the build machine has.
$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
if (Test-Path $iscc) {
    & $iscc /Qp "/DVersion=$version" scripts\installer.iss
    if ($LASTEXITCODE) { throw "The installer could not be made" }
    $made += "walrust-setup.exe"
} elseif ($env:CI) {
    throw "Inno Setup is missing"
}
foreach ($file in $made) {
    $hash = (Get-FileHash "dist\$file" -Algorithm SHA256).Hash.ToLower()
    "$hash  $file" | Out-File "dist\$file.sha256" -Encoding ascii
    "{0} {1}: {2:n1} MB" -f $file, $version, ((Get-Item "dist\$file").Length / 1MB)
}
