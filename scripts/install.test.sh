#!/usr/bin/env bash
# install.sh's attestation check, against a fake gh and curl: a gh without `attestation` is no failure,
# a failed verification still refuses to install. Nothing here may depend on or touch the desktop app that
# is installed on the machine running it.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

case "$(uname -s)/$(uname -m)" in
  Linux/x86_64) plat=linux-x64 ;;
  Darwin/arm64) plat=darwin-arm64 ;;
  *) echo "install.test: unsupported platform, skipped"; exit 0 ;;
esac

mkdir -p "$tmp/bin" "$tmp/rel/mu/bin" "$tmp/rel/mu/plugins/gateway" "$tmp/rel/mu/plugins/gateway-pi" "$tmp/rel/mu/scripts"
printf 'name = "gateway"\n' > "$tmp/rel/mu/plugins/gateway/plugin.toml"
printf 'name = "gateway-pi"\n' > "$tmp/rel/mu/plugins/gateway-pi/plugin.toml"
printf 'omp = "1"\npi = "1"\n' > "$tmp/rel/mu/upstream.toml"
# shellcheck disable=SC2016
printf '#!/bin/sh\nprintf x > "$2"\n' > "$tmp/rel/mu/scripts/fetch-omp.sh"
cp "$tmp/rel/mu/scripts/fetch-omp.sh" "$tmp/rel/mu/scripts/fetch-pi.sh"
chmod +x "$tmp/rel/mu/scripts/fetch-omp.sh" "$tmp/rel/mu/scripts/fetch-pi.sh"
printf '#!/bin/sh\necho "mu 0 (test)"\n' > "$tmp/rel/mu/bin/mu"
chmod +x "$tmp/rel/mu/bin/mu"
tar -C "$tmp/rel" -czf "$tmp/rel/mu-$plat.tar.gz" mu
if command -v sha256sum > /dev/null; then sum=$(sha256sum "$tmp/rel/mu-$plat.tar.gz" | awk '{print $1}')
else sum=$(shasum -a 256 "$tmp/rel/mu-$plat.tar.gz" | awk '{print $1}'); fi
printf '%s  mu-%s.tar.gz\n' "$sum" "$plat" > "$tmp/rel/SHA256SUMS"

cat > "$tmp/bin/curl" <<'MOCK'
#!/usr/bin/env bash
out="" url=""
while [ $# -gt 0 ]; do
  case "$1" in -o) out="$2"; shift 2 ;; -*) shift ;; *) url="$1"; shift ;; esac
done
cp "$TEST_TMP/rel/${url##*/}" "$out"
MOCK
cat > "$tmp/bin/gh" <<'MOCK'
#!/usr/bin/env bash
case "$1" in
  auth) exit 0 ;;
  api) echo 1 ;;
  release) exit 1 ;;
  attestation)
    [ -z "${OLD_GH:-}" ] || { echo 'unknown command "attestation" for "gh"' >&2; exit 1; }
    case " $* " in *" --help "*) exit 0 ;; esac
    [ -z "${BAD_ATTESTATION:-}" ] || exit 1 ;;
esac
MOCK
chmod +x "$tmp/bin/curl" "$tmp/bin/gh"
export TEST_TMP="$tmp" PATH="$tmp/bin:$PATH" MU_APPLICATIONS_DIR="$tmp/Applications" HOME="$tmp/account"
mkdir -p "$MU_APPLICATIONS_DIR" "$HOME"

run() { MU_HOME="$tmp/home" "$here/install.sh" 2>&1; }
fail() { echo "install.test: $*" >&2; exit 1; }

out=$(run) || fail "current gh: install failed: $out"
case "$out" in *"build attestation verified"*) ;; *) fail "current gh: not verified: $out" ;; esac
case "$out" in *"not on PATH"* | *"Next: run"*) fail "custom MU_HOME: unexpected linked-install guidance: $out" ;; esac

linked_home="$tmp/fresh home"
mkdir -p "$tmp/other"
cp "$tmp/rel/mu/bin/mu" "$tmp/other/mu"
linked_path="$tmp/other:$tmp/bin:/usr/bin:/bin"
run_linked() { HOME="$linked_home" MU_HOME='' PATH="$1" "$here/install.sh" 2>&1; }
out=$(run_linked "$linked_path") || fail "off PATH: install failed: $out"
[ -x "$linked_home/.local/bin/mu" ] || fail "off PATH: mu not linked"
case "$out" in *"~/.local/bin is not on PATH"*) ;; *) fail "off PATH: no warning: $out" ;; esac
case "$out" in *"another mu shadows ~/.local/bin/mu: $tmp/other/mu"*) ;; *) fail "off PATH: no shadow warning: $out" ;; esac
case "$out" in *"export PATH=\"\$HOME/.local/bin:\$PATH\""*) ;; *) fail "off PATH: no fix: $out" ;; esac
case "$out" in *"Next: run \`mu doctor\`"*) ;; *) fail "off PATH: no next step: $out" ;; esac

out=$(run_linked "$linked_home/.local/bin/:$linked_path") || fail "on PATH: reinstall failed: $out"
case "$out" in *"not on PATH"* | *"another mu shadows"* | *"Next: run"*) fail "on PATH: unexpected warning or first-install guidance: $out" ;; esac

rm -rf "${tmp:?}/home"
out=$(OLD_GH=1 run) || fail "old gh: install failed: $out"
case "$out" in *"too old to verify"*) ;; *) fail "old gh: no warning: $out" ;; esac
[ -x "$tmp/home/bin/mu" ] || fail "old gh: mu not installed"

rm -rf "${tmp:?}/home"
if out=$(BAD_ATTESTATION=1 run); then fail "bad attestation: installed: $out"; fi
case "$out" in *"does not verify; not installing"*) ;; *) fail "bad attestation: wrong error: $out" ;; esac
[ ! -e "$tmp/home/bin/mu" ] || fail "bad attestation: mu installed"

# An installed desktop app is kept, and untouched, when the release has no desktop asset.
rm -rf "${tmp:?}/home"
mkdir -p "$tmp/home/bin"
if [ "$(uname -s)" = Darwin ]; then mkdir -p "$MU_APPLICATIONS_DIR/mu.app"; gui="$MU_APPLICATIONS_DIR/mu.app/keep"
else gui="$tmp/home/bin/mu-gui"; fi
echo keep > "$gui"
out=$(run) || fail "installed app, no gui asset: install failed: $out"
case "$out" in *"keeping the installed one"*) ;; *) fail "installed app, no gui asset: no notice: $out" ;; esac
[ "$(cat "$gui")" = keep ] || fail "installed app, no gui asset: the app was changed"
# Both gateway manifests ship, and no backend is downloaded or mentioned, unless asked for or already installed.
rm -rf "${tmp:?}/home"
out=$(run) || fail "no backend: install failed: $out"
case "$out" in *omp* | *optional*) fail "no backend: said something about omp: $out" ;; esac
[ -f "$tmp/home/plugins/gateway/plugin.toml" ] && [ -f "$tmp/home/plugins/gateway-pi/plugin.toml" ] || fail "no backend: a gateway manifest is missing"
{ [ -e "$tmp/home/bin/omp" ] || [ -e "$tmp/home/bin/pi" ]; } && fail "no backend: a backend was downloaded"
# An installed backend is kept current; the other manifest stays, and an unrequested plugin directory is never removed.
: > "$tmp/home/bin/omp"
out=$(run) || fail "omp present: install failed: $out"
[ "$(cat "$tmp/home/bin/omp")" = x ] || fail "omp present: not refreshed"
[ ! -e "$tmp/home/bin/pi" ] || fail "omp present: pi was downloaded"
[ -d "$tmp/home/plugins/gateway-pi" ] || fail "omp present: the pi manifest was removed"
# A link is somebody else's program: never replaced.
rm -f "$tmp/home/bin/omp"
echo theirs > "$tmp/theirs"
ln -s "$tmp/theirs" "$tmp/home/bin/omp"
out=$(run) || fail "linked omp: install failed: $out"
case "$out" in *"is a link; leaving omp alone"*) ;; *) fail "linked omp: no notice: $out" ;; esac
[ "$(cat "$tmp/theirs")" = theirs ] || fail "linked omp: the target was overwritten"
# An optional fetch that fails does not undo the core install: a refresh only warns; a request exits 1 after installing mu.
rm -f "$tmp/home/bin/omp"
: > "$tmp/home/bin/omp"
printf '#!/bin/sh\nexit 1\n' > "$tmp/rel/mu/scripts/fetch-omp.sh"
tar -C "$tmp/rel" -czf "$tmp/rel/mu-$plat.tar.gz" mu
if command -v sha256sum > /dev/null; then sum=$(sha256sum "$tmp/rel/mu-$plat.tar.gz" | awk '{print $1}')
else sum=$(shasum -a 256 "$tmp/rel/mu-$plat.tar.gz" | awk '{print $1}'); fi
printf '%s  mu-%s.tar.gz\n' "$sum" "$plat" > "$tmp/rel/SHA256SUMS"
out=$(run) || fail "failed refresh: install failed: $out"
case "$out" in *"could not be updated"*) ;; *) fail "failed refresh: no warning: $out" ;; esac
rm -f "$tmp/home/bin/omp"
if out=$(MU_HOME="$tmp/home" "$here/install.sh" --with-omp 2>&1); then fail "failed request: exited 0: $out"; fi
case "$out" in *"installed mu"*) ;; *) fail "failed request: mu was not reported installed: $out" ;; esac
case "$out" in *"mu dependencies install omp"*) ;; *) fail "failed request: no retry hint: $out" ;; esac

# A source build must fetch a binary from a worker matching both the OS and architecture.
src="$tmp/source"
mkdir -p "$src/scripts"
touch "$src/offload.toml"
git -C "$src" init -q
git -C "$src" -c user.name=test -c user.email=test@example.org -c commit.gpgsign=false commit -qm fixture --allow-empty
cat > "$src/scripts/lib-layout.sh" <<'MOCK'
stage_layout() {
  mkdir -p "$3/mu/bin"
  cp "$2/mu" "$3/mu/bin/"
}
MOCK
cat > "$tmp/bin/uname" <<'MOCK'
#!/bin/sh
case "$1" in -s) echo Linux;; -m) echo x86_64;; esac
MOCK
printf '%s\n' '#!/bin/sh' 'exit 1' > "$tmp/bin/cargo"
cat > "$tmp/bin/offload" <<'MOCK'
#!/bin/sh
set -eu
[ "$1 $2 $3 $4 $5" = 'run --os linux --arch amd64' ] || { echo "unexpected offload arguments: $*" >&2; exit 1; }
[ "$6 $7" = '--fetch target/release/mu' ]
mkdir -p target/release
cp "$TEST_TMP/rel/mu/bin/mu" target/release/
MOCK
chmod +x "$tmp/bin/"{uname,cargo,offload}
out=$(MU_HOME="$tmp/source-home" MU_INSTALL_OFFLOAD=1 "$here/install.sh" --from-source "$src" 2>&1) || fail "source offload: install failed: $out"
[ -x "$tmp/source-home/bin/mu" ] || fail "source offload: fetched binary was not installed"
echo "install.test: ok"
