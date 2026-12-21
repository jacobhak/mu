#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export TEST_TMP="$tmp" GITHUB_REPOSITORY=test/repo
mkdir -p "$tmp/bin" "$tmp/work/dist"
cat > "$tmp/bin/gh" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
if [ "$1" = api ]; then
  [ "$#" -eq 3 ]
  [ "$2" = --paginate ]
  [ "$3" = 'repos/test/repo/releases?per_page=100' ]
  cat "$TEST_TMP/releases.json"
else
  printf '%s\n' "$*" >> "$TEST_TMP/calls"
  if [ "$2" = upload ] && [ -f "$TEST_TMP/fail-upload" ]; then exit 1; fi
fi
MOCK
chmod +x "$tmp/bin/gh"
printf '#!/usr/bin/env bash\nprintf "20260103\\n"\n' > "$tmp/bin/date"
chmod +x "$tmp/bin/date"
export PATH="$tmp/bin:$PATH"
git init -q --bare "$tmp/remote.git"
git init -q "$tmp/work"
cd "$tmp/work"
git config user.name test
git config user.email test@example.com
git remote add origin "$tmp/remote.git"
printf 'omp = "test"\n' > upstream.toml
git add upstream.toml
GIT_AUTHOR_DATE='2026-01-02T00:00:00Z' GIT_COMMITTER_DATE='2026-01-02T00:00:00Z' git commit -q -m first
first=$(git rev-parse HEAD)
old="mu-20260102-${first:0:7}"
git tag "$old" "$first"
git push -q origin "$old"
printf 'change\n' >> upstream.toml
git commit -qam second
sha=$(git rev-parse HEAD)
tag="mu-20260103-$sha"
printf 'asset\n' > dist/mu-test.tar.gz
printf 'ipa\n' > dist/mu-ios-unsigned.ipa
printf 'checksum\n' > dist/SHA256SUMS
select_release() { "$here/release-nightly.sh" select "$1"; }
release() { jq -n --arg tag "$1" --argjson draft "$2" '[], [{tag_name:$tag,draft:$draft,created_at:"2026-01-01T00:00:00Z",published_at:(if $draft then null else "2026-01-02T00:00:00Z" end)}]' > "$tmp/releases.json"; }
expect() { [ "$1" = "$2" ] || { printf 'expected %s, got %s\n' "$2" "$1" >&2; exit 1; }; }
release "$old" false
expect "$(select_release "$first")" 'build=false'
expect "$(select_release "$sha")" "$(printf 'build=true\ntag=%s' "$tag")"
# A tag without a release is a failed attempt, not a published release.
printf '[]\n' > "$tmp/releases.json"
"$here/release-nightly.sh" tag "$sha"
expect "$(git ls-remote origin "refs/tags/$tag" | cut -f1)" "$sha"
"$here/release-nightly.sh" tag "$sha"
expect "$(select_release "$sha")" "$(printf 'build=true\ntag=%s' "$tag")"
# An old-format draft is reused even on a later date.
release "$old" true
expect "$(select_release "$first")" "$(printf 'build=true\ntag=%s' "$old")"
# Failed upload leaves a draft. A retry uploads again without creating a second release.
printf '[]\n' > "$tmp/releases.json"
touch "$tmp/fail-upload"
if "$here/release-nightly.sh" publish "$sha" "$tag"; then echo 'expected upload failure' >&2; exit 1; fi
release "$tag" true
rm "$tmp/fail-upload"
"$here/release-nightly.sh" publish "$sha" "$tag"
expect "$(select_release "$sha")" "$(printf 'build=true\ntag=%s' "$tag")"
expect "$(jq -Rn '[inputs | select(startswith("release create "))] | length' < "$tmp/calls")" 1
expect "$(jq -Rn '[inputs | select(startswith("release upload "))] | length' < "$tmp/calls")" 2
grep -Fq "release upload $tag dist/mu-test.tar.gz dist/mu-ios-unsigned.ipa dist/SHA256SUMS --clobber" "$tmp/calls"
release "$tag" false
expect "$(select_release "$sha")" 'build=false'
"$here/release-nightly.sh" publish "$sha" "$tag"
expect "$(jq -Rn '[inputs | select(startswith("release upload "))] | length' < "$tmp/calls")" 2
printf 'release-nightly tests passed\n'
