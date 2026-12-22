#!/usr/bin/env bash
# Prints the model scripts/smoke.sh drives: one the gateway's omp can serve with the credentials it has.
# Usage: scripts/smoke-model.sh <omp>   Prints nothing (exit 0) when omp lists no model.
# MU_SMOKE_MODEL overrides; otherwise the first of MU_SMOKE_MODELS (space separated, in preference order),
# else nothing. omp's role settings are not consulted: they can name models the
# gateway has no login for, which it answers with "Unknown model".
set -uo pipefail
omp="${1:?usage: smoke-model.sh <omp>}"
if [ -n "${MU_SMOKE_MODEL:-}" ]; then
  printf '%s\n' "$MU_SMOKE_MODEL"
  exit 0
fi
list="$("$omp" models ls --json | jq -r '.models[] | "\(.provider)/\(.id)"')" || exit 75
[ -n "$list" ] || exit 0
for m in ${MU_SMOKE_MODELS:-anthropic/claude-haiku-5-5 anthropic/claude-haiku-4-5}; do
  if grep -qxF -- "$m" <<< "$list"; then
    printf '%s\n' "$m"
    exit 0
  fi
done
