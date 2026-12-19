#!/bin/bash
# Runs the tests with rustc, over shim/linux.rs. They use loopback sockets.
set -euo pipefail
cd "$(dirname "$0")/.."
out=build/shim
./shim/build.sh "$out"
rustc --edition 2024 -C opt-level=1 --test --crate-name coil "$out/src/lib.rs" -o "$out/unit"
"$out/unit" --quiet
