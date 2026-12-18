#!/usr/bin/env bash
# Fails if the kingdom-app unit tests take longer than a budget to run (build excluded).
set -euo pipefail
BUDGET=${BUDGET:-8}
cargo test-all -p kingdom-app --lib --no-run -q 2>/dev/null
start=$(date +%s.%N)
cargo test-all -p kingdom-app --lib -q >/tmp/test-speed.log 2>&1 || { tail -30 /tmp/test-speed.log; exit 1; }
t=$(echo "$(date +%s.%N) - $start" | bc)
echo "kingdom-app lib tests ran in ${t}s (budget ${BUDGET}s)"
(( $(echo "$t <= $BUDGET" | bc) )) || { echo "FAIL: too slow"; exit 1; }
