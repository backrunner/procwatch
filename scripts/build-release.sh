#!/usr/bin/env bash
set -euo pipefail

version="${1:?version required}"
target="${2:?target required}"
archive="${3:?archive extension required}"
binary="target/${target}/release/procwatch"
dist="dist"
name="procwatch-v${version}-${target}"

mkdir -p "$dist/$name"
if [[ "$target" == *windows* ]]; then
  cp "${binary}.exe" "$dist/$name/procwatch.exe"
else
  cp "$binary" "$dist/$name/procwatch"
fi
cp LICENSE README.md "$dist/$name/"

asset_root="$dist/$name/lib/procwatch"
mkdir -p "$asset_root/node-support" "$asset_root/cluster-shim"
for asset in config-loader.js package-json.js protocol.js; do
  source="packages/node-support/dist/$asset"
  if [[ ! -f "$source" ]]; then
    echo "missing runtime asset: $source" >&2
    exit 1
  fi
  cp "$source" "$asset_root/node-support/"
done
cluster_shim="packages/cluster-shim/dist/index.js"
if [[ ! -f "$cluster_shim" ]]; then
  echo "missing runtime asset: $cluster_shim" >&2
  exit 1
fi
cp "$cluster_shim" "$asset_root/cluster-shim/"

if [[ "$archive" == "zip" ]]; then
  if command -v zip >/dev/null 2>&1; then
    (cd "$dist" && zip -r "${name}.zip" "$name")
  else
    powershell -NoProfile -Command \
      "Compress-Archive -Path '${dist}/${name}' -DestinationPath '${dist}/${name}.zip' -Force"
  fi
else
  (cd "$dist" && tar -czf "${name}.tar.gz" "$name")
fi
rm -rf "${dist:?}/${name:?}"
