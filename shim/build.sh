#!/bin/bash
# Builds the runtime and its examples with rustc, over shim/linux.rs.
# This is for testing the logic on Linux; the real build is Rattle's.
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:-build/shim}
rm -rf "$out" && mkdir -p "$out/src"
cp src/*.rs shim/linux.rs "$out/src/"
sed -i 's/use std::os::linux;/use crate::linux;/' "$out/src/sys.rs"
echo 'mod linux;' >> "$out/src/lib.rs"
rustc --edition 2024 -C opt-level=3 --crate-type rlib --crate-name coil "$out/src/lib.rs" -o "$out/libcoil.rlib"
for example in examples/*/; do
  name=$(basename "$example")
  rustc --edition 2024 -C opt-level=3 --extern coil="$out/libcoil.rlib" "$example/src/main.rs" -o "$out/$name"
done
