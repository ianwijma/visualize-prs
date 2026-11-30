#!/usr/bin/env bash
# Release workflow, `release` job: checks that the `package` jobs made every expected archive (downloaded into dist/),
# writes dist/SHA256SUMS.txt (`sha256sum` format, one `<hex>  <name>` line per file) and lists the files in the job summary.
#
# Environment:
#   VERSION              the version being released (file names contain it)
#   TAG                  the release tag, for the summary
#   GITHUB_STEP_SUMMARY  set by GitHub Actions
set -euo pipefail

: "${VERSION:?}" "${TAG:?}"
summary="${GITHUB_STEP_SUMMARY:-/dev/stdout}"
cd "$(dirname "$0")/../.."
# shellcheck source=scripts/release/targets.sh
source scripts/release/targets.sh
cd dist

expected=()
for t in "${TARGETS[@]}"; do expected+=("$(asset_name "$VERSION" "$t")"); done

missing=()
for f in "${expected[@]}"; do [[ -f "$f" ]] || missing+=("$f"); done
if (( ${#missing[@]} )); then
  echo "::error::Missing in dist/: ${missing[*]} (found: $(ls -A | tr '\n' ' '))"
  exit 1
fi

sha256sum "${expected[@]}" > SHA256SUMS.txt
cat SHA256SUMS.txt

{
  echo "## Packaged ${TAG}"
  echo
  echo '```'
  ls -lh "${expected[@]}" SHA256SUMS.txt
  echo '```'
} >> "$summary"
