#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/lib.sh"
cd "$repository_root"
cargo test --release --locked -p hanabi-search --test self_play \
  h_group_max_self_play_200 -- --ignored --exact --nocapture
