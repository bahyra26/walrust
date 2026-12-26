# Packs target\release\walrust.exe into dist\ as a portable zip with its checksum.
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
$hash = (Get-FileHash "dist\$zip" -Algorithm SHA256).Hash.ToLower()
"$hash  $zip" | Out-File "dist\$zip.sha256" -Encoding ascii
"{0} {1}: {2:n1} MB" -f $zip, $version, ((Get-Item "dist\$zip").Length / 1MB)
