#!/usr/bin/env bash
# Computes the minimal set of workspace crates (plus transitive reverse-dependents, excluding mu-gui)
# affected by changes between HEAD^1 and HEAD.
# Prints:
#   ALL          when workspace-wide inputs changed or the diff cannot be computed
#   <crate>...   one crate name per line when scoped to a subset of workspace crates
# Pass --stdin to classify paths from stdin (tests).
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "${1:-}" = "--stdin" ]; then
  changed=$(cat)
else
  changed=$(git diff --no-renames --name-only HEAD^1 HEAD) || changed=''
fi

if [ -z "$changed" ] || ! command -v jq >/dev/null 2>&1; then
  printf 'ALL\n'
  exit 0
fi

# Workspace-wide inputs or root crate (`mu`) changes require the full workspace.
while IFS= read -r f; do
  [ -n "$f" ] || continue
  case "$f" in
    Cargo.toml|Cargo.lock|build.rs|clippy.toml|rust-toolchain.toml|upstream.toml|.cargo/*|\
    src/*|tests/*|scripts/ci-checks.sh|scripts/ci-test-crates.sh|\
    .github/workflows/ci.yml|.github/runner/*)
      printf 'ALL\n'
      exit 0
      ;;
  esac
done <<< "$changed"

metadata=$(cargo metadata --no-deps --format-version=1 --offline)

printf '%s\n' "$changed" | jq -n -R -r --argjson meta "$metadata" '
  [inputs | select(length > 0)] as $files |
  ($meta.workspace_root + "/") as $root |
  ($meta.packages | map({
    name,
    dir: (.manifest_path | sub("/Cargo\\.toml$"; "") | ltrimstr($root)),
    deps: [.dependencies[] | select(.path != null) | .name]
  })) as $pkgs |
  # Map each changed file under crates/ or plugins/ to its owning workspace crate.
  (
    reduce $files[] as $f ({seeds: [], unknown: false};
      if ($f | test("^(crates|plugins)/")) then
        if ($f | test("(^|/)(README|AGENTS)\\.md$|^crates/mu-gui/|^plugins/gateway-pi/|^plugins/remote/scripts/|^plugins/mcp-http/")) then
          .
        else
          ([$pkgs[] | .dir as $d | select($f == $d or ($f | startswith($d + "/"))) | .name]) as $hit |
          if ($hit | length) > 0 then
            .seeds += $hit
          else
            .unknown = true
          end
        end
      else
        .
      end
    )
  ) as $res |
  if $res.unknown then
    "ALL"
  elif ($res.seeds | length) == 0 then
    "ALL"
  else
    # Transitive reverse-dependency closure (excluding mu-gui, checked by gui-checks.sh).
    def close($set):
      ($set + [$pkgs[] | select(.name != "mu-gui") | select((.deps - $set | length) < (.deps | length)) | .name] | unique) as $next |
      if ($next | length) == ($set | length) then $set else close($next) end;
    close($res.seeds | unique) | map(select(. != "mu-gui")) | .[]
  end
'
