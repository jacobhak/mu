#!/usr/bin/env bash
# Publishes offload's base image for this repository: the CI runner image plus two disjoint layers holding the
# checkout's target/ and cargo's registry and git caches at their absolute paths:
#   1. deps layer (offload-base/mu:deps-<arch>): cargo's registry and git caches plus third-party crates under
#      target/debug/build/. Reused across merges when the base image, toolchain, config and Cargo manifests match.
#   2. workspace layer (offload-base/mu:main-<arch>): workspace crates and top-level binaries under target/.
# A job that runs in that image starts as an incremental build from main, and offload nodes only pull the smaller
# workspace layer on normal merges. Run from main's CI after the checks, in the checkout they ran in; REGISTRY names
# the registry (no scheme) that holds arc-mu-runner and offload-base/mu. Each architecture's CI job publishes
# offload-base/mu:main-<arch>, and `publish-offload-base.sh index` makes the multi-arch main from them. A replaced
# manifest is deleted so the registry's daily garbage collection can free its blobs.
set -euo pipefail

: "${REGISTRY:?REGISTRY is not set}"
: "${GITHUB_WORKSPACE:?GITHUB_WORKSPACE is not set}"
cargo_home=${CARGO_HOME:-$HOME/.cargo}

crane_version=v0.22.1
# The base is per architecture too: the arm64 runner image carries an -arm64 suffix.
case $(uname -m) in
  x86_64) crane_arch=x86_64 arch=amd64 suffix="" crane_sha256=0ab7a1d6932a213aed964ce97666c3077fe691c8606413674a8b3e0b9ec4cda0 ;;
  aarch64 | arm64) crane_arch=arm64 arch=arm64 suffix=-arm64 crane_sha256=898c0cff975f898a33e8c4580bdafb0e7c02c7faa33374e946762f97c4ab7110 ;;
  *) echo "publish-offload-base: unsupported architecture $(uname -m)" >&2; exit 1 ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

if [ -n "${CRANE_BIN:-}" ]; then
  crane=$CRANE_BIN
else
  curl -fsSL -o "$work/crane.tar.gz" \
    "https://github.com/google/go-containerregistry/releases/download/$crane_version/go-containerregistry_Linux_$crane_arch.tar.gz"
  echo "$crane_sha256  $work/crane.tar.gz" | sha256sum --check --quiet
  tar -C "$work" -xzf "$work/crane.tar.gz" crane
  crane=$work/crane
fi

image=$REGISTRY/offload-base/mu

if [ "${1:-}" = index ]; then
  old_index=$("$crane" digest "$image:main" || true)
  old_children=()
  if [ -n "$old_index" ]; then
    # An index lists its children; a plain manifest (the amd64-only main of before) is its own.
    children=$("$crane" manifest "$image:main" | jq -r '.manifests[]?.digest')
    if [ -n "$children" ]; then
      while IFS= read -r c; do old_children+=("$c"); done <<<"$children"
    else
      old_children=("$old_index")
    fi
  fi

  args=() new_children=()
  for a in amd64 arm64; do
    if d=$("$crane" digest "$image:main-$a" 2>/dev/null); then
      args+=(-m "$image@$d")
      new_children+=("$d")
    fi
  done
  [ "${#args[@]}" -gt 0 ] || { echo "publish-offload-base: no per-arch base to index" >&2; exit 1; }

  "$crane" index append "${args[@]}" -t "$image:main"
  new_index=$("$crane" digest "$image:main")

  if [ -n "$old_index" ] && [ "$old_index" != "$new_index" ]; then
    # A single-manifest main is also its own child, and may be one of the new children.
    case " ${new_children[*]} " in *" $old_index "*) ;; *) "$crane" delete "$image@$old_index" ;; esac
  fi
  for c in ${old_children[@]+"${old_children[@]}"}; do
    [ "$c" != "$old_index" ] || continue
    case " ${new_children[*]} " in *" $c "*) ;; *) "$crane" delete "$image@$c" || true ;; esac
  done
  exit 0
fi

sha256_stdin() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum | awk '{print $1}'
  else
    shasum -a 256 | awk '{print $1}'
  fi
}

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

prewarm_gui=${MU_OFFLOAD_PREWARM_GUI:-0}
[ "$arch" = amd64 ] || prewarm_gui=0

base=$REGISTRY/arc-mu-runner$suffix@$("$crane" digest "$REGISTRY/arc-mu-runner$suffix:latest")

deps_key=$(
  {
    printf 'v3\ngui=%s\n%s\n%s\n' "$prewarm_gui" "$base" "$GITHUB_WORKSPACE"
    git -C "$GITHUB_WORKSPACE" ls-files '*Cargo.toml' '*Cargo.lock' rust-toolchain.toml .cargo/config.toml | LC_ALL=C sort | while IFS= read -r f; do
      [ -f "$GITHUB_WORKSPACE/$f" ] || continue
      printf '%s %s\n' "$f" "$(sha256_file "$GITHUB_WORKSPACE/$f")"
    done
  } | sha256_stdin
)

deps_tag=$image:deps-$arch
cached_key=$("$crane" config "$deps_tag" 2>/dev/null | jq -r '.config.Labels["org.mu.deps-key"] // empty' || true)
deps_hit=0
if [ -n "$cached_key" ] && [ "$cached_key" = "$deps_key" ]; then
  deps_hit=1
elif [ "$prewarm_gui" = "1" ]; then
  # Pre-compile mu-gui's third-party deps (GPUI/wgpu/wayland) once per deps-key miss so gui-linux
  # and `offload run -p mu-gui` start with warm deps.
  echo "publish-offload-base: pre-warming mu-gui deps for $deps_tag"
  if [ -n "${MU_OFFLOAD_PREWARM_GUI_CMD:-}" ]; then
    (cd "$GITHUB_WORKSPACE" && bash -c "$MU_OFFLOAD_PREWARM_GUI_CMD")
  else
    (cd "$GITHUB_WORKSPACE" && cargo test -p mu-gui --features shots --locked --no-run)
  fi
fi

if [ -n "${MU_OFFLOAD_WORKSPACE_CRATES:-}" ]; then
  ws_crates=$MU_OFFLOAD_WORKSPACE_CRATES
else
  ws_crates=$(
    {
      cargo metadata --no-deps --format-version=1 --offline | jq -r '.packages[].name'
      if [ -f "$GITHUB_WORKSPACE/plugins/mcp-http/Cargo.toml" ]; then
        cargo metadata --manifest-path "$GITHUB_WORKSPACE/plugins/mcp-http/Cargo.toml" --no-deps --format-version=1 --offline | jq -r '.packages[].name'
      fi
      if [ -f "$GITHUB_WORKSPACE/ios/rust/Cargo.toml" ]; then
        cargo metadata --manifest-path "$GITHUB_WORKSPACE/ios/rust/Cargo.toml" --no-deps --format-version=1 --offline | jq -r '.packages[].name'
      fi
    } | LC_ALL=C sort -u
  )
fi

is_ws_crate() {
  local name=$1
  printf '%s\n' "$ws_crates" | grep -Fqx "$name"
}

# target/ goes into the image as a real directory at the checkout path: offload refuses to fetch artifacts
# through a symlink. A checkout from an older image may still link it elsewhere; the layers then store the
# link's directory under the checkout path (tar --transform below).
ws_target=$GITHUB_WORKSPACE/target
target_dir=$ws_target
[ ! -L "$ws_target" ] || target_dir=$(readlink -f "$ws_target")
transform=()
if [ "$target_dir" != "$ws_target" ]; then
  case "$target_dir$ws_target" in *'|'*) echo "publish-offload-base: '|' in $target_dir or $ws_target" >&2; exit 1 ;; esac
  from=$(printf '%s' "${target_dir#/}" | sed 's/[][\\.*^$]/\\&/g')
  to=$(printf '%s' "${ws_target#/}" | sed 's/[\\&]/\\&/g')
  transform=(--transform "s|^$from|$to|")
fi

# Partition target/, registry/ and git/ into two disjoint layers: deps vs workspace.
deps_paths=()
ws_paths=()
for p in "$cargo_home/registry" "$cargo_home/git"; do
  [ -d "$p" ] && deps_paths+=("${p#/}")
done
if [ -d "$target_dir" ]; then
  [ -e "$target_dir/CACHEDIR.TAG" ] && deps_paths+=("${target_dir#/}/CACHEDIR.TAG")
  while IFS= read -r -d '' entry; do
    base_name=$(basename "$entry")
    case "$base_name" in
      debug | CACHEDIR.TAG | tmp) ;;
      *) ws_paths+=("${entry#/}") ;;
    esac
  done < <(find "$target_dir" -mindepth 1 -maxdepth 1 -print0)
  if [ -d "$target_dir/debug" ]; then
    while IFS= read -r -d '' entry; do
      base_name=$(basename "$entry")
      case "$base_name" in
        build | incremental) ;;
        *) ws_paths+=("${entry#/}") ;;
      esac
    done < <(find "$target_dir/debug" -mindepth 1 -maxdepth 1 -print0)
  fi
  if [ -d "$target_dir/debug/build" ]; then
    while IFS= read -r -d '' entry; do
      crate_name=$(basename "$entry")
      if is_ws_crate "$crate_name"; then
        # Keep mu-gui's large workspace artifacts out of the per-merge workspace layer when only pre-warming deps.
        [ "$prewarm_gui" = "1" ] && [ "$crate_name" = "mu-gui" ] && continue
        ws_paths+=("${entry#/}")
      else
        deps_paths+=("${entry#/}")
      fi
    done < <(find "$target_dir/debug/build" -mindepth 1 -maxdepth 1 -print0)
  fi
fi

[ "${#deps_paths[@]}" -gt 0 ] || [ "${#ws_paths[@]}" -gt 0 ] || { echo "publish-offload-base: nothing to publish" >&2; exit 1; }

# The checkout path and its parents below $HOME go in as directory entries of their own, owned by the CI user:
# extracting the layer would create them as root, and a job could not write its checkout there.
dirs=()
d=$GITHUB_WORKSPACE
case $d in "$HOME"/*) while [ "$d" != "$HOME" ]; do dirs=("${d#/}" ${dirs[@]+"${dirs[@]}"}); d=$(dirname "$d"); done ;; esac
for p in "$target_dir" "$target_dir/debug" "$target_dir/debug/build"; do
  [ -d "$p" ] && dirs+=("${p#/}")
done

# Fast parallel gzip when pigz is present; -6 trims ~160 MB off target/ vs -1 for ~12 s extra CPU on main.
compress=(gzip -6)
command -v pigz >/dev/null 2>&1 && compress=(pigz -6)

pack_layer() {
  local out=$1
  shift
  tar -C / --owner="$(id -u)" --group="$(id -g)" --numeric-owner \
    -I "${compress[*]}" -cf "$out" ${transform[@]+"${transform[@]}"} \
    --no-recursion ${dirs[@]+"${dirs[@]}"} --recursion "$@"
  du -h "$out"
}

if [ "$deps_hit" = "1" ]; then
  deps_base=$image@$("$crane" digest "$deps_tag")
  echo "publish-offload-base: reusing deps layer ($deps_tag, key=${deps_key:0:12})"
elif [ "${#deps_paths[@]}" -gt 0 ]; then
  old_deps=$("$crane" digest "$deps_tag" 2>/dev/null || true)
  pack_layer "$work/deps.tar.gz" "${deps_paths[@]}"
  "$crane" append --platform "linux/$arch" --base "$base" -f "$work/deps.tar.gz" -t "$deps_tag"
  unlabeled_deps=$("$crane" digest "$deps_tag")
  "$crane" mutate --label "org.mu.deps-key=$deps_key" -t "$deps_tag" "$deps_tag"
  deps_digest=$("$crane" digest "$deps_tag")
  deps_base=$image@$deps_digest
  if [ -n "$unlabeled_deps" ] && [ "$unlabeled_deps" != "$deps_digest" ]; then
    "$crane" delete "$image@$unlabeled_deps" || true
  fi
  if [ -n "$old_deps" ] && [ "$old_deps" != "$deps_digest" ] && [ "$old_deps" != "$unlabeled_deps" ]; then
    "$crane" delete "$image@$old_deps" || true
  fi
else
  deps_base=$base
fi

old=$("$crane" digest "$image:main-$arch" 2>/dev/null || true)
if [ "${#ws_paths[@]}" -gt 0 ]; then
  pack_layer "$work/workspace.tar.gz" "${ws_paths[@]}"
  "$crane" append --platform "linux/$arch" --base "$deps_base" -f "$work/workspace.tar.gz" -t "$image:main-$arch"
else
  "$crane" copy "$deps_base" "$image:main-$arch"
fi
new=$("$crane" digest "$image:main-$arch")

# The current main index may still list the replaced manifest; the index step deletes it once main moves on.
if [ -n "$old" ] && [ "$old" != "$new" ]; then
  if ! "$crane" manifest "$image:main" 2>/dev/null | jq -r '.manifests[]?.digest' | grep -qx "$old"; then
    "$crane" delete "$image@$old"
  fi
fi
