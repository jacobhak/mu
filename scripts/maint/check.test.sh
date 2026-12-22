#!/usr/bin/env bash
# Real Cargo workspace, simulated Linux bot and worker. No live credentials or downloads.
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp"/{src,gui/src,scripts/maint,bin}
cp ../../rust-toolchain.toml "$tmp/"
cp contract-bins.sh "$tmp/scripts/maint/"
cat > "$tmp/Cargo.toml" <<'TOML'
[workspace]
members = ["gui"]
[package]
name = "mu"
version = "0.1.0"
edition = "2021"
TOML
cat > "$tmp/gui/Cargo.toml" <<'TOML'
[package]
name = "mu-gui"
version = "0.1.0"
edition = "2021"
TOML
printf '%s\n' 'compile_error!("maintenance must not build the GUI");' > "$tmp/gui/src/lib.rs"
cat > "$tmp/src/main.rs" <<'RS'
fn main() {}
#[test]
#[ignore]
fn contract_probe() {
    assert!(std::env::var_os("WORKER").is_none());
    std::fs::write("contract-ran", "").unwrap();
}
RS
unset CARGO_TARGET_DIR
(cd "$tmp" && cargo generate-lockfile --offline && git init -q && git -c user.name=test -c user.email=test@example.org commit -qm fixture --allow-empty)
touch "$tmp/upstream.toml"
for stub in bin/node scripts/{ci-checks,fetch-omp,fetch-pi,build-mcp-http,maint/gen-catalog,maint/test-only.test}.sh; do
  ln -s /usr/bin/true "$tmp/$stub"
done
printf '%s\n' '#!/bin/sh' 'shift' 'exec "$@"' > "$tmp/bin/timeout"
printf '%s\n' '#!/bin/sh' 'case $1 in -s) echo Linux;; -m) echo x86_64;; esac' > "$tmp/bin/uname"
printf '%s\n' '#!/bin/sh' 'test -z "${WORKER:-}" && test -x "$1" && touch smoke-ran' > "$tmp/scripts/smoke.sh"
ln -s smoke.sh "$tmp/scripts/smoke-runtimes.sh"
cat > "$tmp/bin/offload" <<'SH'
#!/usr/bin/env bash
set -eu
[ "${DOWN:-0}" = 0 ] || exit 1
[ "$1 $2 $3" = 'run --arch amd64' ]
shift 3
while [ "$1" = --fetch ]; do touch "fetched-${2##*/}"; shift 2; done
[ "$1" = -- ]; shift
test ! -e target/maint-contracts/stale || test ! -f fetched-maint-contracts
export WORKER=1 PATH="$ORIGINAL_PATH"
exec "$@"
SH
ln -s /usr/bin/false "$tmp/bin/cargo"
chmod +x "$tmp/bin/"{offload,timeout,uname} "$tmp/scripts/smoke.sh"
export ORIGINAL_PATH="$PATH" PATH="$tmp/bin:$PATH"
mkdir -p "$tmp/target/maint-contracts"
ln -s /usr/bin/false "$tmp/target/maint-contracts/stale"
./check.sh "$tmp" "$tmp/out" || { cat "$tmp"/out/*.log >&2; exit 1; }
for marker in fetched-mu fetched-mu-gateway fetched-maint-contracts contract-ran smoke-ran; do test -f "$tmp/$marker"; done
printf '%s\n' '#!/bin/sh' 'echo "live @smol and native TUI instead"' > "$tmp/scripts/smoke.sh"
./check.sh "$tmp" "$tmp/partial"
test -f "$tmp/partial/reduced"
printf '%s\n' '#!/bin/sh' 'echo timeout; exit 124' > "$tmp/scripts/smoke.sh"
rc=0
./check.sh "$tmp" "$tmp/timeout" || rc=$?
test "$rc" = 75
test "$(grep -c '^timeout$' "$tmp/timeout/smoke.log")" = 1
rc=0
DOWN=1 ./check.sh "$tmp" "$tmp/out" || rc=$?
test "$rc" = 75
grep -qx 'build infrastructure failure' "$tmp/out/check.txt"
rm "$tmp/scripts/ci-checks.sh"
ln -s /usr/bin/false "$tmp/scripts/ci-checks.sh"
rc=0
./check.sh "$tmp" "$tmp/out" || rc=$?
test "$rc" = 1
grep -qx 'test FAILED' "$tmp/out/check.txt"
