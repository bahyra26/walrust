# Builds walrust.exe. With -Older it is the 32-bit one for Windows 7 and later, for which
# Rust has no ready-made library: it is built along, by the same compiler. That needs
# `rustup component add rust-src`, and Visual Studio 2022: the runtime of later ones no longer
# starts on Windows 7.
# -Test runs the tests instead, as if this Windows was an old one.
param([switch]$Older, [switch]$Test)
$ErrorActionPreference = "Stop"
Set-Location "$PSScriptRoot\.."
if ($Older) {
    $env:RUSTC_BOOTSTRAP = "1"
    $env:CARGO_TARGET_DIR = "target\older"
    $target = "--target", "i686-win7-windows-msvc"
    if ($Test) {
        cargo test --locked @target "-Zbuild-std=std,panic_unwind,proc_macro,test" --features pretend-old --lib --bins
    } else {
        cargo build --release --locked @target "-Zbuild-std=std,panic_unwind" --bin walrust
    }
} elseif ($Test) {
    cargo test --locked
} else {
    cargo build --release --locked --bin walrust
}
if ($LASTEXITCODE) { throw "cargo failed" }
