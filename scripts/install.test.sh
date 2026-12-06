#!/usr/bin/env bash
# install.sh's attestation check, against a fake gh and curl: a gh without `attestation` is no failure,
# a failed verification still refuses to install.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

case "$(uname -s)/$(uname -m)" in
  Linux/x86_64) plat=linux-x64 ;;
  Darwin/arm64) plat=darwin-arm64 ;;
  *) echo "install.test: unsupported platform, skipped"; exit 0 ;;
esac

mkdir -p "$tmp/bin" "$tmp/rel/mu/bin"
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
  attestation)
    [ -z "${OLD_GH:-}" ] || { echo 'unknown command "attestation" for "gh"' >&2; exit 1; }
    case " $* " in *" --help "*) exit 0 ;; esac
    [ -z "${BAD_ATTESTATION:-}" ] || exit 1 ;;
esac
MOCK
chmod +x "$tmp/bin/curl" "$tmp/bin/gh"
export TEST_TMP="$tmp" PATH="$tmp/bin:$PATH"

run() { MU_HOME="$tmp/home" "$here/install.sh" 2>&1; }
fail() { echo "install.test: $*" >&2; exit 1; }

out=$(run) || fail "current gh: install failed: $out"
case "$out" in *"build attestation verified"*) ;; *) fail "current gh: not verified: $out" ;; esac

rm -rf "${tmp:?}/home"
out=$(OLD_GH=1 run) || fail "old gh: install failed: $out"
case "$out" in *"too old to verify"*) ;; *) fail "old gh: no warning: $out" ;; esac
[ -x "$tmp/home/bin/mu" ] || fail "old gh: mu not installed"

rm -rf "${tmp:?}/home"
if out=$(BAD_ATTESTATION=1 run); then fail "bad attestation: installed: $out"; fi
case "$out" in *"does not verify; not installing"*) ;; *) fail "bad attestation: wrong error: $out" ;; esac
[ ! -e "$tmp/home/bin/mu" ] || fail "bad attestation: mu installed"
echo "install.test: ok"
