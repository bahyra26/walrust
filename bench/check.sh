#!/usr/bin/env bash
# Lints, tests and the scripted run through the demo UI. Usage: bench/check.sh <folder for screenshots>
set -euo pipefail
out=${1:?folder for the screenshots}
mkdir -p "$out"
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo run --example screenshots -- "$out"
