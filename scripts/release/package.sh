#!/usr/bin/env bash
# Release workflow, `package` job: builds vpr for TARGET and writes dist/vpr-<VERSION>-<TARGET>.tar.gz (.zip on Windows)
# holding the binary, README.md and the licence file if the repository has one.
#
# Environment:
#   VERSION   the version being released (the checkout already has it in Cargo.toml)
#   TARGET    a Rust target triple from scripts/release/targets.sh
set -euo pipefail

: "${VERSION:?}" "${TARGET:?}"
cd "$(dirname "$0")/../.."
# shellcheck source=scripts/release/targets.sh
source scripts/release/targets.sh

cargo build --release --locked --target "$TARGET"

exe=vpr
[[ "$TARGET" == *windows* ]] && exe=vpr.exe
stage="$(mktemp -d)"
cp "target/${TARGET}/release/${exe}" "$stage/"
cp README.md "$stage/"
for f in LICENSE LICENSE.md LICENSE.txt; do
  if [[ -f "$f" ]]; then cp "$f" "$stage/"; fi
done

name="$(asset_name "$VERSION" "$TARGET")"
mkdir -p dist
out="$PWD/dist/${name}"
rm -f "$out"
if [[ "$TARGET" == *windows* ]]; then
  # Git Bash's tar cannot write zip: use 7-Zip (preinstalled on the Windows runners).
  (cd "$stage" && 7z a -tzip -bd "$out" ./* >/dev/null)
else
  # macOS tar would add AppleDouble `._*` entries for extended attributes; the updater accepts only the expected names.
  export COPYFILE_DISABLE=1
  (cd "$stage" && tar -czf "$out" -- *)
fi

# The updater unpacks only these entries and refuses anything else: check here that the archive is acceptable.
if [[ "$TARGET" == *windows* ]]; then
  list="$(7z l -ba -slt "$out" | sed -n 's/^Path = //p')"
else
  list="$(tar -tzf "$out")"
fi
echo "$list"
while IFS= read -r entry; do
  case "$entry" in
    "$exe" | README.md | LICENSE | LICENSE.md | LICENSE.txt) ;;
    *) echo "::error::Unexpected entry in ${name}: ${entry}"; exit 1 ;;
  esac
done <<< "$list"
grep -qx "$exe" <<< "$list" || { echo "::error::${name} does not contain ${exe}"; exit 1; }

# The binary must report the version being released (the updater checks this before it installs a download).
# A cross-built target (x86_64 macOS on an arm64 runner) may not run here: that is a warning, not a failure.
case "$TARGET" in
  x86_64-*) arch=x86_64 ;;
  aarch64-*) arch=aarch64 ;;
esac
host="$(uname -m)"; [[ "$host" == arm64 ]] && host=aarch64
if said="$("$stage/${exe}" --version 2>&1)"; then
  [[ "$said" == "vpr ${VERSION}" ]] || { echo "::error::${exe} says '${said}', expected 'vpr ${VERSION}'"; exit 1; }
  echo "ok: ${said}"
elif [[ "$arch" == "$host" ]]; then
  echo "::error::The built ${exe} does not run: ${said}"; exit 1
else
  echo "::warning::Could not run the ${TARGET} binary on this ${host} runner; skipped the version check."
fi
ls -l "$out"
