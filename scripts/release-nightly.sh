#!/usr/bin/env bash
set -euo pipefail

releases() {
  gh api --paginate --slurp "repos/$GITHUB_REPOSITORY/releases?per_page=100"
}

case "$1" in
  select)
    sha="$2"
    data=$(releases)
    draft=
    rows=$(jq -r '[.[][]] | sort_by(.published_at // .created_at) | reverse | .[] | [.tag_name, (if .draft then "draft" else "published" end)] | @tsv' <<< "$data")
    # Tags are resolved, not inferred from their names: old seven-character tags and
    # annotated tags must work too. A draft or bare tag is not a published release.
    while IFS=$'\t' read -r tag state; do
      [ -n "$tag" ] || continue
      if ! target=$(git rev-parse --verify "refs/tags/$tag^{}" 2> /dev/null); then
        if [ "$state" = draft ]; then continue; fi
        echo "Published release tag $tag is missing" >&2
        exit 1
      fi
      [ "$target" = "$sha" ] || continue
      if [ "$state" = published ]; then
        printf 'build=false\n'
        exit 0
      fi
      if [ -z "$draft" ] && [[ "$tag" =~ ^mu-[0-9]{8}-[0-9a-f]{7,40}$ ]]; then draft="$tag"; fi
    done <<< "$rows"
    tag="$draft"
    if [ -z "$tag" ]; then
      while IFS= read -r candidate; do
        [[ "$candidate" =~ ^mu-[0-9]{8}-[0-9a-f]{7,40}$ ]] || continue
        if [ "$(git rev-parse "refs/tags/$candidate^{}")" = "$sha" ]; then
          tag="$candidate"
          break
        fi
      done < <(git for-each-ref --sort=-refname --format='%(refname:strip=2)' refs/tags)
    fi
    if [ -z "$tag" ]; then
      day=$(date -u +%Y%m%d)
      tag="mu-$day-$sha"
    fi
    printf 'build=true\ntag=%s\n' "$tag"
    ;;
  publish)
    sha="$2"
    tag="$3"
    remote=$(git ls-remote origin "refs/tags/$tag" "refs/tags/$tag^{}")
    if [ -z "$remote" ]; then
      git tag "$tag" "$sha"
      git push origin "refs/tags/$tag"
    else
      git fetch --force origin "refs/tags/$tag:refs/tags/$tag"
    fi
    [ "$(git rev-parse "refs/tags/$tag^{}")" = "$sha" ] || { echo "Tag $tag does not point to the tested commit" >&2; exit 1; }
    data=$(releases)
    state=$(jq -r --arg tag "$tag" '[.[][] | select(.tag_name == $tag)] | first | if . == null then "missing" elif .draft then "draft" else "published" end' <<< "$data")
    if [ "$state" = published ]; then exit 0; fi
    if [ "$state" = missing ]; then
      gh release create "$tag" --draft --title "$tag" \
        --notes "oh-my-pi crates $(git show "$sha:upstream.toml" | sed -n 's/^omp = "\(.*\)"/\1/p')"
    fi
    gh release upload "$tag" dist/*.tar.gz dist/SHA256SUMS --clobber
    gh release edit "$tag" --draft=false
    ;;
  *) echo "usage: $0 select SHA | publish SHA TAG" >&2; exit 2 ;;
esac
