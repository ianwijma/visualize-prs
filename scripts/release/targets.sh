#!/usr/bin/env bash
# Sourced by the release scripts: the build targets and the release file names.
# Keep TARGETS in sync with the `package` matrix in .github/workflows/release.yml and with `asset_name` in src/update.rs
# (installed copies of vpr download exactly these names).
TARGETS=(
  x86_64-unknown-linux-musl
  aarch64-unknown-linux-musl
  x86_64-apple-darwin
  aarch64-apple-darwin
  x86_64-pc-windows-msvc
)

# asset_name <version> <target>  ->  vpr-<version>-<target>.tar.gz (.zip for Windows)
asset_name() {
  if [[ "$2" == *windows* ]]; then echo "vpr-$1-$2.zip"; else echo "vpr-$1-$2.tar.gz"; fi
}
