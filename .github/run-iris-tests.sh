#!/usr/bin/env bash
# Run the entire default workspace suite, including the Windows integration
# tests and GPUI scenarios. Live tests remain in the isolated live-recycle job.
set -euo pipefail

args=(--locked --workspace --profile ci --retries 0)
if [ "${1:-}" = "--coverage" ]; then
  exec cargo llvm-cov nextest "${args[@]}" --lcov --output-path lcov.info
else
  exec cargo nextest run "${args[@]}"
fi
