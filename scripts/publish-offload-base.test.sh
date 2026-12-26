#!/usr/bin/env bash
# Tests scripts/publish-offload-base.sh's two-layer split (deps vs workspace) and deps-layer reuse.
set -euo pipefail

if [ "$(uname -s)" != Linux ]; then
  echo "publish-offload-base.test.sh: skipping on $(uname -s) (Linux-only OCI publisher)"
  exit 0
fi

script=$(cd "$(dirname "$0")" && pwd)/publish-offload-base.sh
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT

state=$root/state
mkdir -p "$state/tags" "$state/labels" "$state/layers"
log=$root/crane.log

# Fake crane that records invocations, stores tags/digests/labels and copies appended tarballs.
cat > "$root/fake-crane" <<'CRANE'
#!/usr/bin/env bash
set -euo pipefail
state=${FAKE_CRANE_STATE:?}
log=${FAKE_CRANE_LOG:?}
printf '%s\n' "$*" >> "$log"

tag_file() { printf '%s/tags/%s' "$state" "$(printf '%s' "$1" | tr '/:@' '___')"; }
label_file() { printf '%s/labels/%s' "$state" "$(printf '%s' "$1" | tr '/:@' '___')"; }
next_digest() {
  local n=0
  [ -f "$state/seq" ] && n=$(cat "$state/seq")
  n=$((n + 1))
  printf '%s' "$n" > "$state/seq"
  printf 'sha256:%064x' "$n"
}

cmd=$1; shift
case "$cmd" in
  digest)
    ref=$1
    f=$(tag_file "$ref")
    [ -f "$f" ] || exit 1
    cat "$f"
    ;;
  config)
    ref=$1
    lf=$(label_file "$ref")
    if [ -f "$lf" ]; then
      key=$(cat "$lf")
      printf '{"config":{"Labels":{"org.mu.deps-key":"%s"}}}\n' "$key"
    else
      exit 1
    fi
    ;;
  manifest)
    printf '{"manifests":[]}\n'
    ;;
  append)
    base="" layer="" tag=""
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --platform) shift 2 ;;
        --base|-b) base=$2; shift 2 ;;
        -f|--new_layer) layer=$2; shift 2 ;;
        -t|--new_tag) tag=$2; shift 2 ;;
        *) shift ;;
      esac
    done
    d=$(next_digest)
    printf '%s\n' "$d" > "$(tag_file "$tag")"
    cp "$layer" "$state/layers/$(printf '%s' "$d" | tr ':' '_').tar.gz"
    printf '%s\n' "$base" > "$state/layers/$(printf '%s' "$d" | tr ':' '_').base"
    ;;
  mutate)
    label="" tag="" src=""
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --label|-l) label=$2; shift 2 ;;
        -t|--tag) tag=$2; shift 2 ;;
        *) src=$1; shift ;;
      esac
    done
    d=$(next_digest)
    printf '%s\n' "$d" > "$(tag_file "$tag")"
    val=${label#org.mu.deps-key=}
    printf '%s\n' "$val" > "$(label_file "$tag")"
    ;;
  delete)
    printf 'deleted %s\n' "$1" >> "$state/deleted.log"
    ;;
  *)
    echo "fake-crane: unexpected subcommand: $cmd" >&2
    exit 2
    ;;
esac
CRANE
chmod +x "$root/fake-crane"

# Seed the runner base image digest.
arch=amd64 suffix=""
case $(uname -m) in
  aarch64 | arm64) arch=arm64 suffix=-arm64 ;;
esac
base_ref="reg.test/arc-mu-runner$suffix:latest"
printf 'sha256:%064x\n' 999 > "$state/tags/$(printf '%s' "$base_ref" | tr '/:@' '___')"

# Create a minimal git workspace + cargo home under $root/home.
home=$root/home
ws=$home/work/mu
cargo_home=$home/.cargo
mkdir -p \
  "$ws/.cargo" \
  "$ws/target/debug/build/mu/h1/out" \
  "$ws/target/debug/build/serde/h2/out" \
  "$cargo_home/registry/src/serde" \
  "$cargo_home/git/db/omp"

printf '[package]\nname = "mu"\n' > "$ws/Cargo.toml"
printf 'version = 4\n' > "$ws/Cargo.lock"
printf '[toolchain]\nchannel = "nightly"\n' > "$ws/rust-toolchain.toml"
printf '[build]\nfingerprint = "content"\n' > "$ws/.cargo/config.toml"
printf 'Signature: 8a477f597d28d172789f06886806bc55\n' > "$ws/target/CACHEDIR.TAG"
printf 'mu-bin' > "$ws/target/debug/mu"
printf 'lock' > "$ws/target/debug/.cargo-lock"
printf 'mu-rlib' > "$ws/target/debug/build/mu/h1/out/libmu.rlib"
printf 'serde-rlib' > "$ws/target/debug/build/serde/h2/out/libserde.rlib"
printf 'serde-src' > "$cargo_home/registry/src/serde/lib.rs"
printf 'git-obj' > "$cargo_home/git/db/omp/HEAD"

git -C "$ws" init -q
git -C "$ws" config user.email test@example.com
git -C "$ws" config user.name Test
git -C "$ws" add Cargo.toml Cargo.lock rust-toolchain.toml .cargo/config.toml
git -C "$ws" commit -q -m init

run_publish() {
  HOME="$home" \
  CARGO_HOME="$cargo_home" \
  GITHUB_WORKSPACE="$ws" \
  REGISTRY="reg.test" \
  CRANE_BIN="$root/fake-crane" \
  FAKE_CRANE_STATE="$state" \
  FAKE_CRANE_LOG="$log" \
  MU_OFFLOAD_WORKSPACE_CRATES="mu" \
  "$script"
}

fail() { echo "FAIL: $*" >&2; exit 1; }

# 1. Cold publish: builds both deps and workspace layers.
run_publish >/dev/null

deps_digest_1=$(cat "$state/tags/$(printf 'reg.test/offload-base/mu:deps-%s' "$arch" | tr '/:@' '___')")
main_digest_1=$(cat "$state/tags/$(printf 'reg.test/offload-base/mu:main-%s' "$arch" | tr '/:@' '___')")
# Deps layer was digest 1 (unlabeled), mutated to digest 2; workspace layer was digest 3.
deps_tar="$state/layers/sha256_$(printf '%064x' 1).tar.gz"
ws_tar="$state/layers/$(printf '%s' "$main_digest_1" | tr ':' '_').tar.gz"

deps_list=$(tar -tzf "$deps_tar")
ws_list=$(tar -tzf "$ws_tar")

prebuilt=$ws/target
printf '%s\n' "$deps_list" | grep -Fq "${cargo_home#/}/registry/src/serde/lib.rs" || fail "deps layer missing registry"
printf '%s\n' "$deps_list" | grep -Fq "${cargo_home#/}/git/db/omp/HEAD" || fail "deps layer missing git"
printf '%s\n' "$deps_list" | grep -Fq "${prebuilt#/}/debug/build/serde/h2/out/libserde.rlib" || fail "deps layer missing third-party crate"
printf '%s\n' "$deps_list" | grep -Fq "${prebuilt#/}/debug/build/mu" && fail "deps layer must not contain workspace crate"
printf '%s\n' "$deps_list" | grep -Fq "${prebuilt#/}/debug/mu" && fail "deps layer must not contain workspace binary"

tar -tvzf "$ws_tar" | grep -c '^l' >/dev/null && fail "workspace layer must not contain a symlink"
printf '%s\n' "$ws_list" | grep -Fq "${prebuilt#/}/debug/build/mu/h1/out/libmu.rlib" || fail "workspace layer missing workspace crate"
printf '%s\n' "$ws_list" | grep -Fq "${prebuilt#/}/debug/mu" || fail "workspace layer missing workspace binary"
printf '%s\n' "$ws_list" | grep -Fq "${prebuilt#/}/debug/.cargo-lock" || fail "workspace layer missing dotfile"
printf '%s\n' "$ws_list" | grep -Fq "${prebuilt#/}/debug/build/serde" && fail "workspace layer must not contain third-party crate"
printf '%s\n' "$ws_list" | grep -Fq "${cargo_home#/}/registry" && fail "workspace layer must not contain registry"
if [ ! -d "$ws/target" ] || [ -L "$ws/target" ]; then fail "publishing must leave $ws/target a real directory"; fi

ws_base_1=$(cat "$state/layers/$(printf '%s' "$main_digest_1" | tr ':' '_').base")
[ "$ws_base_1" = "reg.test/offload-base/mu@$deps_digest_1" ] || fail "main-$arch base ($ws_base_1) != deps-$arch ($deps_digest_1)"

# 2. Warm publish: deps unchanged -> reuses deps-$arch, only appends workspace layer.
: > "$log"
printf 'mu-bin-v2' > "$ws/target/debug/mu"
run_publish >/dev/null

deps_digest_2=$(cat "$state/tags/$(printf 'reg.test/offload-base/mu:deps-%s' "$arch" | tr '/:@' '___')")
main_digest_2=$(cat "$state/tags/$(printf 'reg.test/offload-base/mu:main-%s' "$arch" | tr '/:@' '___')")
[ "$deps_digest_2" = "$deps_digest_1" ] || fail "expected deps-$arch reuse on warm publish"
[ "$main_digest_2" != "$main_digest_1" ] || fail "expected new main-$arch digest on warm publish"
[ "$(grep -c '^append ' "$log")" -eq 1 ] || fail "expected exactly 1 crane append on warm publish"
grep -q '^mutate ' "$log" && fail "expected no crane mutate on warm publish"
grep -Fq "deleted reg.test/offload-base/mu@$main_digest_1" "$state/deleted.log" || fail "old main-$arch not deleted"

# 3. Deps change: Cargo.lock changes -> rebuilds deps-$arch and deletes old deps-$arch.
: > "$log"
printf 'version = 4\n# changed\n' > "$ws/Cargo.lock"
run_publish >/dev/null

deps_digest_3=$(cat "$state/tags/$(printf 'reg.test/offload-base/mu:deps-%s' "$arch" | tr '/:@' '___')")
[ "$deps_digest_3" != "$deps_digest_2" ] || fail "expected new deps-$arch digest after Cargo.lock change"
[ "$(grep -c '^append ' "$log")" -eq 2 ] || fail "expected 2 crane appends when deps change"
grep -Fq "deleted reg.test/offload-base/mu@$deps_digest_2" "$state/deleted.log" || fail "old deps-$arch not deleted"

# 4. GUI pre-warm: MU_OFFLOAD_PREWARM_GUI=1 runs pre-warm hook on deps miss, puts third-party crate in
#    deps layer, keeps mu-gui out of workspace layer, and skips pre-warm on warm deps reuse.
if [ "$arch" = amd64 ]; then
  : > "$log"
  prewarm_count=$root/prewarm.count
  printf '0\n' > "$prewarm_count"
  prewarm_cmd="n=\$(cat '$prewarm_count'); printf '%s\n' \"\$((n + 1))\" > '$prewarm_count'; mkdir -p target/debug/build/gpui-dep/h3/out target/debug/build/mu-gui/h4/out; printf 'gpui-rlib' > target/debug/build/gpui-dep/h3/out/libgpui.rlib; printf 'gui-bin' > target/debug/build/mu-gui/h4/out/mu-gui"

  MU_OFFLOAD_WORKSPACE_CRATES=$'mu\nmu-gui' \
    MU_OFFLOAD_PREWARM_GUI=1 \
    MU_OFFLOAD_PREWARM_GUI_CMD="$prewarm_cmd" \
    run_publish >/dev/null

  [ "$(cat "$prewarm_count")" -eq 1 ] || fail "expected prewarm hook to run once on deps miss"
  deps_digest_4=$(cat "$state/tags/$(printf 'reg.test/offload-base/mu:deps-%s' "$arch" | tr '/:@' '___')")
  main_digest_4=$(cat "$state/tags/$(printf 'reg.test/offload-base/mu:main-%s' "$arch" | tr '/:@' '___')")
  # Look up the latest deps tarball (just before mutate bumped the seq).
  deps_seq_4=$((16#${deps_digest_4#sha256:} - 1))
  deps_tar_4="$state/layers/sha256_$(printf '%064x' "$deps_seq_4").tar.gz"
  ws_tar_4="$state/layers/$(printf '%s' "$main_digest_4" | tr ':' '_').tar.gz"

  # List first: grep -q exiting early would fail tar with EPIPE under pipefail.
  deps_list_4=$(tar -tzf "$deps_tar_4")
  ws_list_4=$(tar -tzf "$ws_tar_4")
  printf '%s\n' "$deps_list_4" | grep -Fq "${prebuilt#/}/debug/build/gpui-dep/h3/out/libgpui.rlib" || fail "deps layer missing prewarmed gpui-dep"
  printf '%s\n' "$ws_list_4" | grep -Fq "${prebuilt#/}/debug/build/mu-gui" && fail "workspace layer should exclude mu-gui when prewarming GUI deps"

  # Warm publish with same deps_key: prewarm hook must NOT run again.
  MU_OFFLOAD_WORKSPACE_CRATES=$'mu\nmu-gui' \
    MU_OFFLOAD_PREWARM_GUI=1 \
    MU_OFFLOAD_PREWARM_GUI_CMD="$prewarm_cmd" \
    run_publish >/dev/null

  [ "$(cat "$prewarm_count")" -eq 1 ] || fail "expected prewarm hook to be skipped on deps reuse"
fi

# 5. A checkout whose target/ links elsewhere (an older image) publishes it as a real target/ in the checkout.
: > "$log"
mv "$ws/target" "$home/.mu-prebuilt-target"
ln -s "$home/.mu-prebuilt-target" "$ws/target"
mkdir -p "$home/.mu-prebuilt-target/debug/deps"
ln "$home/.mu-prebuilt-target/debug/mu" "$home/.mu-prebuilt-target/debug/deps/mu-h5"
printf 'version = 4\n# changed again\n' > "$ws/Cargo.lock"
run_publish >/dev/null
main_digest_5=$(cat "$state/tags/$(printf 'reg.test/offload-base/mu:main-%s' "$arch" | tr '/:@' '___')")
deps_digest_5=$(cat "$state/tags/$(printf 'reg.test/offload-base/mu:deps-%s' "$arch" | tr '/:@' '___')")
deps_tar_5="$state/layers/sha256_$(printf '%064x' $((16#${deps_digest_5#sha256:} - 1))).tar.gz"
ws_list_5=$(tar -tvzf "$state/layers/$(printf '%s' "$main_digest_5" | tr ':' '_').tar.gz")
printf '%s\n' "$ws_list_5" | grep -Fq " ${ws#/}/target/debug/mu" || fail "linked target/ not stored under the checkout"
printf '%s\n' "$ws_list_5" | grep -Fq '.mu-prebuilt-target' && fail "workspace layer must not keep the link's directory"
printf '%s\n' "$ws_list_5" | grep -q '^l' && fail "workspace layer must not contain a symlink"
for d in target target/debug; do
  printf '%s\n' "$ws_list_5" | grep -q "^d.* $(id -u)/$(id -g) .* ${ws#/}/$d/\$" || fail "workspace layer missing CI-owned $d/ entry"
done
x=$root/extract5
mkdir -p "$x"
tar -C "$x" -xzf "$state/layers/$(printf '%s' "$main_digest_5" | tr ':' '_').tar.gz"
[ "$x/$ws/target/debug/mu" -ef "$x/$ws/target/debug/deps/mu-h5" ] || fail "hardlink not restored under the checkout"
deps_list_5=$(tar -tzf "$deps_tar_5")
printf '%s\n' "$deps_list_5" | grep -Fq "${ws#/}/target/debug/build/serde/h2/out/libserde.rlib" || fail "linked target/ deps not stored under the checkout"

echo "publish-offload-base.test.sh: ok"
