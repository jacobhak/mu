#!/usr/bin/env bash
# Writing an executable file in a Rust test process and then spawning it races with concurrent
# `fork()` calls in other test threads (`ETXTBSY`). Tests must use `mu_testutil::write_executable`,
# which writes and chmods the file in a child process.
set -euo pipefail
cd "$(dirname "$0")/.."

bad=$(git grep -n -E '(from_mode|set_mode)\(0o[1357][0-7]{2}\)' -- '*.rs' |
  grep -v '// allow-exec-mode:' || true)
if [ -n "$bad" ]; then
  echo "Direct executable permission change in Rust source (use mu_testutil::write_executable for test scripts, or add '// allow-exec-mode: <reason>' for directories / non-executed files):" >&2
  printf '%s\n' "$bad" >&2
  exit 1
fi
