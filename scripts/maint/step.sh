#!/usr/bin/env bash
# Local operations available to the maint agent. No publishing or issue handling here.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
: "${RUN:?run via scripts/maint/run.sh}" "${BASE:?}" "${MODE:?}"
step=${1:?missing step}
case "$MODE:$step" in nightly:baseline|nightly:bump|nightly:verify|digest:digest) ;; *) exit 2 ;; esac
out="$RUN/$step"
mkdir "$out"

check() {
  local rc=0
  git rev-parse HEAD > "$out/commit"
  "$here/check.sh" "$PWD" "$out" || rc=$?
  echo "$rc" > "$out/status"
  return "$rc"
}

latest() {
  local tag
  tag=$(GH_CONFIG_DIR="$MAINT_GH_CONFIG" gh release view -R "$1" --json tagName -q .tagName)
  [[ $tag =~ ^v[0-9]+(\.[0-9]+)+$ ]] || return 1
  echo "${tag#v}"
}

# Keep the pin if the release feed lags behind it.
target() {
  local version
  if [ -n "$3" ]; then echo "$3"; return; fi
  version=$(latest "$2") || return 1
  printf '%s\n' "$1" "$version" | sort -V | tail -1
}

pin() { sed -n "s/^$1 = \"\(.*\)\"/\1/p" upstream.toml; }
apply_bump() {
  local rc=0
  "$here/bump.sh" "$PWD" "${args[@]}" > "$out/bump.log" 2>&1 || rc=$?
  case "$rc" in
    0) ;;
    75) echo waiting-release | tee "$out/skip"; exit 0 ;;
    76)
      git add -A
      git commit -qm 'Record unresolved dependency pin'
      git rev-parse HEAD > "$out/commit"
      echo 'bump FAILED' | tee "$out/check.txt"
      echo 1 > "$out/status"
      exit 1 ;;
    *) echo "bump failed; see $out/bump.log"; exit "$rc" ;;
  esac
}

case "$step" in
  baseline)
    test "$(git rev-parse HEAD)" = "$BASE"
    test -z "$(git status --porcelain)"
    check ;;
  digest)
    from=$(cat "$MAINT/digest-last")
    to=$(latest "$OMP_REPO")
    echo "omp $from -> $to"
    if [ "$from" != "$to" ]; then "$here/material.sh" "$from" "$to" "$RUN/material"; fi
    echo "$to" > "$out/version" ;;
  bump)
    test "$(cat "$RUN/baseline/status")" = 0
    test "$(git rev-parse HEAD)" = "$BASE"
    test -z "$(git status --porcelain)"
    omp=$(pin omp); pi=$(pin pi)
    new=$(target "$omp" "$OMP_REPO" "${MU_MAINT_FORCE_LATEST:-}")
    new_pi=$(target "$pi" earendil-works/pi "${MU_MAINT_FORCE_LATEST_PI:-}")
    [[ $new =~ ^[0-9]+(\.[0-9]+)+$ && $new_pi =~ ^[0-9]+(\.[0-9]+)+$ ]]
    echo "omp $omp -> $new; pi $pi -> $new_pi"
    args=(- -); title=()
    if [ "$omp" != "$new" ]; then args[0]=$new; title+=("oh-my-pi to v$new"); fi
    if [ "$pi" != "$new_pi" ]; then args[1]=$new_pi; title+=("pi to v$new_pi"); fi
    if [ "${#title[@]}" = 0 ]; then echo current | tee "$out/skip"; exit 0; fi
    pr=$(GH_CONFIG_DIR="$MAINT_GH_CONFIG" gh pr list -R "$REPO" --head maint/omp-bump --state open --json number -q '.[0].number')
    if [ -n "$pr" ]; then
      pins=$(git show origin/maint/omp-bump:upstream.toml)
      if grep -Fqx "omp = \"$new\"" <<< "$pins" && grep -Fqx "pi = \"$new_pi\"" <<< "$pins"; then
        echo "already open: #$pr" | tee "$out/skip"; exit 0
      fi
    fi
    echo "$pr" > "$out/pr"
    echo "Bump ${title[0]}${title[1]:+ and ${title[1]}}" > "$out/title"
    printf '%s\n' "${args[@]}" > "$out/args"
    GH_CONFIG_DIR="$MAINT_GH_CONFIG" "$here/material.sh" "$omp" "$new" "$RUN/material" "$pi" "$new_pi"
    apply_bump
    git add -A
    git commit -q -F "$out/title"
    check ;;
  verify)
    source_dir="$RUN/baseline"
    if [ -d "$RUN/bump" ]; then source_dir="$RUN/bump"; fi
    test -f "$source_dir/status"
    test -n "$(git status --porcelain)"
    if grep -qx 'bump FAILED' "$source_dir/check.txt"; then
      mapfile -t args < "$source_dir/args"
      apply_bump
    fi
    git add -A
    git diff --cached --quiet -- .github
    if "$here/test-only.sh" "$PWD" 2> "$out/test-only.log"; then touch "$out/test-only"; fi
    git commit -qm 'Apply maintenance fix'
    check ;;
esac
