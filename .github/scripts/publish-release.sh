#!/usr/bin/env bash
set -euo pipefail
stage=$(mktemp -d)
# Retried builds can have different bytes. Keep assets already attached to a release.
if gh release view "$TAG" --json assets,isDraft > "$stage/release.json"; then
  while IFS= read -r asset; do
    if [[ -f dist/"$asset" ]]; then
      gh release download "$TAG" --pattern "$asset" --dir dist --clobber
    fi
  done < <(jq -r '.assets[].name' "$stage/release.json")
else
  gh release create "$TAG" --verify-tag --draft --title "TwinKey $TAG" --notes ""
  gh release view "$TAG" --json assets,isDraft > "$stage/release.json"
fi
gh api "repos/$GH_REPO/releases/generate-notes" -f tag_name="$TAG" --jq .body > "$stage/changelog.md"
python3 .github/scripts/release-metadata.py --tag "$TAG" --dist dist --repository "$GH_REPO" --changelog "$stage/changelog.md" --notes "$stage/notes.md"
(cd dist && sha256sum --check SHA256SUMS.txt)
for file in dist/*; do
  name=$(basename "$file")
  if jq -e --arg name "$name" '.assets | any(.name == $name)' "$stage/release.json" >/dev/null; then
    if [[ $name == latest.json || $name == SHA256SUMS.txt ]]; then
      gh release download "$TAG" --pattern "$name" --dir "$stage"
      cmp "$file" "$stage/$name"
    fi
  else
    gh release upload "$TAG" "$file"
  fi
done
if jq -e '.isDraft' "$stage/release.json" >/dev/null; then
  gh release edit "$TAG" --notes-file "$stage/notes.md" --draft=false
fi
