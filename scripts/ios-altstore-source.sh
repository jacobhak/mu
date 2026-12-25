#!/usr/bin/env bash
# Usage:
#   scripts/ios-altstore-source.sh version [tag] [sha]
#     Prints "<CFBundleShortVersionString> <CFBundleVersion>" (YYYY.MM.DD and commit timestamp).
#   scripts/ios-altstore-source.sh generate <sha> <tag> <ipa-path> <out-path>
#     Generates an AltStore / SideStore source JSON pointing at the release's unsigned IPA.
set -euo pipefail

repo_root="${MU_REPO_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"

resolve_version() {
  local tag="${1:-}" sha="${2:-HEAD}"
  local version="${MU_IOS_VERSION:-}" build="${MU_IOS_BUILD:-}"
  if [ -z "$version" ]; then
    if [[ "$tag" =~ ^mu-([0-9]{4})([0-9]{2})([0-9]{2})- ]]; then
      version="${BASH_REMATCH[1]}.${BASH_REMATCH[2]}.${BASH_REMATCH[3]}"
    else
      version=$(TZ=UTC0 git show -s --date=format-local:'%Y.%m.%d' --format=%cd "$sha")
    fi
  fi
  if [ -z "$build" ]; then
    build=$(git show -s --format=%ct "$sha")
  fi
  printf '%s %s\n' "$version" "$build"
}

extract_privacy_json() {
  local plist="$1"
  python3 -c '
import json, plistlib, sys
with open(sys.argv[1], "rb") as f:
    data = plistlib.load(f)
privacy = {k: v for k, v in data.items() if k.endswith("UsageDescription") and isinstance(v, str)}
json.dump(privacy, sys.stdout, sort_keys=True)
' "$plist"
}

extract_pbxproj_value() {
  local pbxproj="$1" key="$2"
  awk -v key="$key" '
    $0 ~ ("^[[:space:]]*" key "[[:space:]]*=") {
      v = $0
      sub(/^.*=[[:space:]]*/, "", v)
      sub(/;[[:space:]]*$/, "", v)
      gsub(/^"|"$/, "", v)
      print v
      exit
    }
  ' "$pbxproj"
}

case "${1:-}" in
  version)
    resolve_version "${2:-}" "${3:-HEAD}"
    ;;
  generate)
    [ "$#" -eq 5 ] || { echo "usage: $0 generate <sha> <tag> <ipa-path> <out-path>" >&2; exit 2; }
    sha="$2"
    tag="$3"
    ipa="$4"
    out="$5"
    [ -f "$ipa" ] || { echo "ios-altstore-source: $ipa is missing" >&2; exit 1; }
    repo="${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}"
    plist="$repo_root/ios/App/Info.plist"
    pbxproj="$repo_root/ios/MuSpike.xcodeproj/project.pbxproj"
    [ -f "$plist" ] || { echo "ios-altstore-source: $plist is missing" >&2; exit 1; }
    [ -f "$pbxproj" ] || { echo "ios-altstore-source: $pbxproj is missing" >&2; exit 1; }

    read -r version build < <(resolve_version "$tag" "$sha")
    bundle_id=$(extract_pbxproj_value "$pbxproj" PRODUCT_BUNDLE_IDENTIFIER)
    min_os=$(extract_pbxproj_value "$pbxproj" IPHONEOS_DEPLOYMENT_TARGET)
    [ -n "$bundle_id" ] || { echo "ios-altstore-source: missing PRODUCT_BUNDLE_IDENTIFIER" >&2; exit 1; }
    [ -n "$min_os" ] || { echo "ios-altstore-source: missing IPHONEOS_DEPLOYMENT_TARGET" >&2; exit 1; }
    privacy_json=$(extract_privacy_json "$plist")
    size=$(wc -c < "$ipa" | tr -d '[:space:]')
    date_iso=$(TZ=UTC0 git show -s --date=format-local:'%Y-%m-%dT%H:%M:%SZ' --format=%cd "$sha")
    iso_date="${version//./-}"
    short_sha=$(git rev-parse --short=7 "$sha")
    owner="${repo%%/*}"
    tag_uri=$(jq -rn --arg tag "$tag" '$tag | @uri')
    icon_url="https://raw.githubusercontent.com/${repo}/${tag_uri}/ios/App/Assets.xcassets/AppIcon.appiconset/mu.png"
    download_url="https://github.com/${repo}/releases/download/${tag_uri}/mu-ios-unsigned.ipa"

    mkdir -p "$(dirname "$out")"
    jq -n \
      --arg owner "$owner" \
      --arg website "https://github.com/${repo}" \
      --arg icon_url "$icon_url" \
      --arg bundle_id "$bundle_id" \
      --arg version "$version" \
      --arg build "$build" \
      --arg marketing "$iso_date ($short_sha)" \
      --arg date "$date_iso" \
      --arg desc "Nightly build $tag" \
      --arg download_url "$download_url" \
      --argjson size "$size" \
      --arg min_os "$min_os" \
      --argjson privacy "$privacy_json" \
      '{
        name: "mu",
        subtitle: "Nightly iOS builds of mu",
        description: "Unsigned nightly iOS builds of mu for SideStore and AltStore.",
        iconURL: $icon_url,
        website: $website,
        featuredApps: [$bundle_id],
        apps: [
          {
            name: "mu",
            bundleIdentifier: $bundle_id,
            developerName: $owner,
            subtitle: "SSH coding agent client for iPhone and iPad",
            localizedDescription: "UIKit client for mu on iPhone and iPad. Connects directly to your SSH hosts to list, open, and drive mu sessions.",
            iconURL: $icon_url,
            category: "developer",
            versions: [
              {
                version: $version,
                buildVersion: $build,
                marketingVersion: $marketing,
                date: $date,
                localizedDescription: $desc,
                downloadURL: $download_url,
                size: $size,
                minOSVersion: $min_os
              }
            ],
            appPermissions: {
              entitlements: [],
              privacy: $privacy
            }
          }
        ],
        news: []
      }' > "$out"
    ;;
  *)
    echo "usage: $0 version [tag] [sha] | generate <sha> <tag> <ipa-path> <out-path>" >&2
    exit 2
    ;;
esac
