#!/usr/bin/env bash
# Checks against the omp and pi releases pinned in upstream.toml: the model catalog snapshot, the gateway contracts
# and the maintenance bot's own script tests. CI runs them on main and on PRs that touch those inputs (ci-paths.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
pin() { sed -n "s/^$1 = \"\(.*\)\"/\1/p" upstream.toml; }
node --test scripts/maint/gen-catalog.test.mjs
scripts/maint/test-only.test.sh
scripts/maint/gen-catalog.sh --check
bin=$(mktemp -d)
trap 'rm -rf "$bin"' EXIT
scripts/fetch-omp.sh "$(pin omp)" "$bin/omp"
scripts/fetch-pi.sh "$(pin pi)" "$bin/pi"
scripts/maint/contract-bins.sh
harnesses=(target/maint-contracts/*)
[ -x "${harnesses[0]}" ] || { echo 'upstream-checks: no gateway contract harnesses' >&2; exit 1; }
for t in "${harnesses[@]}"; do MU_GATEWAY_OMP="$bin/omp" "$t" --ignored contract_; done
MU_GATEWAY_PI="$bin/pi" node --test plugins/gateway-pi/test/*.test.mjs
