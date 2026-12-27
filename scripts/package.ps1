# Packs target\release\walrust.exe into dist\ as a portable zip and an installer, with
# their checksums.
# Build it first: cargo build --release --locked --bin walrust
$ErrorActionPreference = "Stop"
Set-Location "$PSScriptRoot\.."
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$name = "walrust-$version-windows-x64"
$folder = "dist\$name"
# The same for every version: the website links to it.
$zip = "walrust-windows-x64.zip"
if (Test-Path $folder) { Remove-Item -Recurse -Force $folder }
[void](New-Item -ItemType Directory -Force $folder)
Copy-Item target\release\walrust.exe, LICENSE, README.md $folder
python scripts\licenses.py "$folder\THIRD-PARTY-LICENSES.txt"
if ($LASTEXITCODE) { throw "The licence list could not be written" }
Compress-Archive -Path $folder -DestinationPath "dist\$zip" -Force
$made = @($zip)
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
