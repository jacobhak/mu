#!/usr/bin/env bash
# Real Cargo workspace, simulated Linux bot and worker. No live credentials or downloads.
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp"/{src,gui/src,provider/src,scripts/maint,bin}
cp ../../rust-toolchain.toml "$tmp/"
cp ../smoke-chatgpt.sh "$tmp/scripts/"
cp contract-bins.sh "$tmp/scripts/maint/"
cat > "$tmp/Cargo.toml" <<'TOML'
[workspace]
members = ["gui", "provider"]
[package]
name = "mu-gateway"
version = "0.1.0"
edition = "2021"
[[bin]]
name = "mu"
path = "src/main.rs"
TOML
cat > "$tmp/gui/Cargo.toml" <<'TOML'
[package]
name = "mu-gui"
version = "0.1.0"
edition = "2021"
TOML
printf '%s\n' 'compile_error!("maintenance must not build the GUI");' > "$tmp/gui/src/lib.rs"
cat > "$tmp/provider/Cargo.toml" <<'TOML'
[package]
name = "mu-provider"
version = "0.1.0"
edition = "2021"
TOML
cat > "$tmp/provider/src/lib.rs" <<'RS'
#[test]
#[ignore]
fn contract_native_live() {
    panic!("maintenance must not run live provider contracts");
}
RS
cat > "$tmp/src/main.rs" <<'RS'
fn main() {
    use std::{env, path::Path};
    let args: Vec<_> = env::args().skip(1).collect();
    assert_eq!(args.len(), 4);
    assert_eq!(args[0], "-p");
    assert!(args[1].contains("read on artifact://1:20000+1"));
    assert_eq!(args[2], "--model");
    assert_eq!(args[3], "openai-chatgpt/gpt-6-luna");
    assert!(env::var_os("WORKER").is_none());
    let root = env::var("FIXTURE_ROOT").unwrap();
    assert_eq!(env::var("MU_HOME").unwrap(), format!("{root}/live-home"));
    assert_eq!(env::var("MU_PROFILE").unwrap(), "live-profile");
    if env::var_os("LIVE_UNAVAILABLE").is_some() {
        std::process::exit(1);
    }
    std::fs::write(Path::new(&root).join("live-ran"), "").unwrap();
    let probe = std::process::Command::new("bash").arg("probe.sh").output().unwrap();
    let output = String::from_utf8(probe.stdout).unwrap();
    let marker = output.lines().nth(19999).unwrap();
    assert!(!args[1].contains(marker));
    if env::var_os("SKIP_READ").is_none() {
        eprintln!("● read artifact://1:20000+1");
    }
    println!("{marker}");
}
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
cat > "$tmp/bin/timeout" <<'SH'
#!/bin/sh
if [ "$1" = 900 ] && [ -n "${SMOKE_TIMEOUT:-}" ]; then echo timeout; exit 124; fi
shift
exec "$@"
SH
printf '%s\n' '#!/bin/sh' 'case $1 in -s) echo Linux;; -m) echo x86_64;; esac' > "$tmp/bin/uname"
cat > "$tmp/scripts/smoke-native.sh" <<'SH'
#!/bin/sh
set -eu
[ "$1" = "$FIXTURE_ROOT/target/release/mu" ]
[ -z "${WORKER:-}" ]
[ -f "$FIXTURE_ROOT/live-ran" ]
if [ -n "${FAIL_LOOPBACK:-}" ]; then echo 'loopback failed'; exit 1; fi
touch "$FIXTURE_ROOT/loopback-ran"
SH
printf '%s\n' '#!/bin/sh' 'touch "$FIXTURE_ROOT/external-smoke-ran"; exit 1' > "$tmp/scripts/smoke.sh"
ln -s smoke.sh "$tmp/scripts/smoke-runtimes.sh"
cat > "$tmp/bin/offload" <<'SH'
#!/usr/bin/env bash
set -eu
[ "${DOWN:-0}" = 0 ] || exit 1
[ "$1 $2 $3 $4 $5" = 'run --os linux --arch amd64' ] || { echo "unexpected offload arguments: $*" >&2; exit 1; }
shift 5
while [ "$1" = --fetch ]; do touch "fetched-${2##*/}"; shift 2; done
[ "$1" = -- ]; shift
test ! -e target/maint-contracts/stale || test ! -f fetched-maint-contracts
export WORKER=1 PATH="$ORIGINAL_PATH"
exec "$@"
SH
ln -s /usr/bin/false "$tmp/bin/cargo"
chmod +x "$tmp/bin/"{offload,timeout,uname} "$tmp/scripts/"{smoke,smoke-native}.sh
export ORIGINAL_PATH="$PATH" PATH="$tmp/bin:$PATH" FIXTURE_ROOT="$tmp"
export MU_HOME="$tmp/live-home" MU_PROFILE=live-profile
mkdir -p "$tmp/target/maint-contracts"
ln -s /usr/bin/false "$tmp/target/maint-contracts/stale"
./check.sh "$tmp" "$tmp/out" || { cat "$tmp"/out/*.log >&2; exit 1; }
for marker in fetched-mu fetched-mu-gateway fetched-maint-contracts contract-ran live-ran loopback-ran; do test -f "$tmp/$marker"; done
test ! -e "$tmp/external-smoke-ran"
rc=0
SKIP_READ=1 ./check.sh "$tmp" "$tmp/no-read" || rc=$?
test "$rc" = 1
grep -qx 'smoke FAILED' "$tmp/no-read/check.txt"
rc=0
FAIL_LOOPBACK=1 ./check.sh "$tmp" "$tmp/loopback" || rc=$?
test "$rc" = 1
grep -qx 'smoke FAILED' "$tmp/loopback/check.txt"
rc=0
LIVE_UNAVAILABLE=1 ./check.sh "$tmp" "$tmp/unavailable" || rc=$?
test "$rc" = 75
grep -qx 'smoke infrastructure failure' "$tmp/unavailable/check.txt"
rc=0
SMOKE_TIMEOUT=1 ./check.sh "$tmp" "$tmp/timeout" || rc=$?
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
