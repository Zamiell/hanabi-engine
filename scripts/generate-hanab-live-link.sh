#!/usr/bin/env bash
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/lib.sh"
# Keep the caller's working directory so relative replay paths remain valid.
# Cargo status goes to stderr; stdout contains one verified Markdown link. The
# `scan` profile shares its build with scripts/replay_scan.py.
exec cargo run --quiet --locked --profile scan --manifest-path "$repository_root/Cargo.toml" \
  -p hanabi-cli --bin hanabi-engine -- replay-link "$@" --markdown
