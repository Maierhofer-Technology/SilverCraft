#!/usr/bin/env bash
# Run in a full checkout before starting any publication builds.
set -euo pipefail

version=$(python3 - <<'PY'
import tomllib
with open("Cargo.toml", "rb") as manifest:
    print(tomllib.load(manifest)["package"]["version"])
PY
)
if [[ "$GITHUB_REPOSITORY" != Maierhofer-Technology/epson-v850 ||
      "$GITHUB_REF_TYPE" != tag || "$GITHUB_REF_NAME" != "v$version" ||
      ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Select the reviewed stable tag v$version in the Epson repository." >&2
  exit 1
fi

if [[ "$(git rev-parse HEAD)" != "$GITHUB_SHA" ||
      "$(git rev-parse --verify "refs/tags/$GITHUB_REF_NAME^{commit}")" != "$GITHUB_SHA" ]] ||
   ! git merge-base --is-ancestor "$GITHUB_SHA" refs/remotes/origin/main; then
  echo "The selected tag must point to the dispatched commit on main." >&2
  exit 1
fi
