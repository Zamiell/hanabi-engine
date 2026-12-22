#!/usr/bin/env bash

set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/lib.sh"
cd "$repository_root"

echo 'Running the exhaustive H-Group profile matrix...'
cargo test --locked -p hanabi-search profile_rollout_ -- --include-ignored

echo 'All exhaustive checks passed.'
