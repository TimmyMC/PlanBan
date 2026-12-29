#!/bin/sh
(
set -eu
case "$(uname -sm)" in
  'Darwin arm64') asset=clabby-macos-arm64 ;;
  'Linux x86_64') asset=clabby-linux-x64 ;;
  *) echo "Requires Apple Silicon macOS or x64 Linux" >&2; exit 1 ;;
esac
repo=TimmyMC/PlanBan
url=${CLABBY_RELEASE_URL:-https://github.com/$repo/releases/latest/download}
bin=${CLABBY_INSTALL_DIR:-$HOME/.local/bin}
mkdir -p "$bin"
tmp=$(mktemp -d "$bin/.clabby.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
download() { curl -fsSL "$url/$1" -o "$tmp/$1"; }
download release.json
download "$asset"
if command -v gh >/dev/null && gh auth status --hostname github.com >/dev/null 2>&1; then
  download provenance.jsonl
  for file in release.json "$asset"; do
    gh attestation verify "$tmp/$file" --bundle "$tmp/provenance.jsonl" --repo "$repo" \
      --signer-workflow "$repo/.github/workflows/build-release.yml" --source-ref refs/heads/trunk \
      --deny-self-hosted-runners
  done
fi
expected=$(awk -F '"' -v key="$asset" '$2 == key {print $4}' "$tmp/release.json")
if command -v sha256sum >/dev/null; then
  actual=$(sha256sum < "$tmp/$asset")
else
  actual=$(shasum -a 256 < "$tmp/$asset")
fi
[ "${actual%% *}" = "$expected" ] || { echo "Checksum mismatch" >&2; exit 1; }
chmod 755 "$tmp/$asset"
mv -f "$tmp/$asset" "$bin/clabby"
case ":$PATH:" in
  *":$bin:"*) ;;
  *)
    if [ -z "${CLABBY_INSTALL_DIR:-}" ]; then
      case "${SHELL:-}" in
        */zsh) profile=$HOME/.zshrc ;;
        */bash) profile=$HOME/.bashrc ;;
        *) profile=$HOME/.profile ;;
      esac
      line='export PATH="$HOME/.local/bin:$PATH"'
      grep -Fqx "$line" "$profile" 2>/dev/null || printf '\n%s\n' "$line" >> "$profile"
      echo "Restart your shell to use clabby."
    fi ;;
esac
echo "Installed $bin/clabby"
)
