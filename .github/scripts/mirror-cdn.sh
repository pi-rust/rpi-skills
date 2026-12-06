#!/usr/bin/env bash
set -euo pipefail

version=${1:?release version required}
dist=${2:?asset directory required}
if [[ ! $version =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo 'Invalid release version' >&2
  exit 1
fi

missing=()
[[ -n ${RPI_RUSTFS_ENDPOINT:-} ]] || missing+=(RPI_RUSTFS_ENDPOINT)
[[ -n ${RPI_RUSTFS_BUCKET:-} ]] || missing+=(RPI_RUSTFS_BUCKET)
[[ -n ${AWS_ACCESS_KEY_ID:-} ]] || missing+=(RPI_RUSTFS_ACCESS_KEY)
[[ -n ${AWS_SECRET_ACCESS_KEY:-} ]] || missing+=(RPI_RUSTFS_SECRET_KEY)
if (( ${#missing[@]} )); then
  echo "::error::Missing RustFS Actions secrets: ${missing[*]}"
  exit 1
fi

base=${RPI_CDN_BASE_URL%/}
if [[ ! $base =~ ^https://[^/?#@[:space:]]+(/[^?#[:space:]]*)?$ ]]; then
  echo 'RPI_CDN_BASE_URL must be an HTTPS URL without credentials, query or fragment' >&2
  exit 1
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/rpi-cdn.XXXXXX")
trap 'rm -rf "$work"' EXIT
prefix="rpi-skills/releases/$version"
s3=(aws --endpoint-url "$RPI_RUSTFS_ENDPOINT" --no-cli-pager s3api)
manifest_names=$(jq -er --arg version "$version" '
  select(.tag == $version and (.zones | length > 0))
  | .zones[].manifest
  | if type == "string" and test("^[a-z][a-z0-9]*(-[a-z0-9]+)*\\.json$") and . != "index.json"
    then . else error("Invalid domain manifest filename") end
' "$dist/index.json")
archives=()
manifests=()
while IFS= read -r manifest; do
  path="$dist/$manifest"
  asset=$(jq -er --arg manifest "$manifest" --arg version "${version#v}" '
    select(.name + ".json" == $manifest and .version == $version
           and .asset == (.name + "-" + $version + ".zip")) | .asset
  ' "$path")
  test -f "$dist/$asset"
  archives+=("$dist/$asset")
  manifests+=("$path")
done <<< "$manifest_names"

for path in "${archives[@]}" "${manifests[@]}" "$dist/index.json"; do
  name=${path##*/}
  key="$prefix/$name"
  expected=$(sha256sum "$path" | cut -d ' ' -f 1)
  size=$(wc -c < "$path")
  if "${s3[@]}" head-object --bucket "$RPI_RUSTFS_BUCKET" --key "$key" \
    > "$work/head.json" 2> "$work/head.err"; then
    if ! jq -e --arg expected "$expected" --argjson size "$size" \
      '.ContentLength == $size and .Metadata.sha256 == $expected' "$work/head.json" >/dev/null; then
      echo "::error::Published CDN object differs from this release: $key"
      exit 1
    fi
    echo "Preserving $key"
  else
    if ! grep -Eqi 'NoSuchKey|\(404\)|status code: 404' "$work/head.err"; then
      echo "::error::Unable to inspect RustFS object: $key"
      exit 1
    fi
    if [[ $name == *.json ]]; then
      type=application/json
      cache='public,max-age=60,s-maxage=60,must-revalidate'
    else
      type=application/zip
      cache='public,max-age=31536000,immutable'
    fi
    "${s3[@]}" put-object --bucket "$RPI_RUSTFS_BUCKET" --key "$key" --body "$path" \
      --content-type "$type" --cache-control "$cache" --metadata "sha256=$expected" >/dev/null
  fi
  curl --fail --silent --show-error --location --retry 4 --retry-all-errors \
    --connect-timeout 10 --max-time 30 "$base/$key" -o "$work/asset"
  actual=$(sha256sum "$work/asset" | cut -d ' ' -f 1)
  if [[ $actual != "$expected" ]]; then
    echo "::error::Public CDN checksum mismatch: $key"
    exit 1
  fi
  echo "Verified public CDN asset: $name"
done

if [[ -n ${GITHUB_STEP_SUMMARY:-} ]]; then
  printf 'CDN 索引 [index.json](%s/%s/index.json)\n' "$base" "$prefix" >> "$GITHUB_STEP_SUMMARY"
fi
