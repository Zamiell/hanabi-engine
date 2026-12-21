#!/usr/bin/env bash
# Builds the browser page (web/) with the engine compiled to WebAssembly.
# The page is written to target/web/, ready to serve as static files.
# Pass a directory to also copy the page there, such as a hanabi-live
# checkout's public/engine.
set -euo pipefail

source "$(dirname -- "${BASH_SOURCE[0]}")/lib.sh"
cd "$repository_root"
rustup target add wasm32-wasip1 >/dev/null
cargo build --release --target wasm32-wasip1 -p hanabi-cli
out=target/web
rm -rf "$out"
mkdir -p "$out"
cp web/*.html web/*.js web/*.css "$out/"
cp target/wasm32-wasip1/release/hanabi-engine.wasm "$out/"
echo "Built $out"
if [[ $# -gt 0 ]]; then
  mkdir -p "$1"
  cp "$out"/* "$1/"
  echo "Copied to $1"
fi
