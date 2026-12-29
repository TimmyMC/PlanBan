#!/usr/bin/env bash
set -euo pipefail

require_current() {
  trunk=$(gh api "repos/$GITHUB_REPOSITORY/git/ref/heads/trunk" --jq .object.sha)
  [[ $trunk == "$GITHUB_SHA" ]] || exit 0
}

require_current
tag=$PREVIOUS
if [[ -n $VERSION ]]; then
  tag=v$VERSION
  marker=$(python3 .github/release.py draft "$tag")
  if [[ -n $marker ]]; then
    gh release create "$tag" --draft --target "$GITHUB_SHA" --title "Clabby $tag" --notes "$marker" dist/*
    require_current
    gh release edit "$tag" --draft=false --latest
  fi
fi
commit=$GITHUB_SHA

test "$(gh api "repos/$GITHUB_REPOSITORY/releases/tags/$tag" --jq .immutable)" = true
gh release verify "$tag"
gh release download "$tag" --dir published
(
  cd published
  flags=(--repo "$GITHUB_REPOSITORY" --signer-workflow "$GITHUB_REPOSITORY/.github/workflows/build-release.yml"
         --source-ref refs/heads/trunk --source-digest "$commit" --deny-self-hosted-runners)
  for asset in release.json clabby-windows-x64.exe clabby-macos-arm64 clabby-linux-x64; do
    gh attestation verify "$asset" "${flags[@]}" --bundle provenance.jsonl
    if [[ $asset != release.json ]]; then
      gh attestation verify "$asset" "${flags[@]}" --bundle "$asset.sbom.jsonl" --predicate-type https://cyclonedx.org/bom
    fi
  done
)
python3 .github/release.py prune
