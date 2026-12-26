# Packs target\release\walrust.exe into dist\ as a portable zip with its checksum.
# Build it first: cargo build --release --locked --bin walrust
$ErrorActionPreference = "Stop"
Set-Location "$PSScriptRoot\.."
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$name = "walrust-$version-windows-x64"
$folder = "dist\$name"
if (Test-Path $folder) { Remove-Item -Recurse -Force $folder }
[void](New-Item -ItemType Directory -Force $folder)
Copy-Item target\release\walrust.exe, LICENSE, README.md $folder
python scripts\licenses.py "$folder\THIRD-PARTY-LICENSES.txt"
if ($LASTEXITCODE) { throw "The licence list could not be written" }
Compress-Archive -Path $folder -DestinationPath "dist\$name.zip" -Force
$hash = (Get-FileHash "dist\$name.zip" -Algorithm SHA256).Hash.ToLower()
"$hash  $name.zip" | Out-File "dist\$name.zip.sha256" -Encoding ascii
"{0}: {1:n1} MB" -f "$name.zip", ((Get-Item "dist\$name.zip").Length / 1MB)
