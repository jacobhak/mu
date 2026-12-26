#!/usr/bin/env bash
# Installs mu (binaries, plugins) under $MU_HOME (default ~/.mu).
# Usage: install.sh [--tag <tag>] [--from-source <dir>] [--skip-if-dev] [--with-omp] [--with-pi] [--gui]
#   --gui       also install the desktop app: /Applications/mu.app on macOS, $MU_HOME/bin/mu-gui plus a mu-gui.desktop
#               entry on Linux. The app's own `mu` is the one it starts agents with. Once installed, every later run
#               (so `mu update`) keeps it current.
#   --with-omp  also install the pinned omp CLI (about 300 MB) as $MU_HOME/bin/omp, which the gateway plugin runs for
#               providers that have no API key in mu. An omp already installed there is kept up to date without it.
#   --with-pi   also install the pinned pi CLI (about 130 MB) as $MU_HOME/bin/pi, which the gateway-pi plugin runs
#               (choose it with `[gateway] plugin = "gateway-pi"`). A pi already installed there is kept up to date without it.
set -euo pipefail
REPO=jacobhak/mu
tag="" src="" skip_dev=0 with_omp=0 with_pi=0 gui=0
while [ $# -gt 0 ]; do
  case "$1" in
    --tag) tag="${2:?--tag needs a value}"; shift 2 ;;
    --from-source) src="$(cd "${2:?--from-source needs a dir}" && pwd)"; shift 2 ;;
    --skip-if-dev) skip_dev=1; shift ;;
    --with-omp) with_omp=1; shift ;;
    --with-pi) with_pi=1; shift ;;
    --gui) gui=1; shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

link=1
[ -n "${MU_HOME:-}" ] && link=0
home="${MU_HOME:-$HOME/.mu}"
# Where macOS keeps the desktop app; scripts/install.test.sh points it at a temp dir.
apps="${MU_APPLICATIONS_DIR:-/Applications}"

# The desktop app: asked for, or kept current once present.
want_gui=$gui
if [ "$want_gui" = 0 ]; then
  if [ "$(uname -s)" = Darwin ]; then
    [ ! -d "$apps/mu.app" ] || want_gui=1
  else
    [ ! -e "$home/bin/mu-gui" ] || want_gui=1
  fi
fi

case "$(uname -s)/$(uname -m)" in
  Linux/x86_64) plat=linux-x64 ;;
  Darwin/arm64) plat=darwin-arm64 ;;
  *) echo "unsupported platform" >&2; exit 1 ;;
esac

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# Public URLs first; a private fork falls back to an authenticated gh.
has_gh() { command -v gh >/dev/null && gh auth status >/dev/null 2>&1; }

# A file's physical path, following symlinks (macOS has no `readlink -f`) and any `..` or symlinked
# directory in the way (`pwd -P`), so two spellings of the same binary compare equal.
resolved_path() {
  local p="$1" t hops=0
  while [ -L "$p" ] && [ "$hops" -lt 40 ]; do
    t="$(readlink "$p")"
    case "$t" in
      /*) p="$t" ;;
      *) p="$(dirname "$p")/$t" ;;
    esac
    hops=$((hops + 1))
  done
  (cd "$(dirname "$p")" 2>/dev/null && printf '%s/%s\n' "$(pwd -P)" "$(basename "$p")")
}

on_path() {
  local rest="${PATH:-}:" dir
  while [ -n "$rest" ]; do
    dir="${rest%%:*}"
    [ "${dir:-.}" -ef "$1" ] && return 0
    rest="${rest#*:}"
  done
  return 1
}

# 1. Source
# build.rs reruns only when git's HEAD or index change, so a build made from an unstaged edit can carry a
# clean-looking sha. The tree is asked here instead, and the answer recorded for `mu update` and --skip-if-dev.
dirty=0
if [ -n "$src" ] && [ -n "$(git -C "$src" status --porcelain --untracked-files=no 2>/dev/null)" ]; then dirty=1; fi
# Runs a command with its output held back: shown (on stderr) only if it fails.
quietly() {
  local log="$tmp/quiet.log"
  "$@" > "$log" 2>&1 || { cat "$log" >&2; return 1; }
}
# Builds the workspace and the mcp-http bridge on an offload build node of this machine's architecture and fetches the
# binaries into $src/target/release. Returns 1, having said why when it matters, if that is not possible: the
# caller then builds here. MU_INSTALL_OFFLOAD=0 never offloads.
build_offloaded() {
  local arch sha b fetch=()
  [ "${MU_INSTALL_OFFLOAD:-1}" != 0 ] && [ -f "$src/offload.toml" ] && command -v offload >/dev/null || return 1
  case "$(uname -s)/$(uname -m)" in
    Linux/x86_64) arch=amd64 ;;
    Linux/aarch64 | Linux/arm64) arch=arm64 ;;
    *) return 1 ;;
  esac
  sha="$(git -C "$src" rev-parse --short=12 HEAD 2>/dev/null)" || return 1
  [ "$dirty" = 0 ] || sha="$sha-dirty"
  for b in mu mu-gateway mu-web mu-mcp-http mu-predict mu-memory; do fetch+=(--fetch "target/release/$b"); done
  [ "$want_gui" = 0 ] || fetch+=(--fetch target/release/mu-gui)
  echo "install: building on an offload node ($arch)"
  # The job's checkout is a snapshot commit, so build.rs gets the sha from MU_BUILD_SHA. Two jobs, as
  # scripts/maint/check.sh: x86_64 nodes peak near their 6 GiB limit at four.
  if (cd "$src" && quietly offload run --os linux --arch "$arch" "${fetch[@]}" -- env CARGO_BUILD_JOBS=2 MU_BUILD_SHA="$sha" \
    sh -c 'cargo build --release --workspace --locked && scripts/build-mcp-http.sh build'); then
    return 0
  fi
  echo "install: the offloaded build failed; building here" >&2
  return 1
}

# Refuses (exit 1) a file in $tmp that does not match the release's SHA256SUMS or whose attestation does not verify.
verify_asset() {
  local f="$1" want got n
  # Refuse to unpack anything that does not match the published checksum.
  want="$(awk -v f="$f" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS" 2>/dev/null | head -1)"
  if command -v sha256sum >/dev/null; then got="$(sha256sum "$tmp/$f" | awk '{print $1}')"
  else got="$(shasum -a 256 "$tmp/$f" | awk '{print $1}')"; fi
  if [ -z "$want" ] || [ "$want" != "$got" ]; then
    echo "install.sh: $f does not match SHA256SUMS (or the release has none); not installing" >&2
    exit 1
  fi
  # The checksum comes from the same release as the tarball, so it catches a bad download and not a
  # replaced release. A build attestation, signed by the release workflow, catches that too; it exists
  # only where the repo supports them, so a tarball without one is checked by its checksum alone.
  if has_gh; then
    n="$(gh api "repos/$REPO/attestations/sha256:$got" -q '.attestations | length' 2>/dev/null || true)"
    if [ "${n:-0}" -gt 0 ] 2>/dev/null; then
      # `gh attestation` arrived in gh 2.49; an older gh cannot verify, which is not a failed verification.
      if ! gh attestation verify --help >/dev/null 2>&1; then
        echo "install: gh is too old to verify build attestations (needs 2.49); checked the checksum only" >&2
      elif ! gh attestation verify "$tmp/$f" -R "$REPO" >/dev/null 2>&1; then
        echo "install.sh: the attestation for $f does not verify; not installing" >&2
        exit 1
      else
        echo "install: build attestation verified"
      fi
    else
      echo "install: no build attestation for this release; checked its checksum only" >&2
    fi
  fi
}

gui_asset=0
if [ -n "$src" ]; then
  if build_offloaded; then
    reldir="$src/target/release"
  else
    echo "install: building here"
    (cd "$src" && quietly sh -c 'cargo build --release --workspace --locked && scripts/build-mcp-http.sh build')
    reldir="${CARGO_TARGET_DIR:-$src/target}/release"
  fi
  . "$src/scripts/lib-layout.sh"
  stage_layout "$src" "$reldir" "$tmp"
else
  if [ -n "$tag" ]; then url="https://github.com/$REPO/releases/download/$tag/mu-$plat.tar.gz"
  else url="https://github.com/$REPO/releases/latest/download/mu-$plat.tar.gz"; fi
  sums_url="${url%/*}/SHA256SUMS"
  if curl -fsSL -o "$tmp/mu-$plat.tar.gz" "$url" 2>/dev/null && curl -fsSL -o "$tmp/SHA256SUMS" "$sums_url" 2>/dev/null; then :
  elif has_gh; then
    gh release download ${tag:+"$tag"} -R "$REPO" -p "mu-$plat.tar.gz" -p SHA256SUMS -D "$tmp" --clobber
  else
    echo "install.sh: could not download $url (a private fork needs an authenticated gh)" >&2
    exit 1
  fi
  verify_asset "mu-$plat.tar.gz"
  if [ "$want_gui" = 1 ]; then
    if curl -fsSL -o "$tmp/mu-gui-$plat.tar.gz" "${url%/*}/mu-gui-$plat.tar.gz" 2>/dev/null; then gui_asset=1
    elif has_gh && gh release download ${tag:+"$tag"} -R "$REPO" -p "mu-gui-$plat.tar.gz" -D "$tmp" --clobber >/dev/null 2>&1; then gui_asset=1
    elif [ "$gui" = 1 ]; then
      echo "install.sh: this release has no desktop app (mu-gui-$plat.tar.gz)" >&2
      exit 1
    else
      echo "install: this release has no desktop app; keeping the installed one"
    fi
    [ "$gui_asset" = 0 ] || verify_asset "mu-gui-$plat.tar.gz"
  fi
  tar -C "$tmp" -xzf "$tmp/mu-$plat.tar.gz"
fi
stage="$tmp/mu"

# 2. Dev-build guard
if [ "$skip_dev" = 1 ] && [ -x "$home/bin/mu" ]; then
  if [ -e "$home/dev-build" ]; then
    echo "install: skipped, installed mu was built from uncommitted changes"
    exit 0
  fi
  sha="$("$home/bin/mu" --version 2>/dev/null | sed -n 's/.*(\([0-9a-f]*\(-dirty\)\{0,1\}\|unknown\)).*/\1/p' | head -1)"
  if [ -n "$sha" ]; then
    dev=0
    case "$sha" in
      unknown | *-dirty) dev=1 ;;
      *)
        if [ -n "$src" ]; then
          git -C "$src" merge-base --is-ancestor "$sha" origin/main 2>/dev/null || dev=1
        else
          # GitHub pretty-prints JSON; only the top-level "status" is indented two spaces (file entries have one too).
          st="$(curl -fsSL "https://api.github.com/repos/$REPO/compare/$sha...main?per_page=1" 2>/dev/null \
            | sed -n 's/^  "status": "\([a-z]*\)".*/\1/p' | head -1 || true)"
          case "$st" in "") has_gh && st="$(gh api "repos/$REPO/compare/$sha...main" -q .status 2>/dev/null || true)" ;; esac
          case "$st" in ahead | identical) ;; *) dev=1 ;; esac
        fi ;;
    esac
    if [ "$dev" = 1 ]; then
      echo "install: skipped, installed mu is a dev build ($sha)"
      exit 0
    fi
  fi
fi

# 3. Install
first_install=0
[ -x "$home/bin/mu" ] || first_install=1
mkdir -p "$home/bin" "$home/plugins"
for b in mu mu-gateway mu-web mu-mcp-http mu-predict mu-memory; do
  [ -e "$stage/bin/$b" ] || { echo "install: this release has no $b"; continue; }
  cp "$stage/bin/$b" "$home/bin/.$b.new"
  mv -f "$home/bin/.$b.new" "$home/bin/$b"
done
# Both gateway plugin manifests ship always: a plugin is inert without its backend, and installing a backend later
# (`mu dependencies install omp`) takes effect in running sessions with no reinstall. Which gateway runs is chosen
# by `[gateway] plugin`, else by the only backend installed under $MU_HOME/bin; a copy elsewhere on PATH is not a choice.
for p in gateway gateway-pi web predict memory; do
  [ -d "$stage/plugins/$p" ] || continue
  # Swap in whole: a half-copied plugin directory is never visible, and the old one is kept on failure.
  dest="${home:?}/plugins/$p"
  rm -rf "$dest.new" "$dest.old"
  cp -R "$stage/plugins/$p" "$dest.new"
  [ -e "$dest" ] && mv "$dest" "$dest.old"
  mv "$dest.new" "$dest"
  rm -rf "$dest.old"
done
if [ "$(readlink "$HOME/.local/bin/mu-remote" 2>/dev/null || true)" = "$home/bin/mu-remote" ]; then
  rm -f "$HOME/.local/bin/mu-remote"
fi
[ -L "$home/bin/mu-remote" ] || rm -f "$home/bin/mu-remote"
# The gateway backends (omp, pi) are downloaded only when asked for (--with-omp, --with-pi) or already installed by
# mu under $MU_HOME/bin, which keeps them current. A link there is someone else's program and is left alone. A failed
# fetch never undoes the core install: a refresh of an installed backend only warns; an explicit request is reported
# and makes the exit status 1 once everything else is in place.
optional_failed=0
optional() {
  local tool="$1" asked="$2" dest="$home/bin/$1" ver
  if [ -L "$dest" ]; then
    echo "install: $dest is a link; leaving $tool alone"
    return 0
  fi
  [ "$asked" = 1 ] || [ -e "$dest" ] || return 0
  ver="$(sed -n "s/^$tool = \"\(.*\)\"/\1/p" "$stage/upstream.toml")"
  if "$stage/scripts/fetch-$tool.sh" "$ver" "$dest"; then return 0; fi
  if [ "$asked" = 1 ]; then
    echo "install: $tool $ver could not be installed (mu itself is); retry with \`mu dependencies install $tool\`" >&2
    optional_failed=1
  else
    echo "install: $tool could not be updated to $ver (kept as it was); retry with \`mu dependencies update $tool\`" >&2
  fi
}
optional omp "$with_omp"
optional pi "$with_pi"
# The memory plugin used to be a Bun daemon; its socket and lock are all it left in $MU_HOME/memory.
rm -f "$home/bin/mu-memory-daemon" "$home/memory/sock" "$home/memory/lock"
rmdir "$home/memory" 2>/dev/null || true

if [ "$dirty" = 1 ]; then
  git -C "$src" rev-parse --short=12 HEAD > "$home/dev-build"
else
  rm -f "$home/dev-build"
fi

# 4. Link
if [ "$link" = 1 ]; then
  mkdir -p "$HOME/.local/bin"
  ln -sfn "$home/bin/mu" "$HOME/.local/bin/mu"
  [ ! -e "$home/bin/mu-gateway" ] || ln -sfn "$home/bin/mu-gateway" "$HOME/.local/bin/mu-gateway"
  path_hint=0
  if ! on_path "$HOME/.local/bin"; then
    echo 'install: ~/.local/bin is not on PATH' >&2
    path_hint=1
  fi
  other="$(command -v mu || true)"
  if [ -n "$other" ] && [ "$(resolved_path "$other")" != "$(resolved_path "$HOME/.local/bin/mu")" ]; then
    echo "another mu shadows ~/.local/bin/mu: $other" >&2
    path_hint=1
  fi
  if [ "$path_hint" = 1 ]; then
    printf '%s\n' "  In this shell, run: export PATH=\"\$HOME/.local/bin:\$PATH\"" \
      "  To keep it, add that line to your shell's startup file." >&2
  fi
fi

# 5. Desktop app
if [ "$want_gui" = 1 ] && { [ -n "$src" ] || [ "$gui_asset" = 1 ]; }; then
  guitar="$tmp/mu-gui-$plat.tar.gz"
  if [ -n "$src" ]; then
    (cd "$src" && CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$src/target}" scripts/package-gui.sh >/dev/null)
    guitar="$src/dist/mu-gui-$plat.tar.gz"
  fi
  mkdir -p "$tmp/gui"
  tar -C "$tmp/gui" -xzf "$guitar"
  case "$(uname -s)" in
    Darwin)
      rm -rf "$apps/mu.app.new"
      cp -R "$tmp/gui/mu.app" "$apps/mu.app.new"
      rm -rf "$apps/mu.app"
      mv "$apps/mu.app.new" "$apps/mu.app"
      echo "installed $apps/mu.app" ;;
    *)
      cp "$tmp/gui/mu-gui/mu-gui" "$home/bin/.mu-gui.new"
      mv -f "$home/bin/.mu-gui.new" "$home/bin/mu-gui"
      if [ -f "$tmp/gui/mu-gui/mu.png" ]; then
        mkdir -p "$HOME/.local/share/icons/hicolor/512x512/apps"
        cp "$tmp/gui/mu-gui/mu.png" "$HOME/.local/share/icons/hicolor/512x512/apps/mu.png"
      fi
      mkdir -p "$HOME/.local/share/applications"
      sed "s|^Exec=.*|Exec=$home/bin/mu-gui|" "$tmp/gui/mu-gui/mu-gui.desktop" > "$HOME/.local/share/applications/mu-gui.desktop"
      echo "installed $home/bin/mu-gui" ;;
  esac
fi

# 6. Report
echo "installed $("$home/bin/mu" --version)"
if [ "$link" = 1 ] && [ "$first_install" = 1 ]; then
  printf '%s\n' "Next: run \`mu doctor\` to check your setup." \
    "To get started, open \`mu\`, then use \`/login\` and \`/model\`." >&2
fi
exit "$optional_failed"
