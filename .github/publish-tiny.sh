#!/usr/bin/env bash
set -euo pipefail

tag=$(python3 .github/release-version.py)
test "$(git rev-parse HEAD)" = "$GITHUB_SHA"
(
  cd dist
  archives=(tny-darwin-arm64.tar.gz tny-linux-aarch64.tar.gz tny-linux-x86_64.tar.gz)
  for archive in "${archives[@]}"; do
    tar -tzf "$archive" tny tny-ui share/doc/tny/NOTICES share/tny/tny.lua >/dev/null
  done
  sha256sum "${archives[@]}" > SHA256SUMS
  sha256sum --check SHA256SUMS
)

# A patch between explicit version bumps needs matching manifests on the tag.
# Keep main untouched. On retry require the same tree and original merge.
git add Cargo.toml Cargo.lock release.json
target=$GITHUB_SHA
if git rev-parse --verify --quiet "refs/tags/$tag" >/dev/null; then
  target=$(git rev-parse "refs/tags/$tag^{commit}")
  test "$(git rev-parse "$target^{tree}")" = "$(git write-tree)"
  if [[ "$target" != "$GITHUB_SHA" ]]; then
    test "$(git rev-parse "$target^")" = "$GITHUB_SHA"
  fi
else
  if ! git diff --cached --quiet; then
    target=$(git commit-tree "$(git write-tree)" -p "$GITHUB_SHA" -m "Release Tiny $tag")
  fi
  git tag "$tag" "$target"
  git push origin "refs/tags/$tag"
fi

assets=(dist/tny-{darwin-arm64,linux-aarch64,linux-x86_64}.tar.gz dist/SHA256SUMS)
if draft=$(gh release view "$tag" --json isDraft --jq .isDraft); then
  if [[ "$draft" == false ]]; then
    echo "$tag is already published"
    exit 0
  fi
  gh release upload "$tag" "${assets[@]}" --clobber
else
  gh release create "$tag" --verify-tag --draft --title "tny $tag" --generate-notes \
    --notes "Run \`nix run github:$GITHUB_REPOSITORY/$tag\` or download the native archive for your platform and verify it against \`SHA256SUMS\`." \
    "${assets[@]}"
fi
# A slower earlier build must never displace a newer version.
newest=$(git tag --list 'v*' | grep -Ex 'v[0-9]+\.[0-9]+\.[0-9]+' | sort -V | tail -1)
latest=false
if [[ "$newest" == "$tag" ]]; then latest=true; fi
gh release edit "$tag" --draft=false --latest="$latest"
