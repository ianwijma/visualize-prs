#!/usr/bin/env bash
# Installs the latest released vpr for this machine.
#
#   curl -fsSL https://raw.githubusercontent.com/ianwijma/visualize-prs/develop/install.sh | bash
#
# Options (after `bash -s --` when piping, or as environment variables):
#   --pre            also consider pre-releases            (VPR_PRE=1)
#   --version X.Y.Z  install exactly this version          (VPR_VERSION=X.Y.Z)
#   --dir PATH       install into PATH, default ~/.local/bin (VPR_INSTALL_DIR=PATH)
#
# It downloads the archive for this platform from the GitHub release, checks it against the release's SHA256SUMS.txt,
# and puts the `vpr` binary in the install directory. Nothing else is changed. Linux and macOS, plus Git Bash on Windows.
set -euo pipefail

# Everything runs from main, called on the last line, so a download that was cut off halfway runs nothing.
main() {
  local repo="ianwijma/visualize-prs"
  local pre="${VPR_PRE:-}" version="${VPR_VERSION:-}" dir="${VPR_INSTALL_DIR:-$HOME/.local/bin}"
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --pre) pre=1 ;;
      --version) version="${2:?--version needs a value}"; shift ;;
      --dir) dir="${2:?--dir needs a value}"; shift ;;
      -h | --help) sed -n '2,12p' "${BASH_SOURCE[0]:-/dev/null}" 2>/dev/null | sed 's/^# \{0,1\}//'; return 0 ;;
      *) die "unknown option: $1" ;;
    esac
    shift
  done
  version="${version#v}"

  need curl
  local os arch target exe=vpr ext=tar.gz
  case "$(uname -s)" in
    Linux) os=unknown-linux-musl ;;
    Darwin) os=apple-darwin ;;
    MINGW* | MSYS* | CYGWIN*) os=pc-windows-msvc; exe=vpr.exe; ext=zip ;;
    *) die "unsupported system: $(uname -s)" ;;
  esac
  case "$(uname -m)" in
    x86_64 | amd64) arch=x86_64 ;;
    arm64 | aarch64) arch=aarch64 ;;
    *) die "unsupported processor: $(uname -m)" ;;
  esac
  target="${arch}-${os}"
  [[ "$target" == aarch64-pc-windows-msvc ]] && target=x86_64-pc-windows-msvc # runs under emulation
  if [[ "$ext" == zip ]]; then need unzip; else need tar; fi

  if [[ -z "$version" ]]; then
    version="$(latest "$repo" "$pre")" || true
    if [[ -z "$version" ]]; then
      if [[ -n "$pre" ]]; then die "no release found for ${repo}"; fi
      die "no stable release found for ${repo} (pre-releases only? run again with --pre)"
    fi
  fi
  [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || die "not a version: ${version}"

  local asset="vpr-${version}-${target}.${ext}"
  local base="https://github.com/${repo}/releases/download/v${version}"
  local tmp
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '$tmp'" EXIT

  say "Downloading vpr ${version} for ${target}"
  fetch "${base}/${asset}" "$tmp/$asset" || die "could not download ${asset} (is there a build of ${version} for ${target}?)"
  fetch "${base}/SHA256SUMS.txt" "$tmp/SHA256SUMS.txt" || die "could not download the checksums"

  local want got
  want="$(awk -v f="$asset" '{ n = $2; sub(/^\*/, "", n); if (n == f) print $1 }' "$tmp/SHA256SUMS.txt" | head -n 1)"
  [[ -n "$want" ]] || die "SHA256SUMS.txt has no entry for ${asset}"
  got="$(sha256 "$tmp/$asset")"
  [[ "$want" == "$got" ]] || die "checksum mismatch for ${asset}; nothing was installed"

  mkdir "$tmp/out"
  if [[ "$ext" == zip ]]; then
    unzip -q "$tmp/$asset" "$exe" -d "$tmp/out"
  else
    tar -xzf "$tmp/$asset" -C "$tmp/out" "$exe"
  fi
  chmod 755 "$tmp/out/$exe"
  local said
  said="$("$tmp/out/$exe" --version 2>/dev/null || true)"
  [[ "$said" == "vpr ${version}" ]] || die "the downloaded vpr does not run here or reports \"${said}\"; nothing was installed"

  mkdir -p "$dir"
  # Copy next to the destination, then rename: an existing vpr is replaced in one step, also while it is running.
  cp "$tmp/out/$exe" "$dir/.$exe.new.$$"
  mv -f "$dir/.$exe.new.$$" "$dir/$exe"

  say "Installed vpr ${version} to ${dir}/${exe}"
  case ":${PATH}:" in
    *":${dir}:"*) ;;
    *) say "Note: ${dir} is not on your PATH. Add it, for example:  export PATH=\"${dir}:\$PATH\"" ;;
  esac
  local missing=()
  command -v gh >/dev/null 2>&1 || missing+=("gh (GitHub PRs)")
  command -v claude >/dev/null 2>&1 || missing+=("claude (the AI analysis)")
  if [[ ${#missing[@]} -gt 0 ]]; then say "vpr also needs these on your PATH: ${missing[*]}"; fi
  say "Run:  vpr <pull request URL>"
}

say() { printf '%s\n' "$*"; }
die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "\`$1\` is required"; }

fetch() { curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 -o "$2" "$1"; }

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | awk '{print $1}'
  else die "\`sha256sum\` or \`shasum\` is required"; fi
}

# latest <repo> <pre>: the newest release version, without the leading v. Stable only unless <pre> is set.
latest() {
  local api="https://api.github.com/repos/$1" json
  if [[ -z "$2" ]]; then
    json="$(curl -fsSL --proto '=https' -H 'Accept: application/vnd.github+json' -H 'User-Agent: vpr-install' "$api/releases/latest" 2>/dev/null)" || return 1
  else
    json="$(curl -fsSL --proto '=https' -H 'Accept: application/vnd.github+json' -H 'User-Agent: vpr-install' "$api/releases?per_page=30" 2>/dev/null)" || return 1
  fi
  # Tags look like v1.2.3 or v1.2.3-rc.0; with --pre take the highest version, not the most recently created one.
  printf '%s' "$json" | grep -oE '"tag_name": *"v[0-9][^"]*"' | sed -E 's/.*"v([^"]*)"/\1/' | sort_versions | tail -n 1
}

# Sorts semver lines ascending; a pre-release sorts before its release (1.3.0-rc.1 < 1.3.0).
sort_versions() {
  awk '{ v = $0; core = v; pre = "~"; i = index(v, "-"); if (i) { core = substr(v, 1, i - 1); pre = substr(v, i + 1) }
         split(core, p, "."); printf "%09d.%09d.%09d %s %s\n", p[1], p[2], p[3], pre, v }' | LC_ALL=C sort -k1,1 -k2,2V | awk '{print $3}'
}

main "$@"
