#!/bin/sh
# install-script template v3
# Canonical installer: only the CONFIG block below is project-specific. Everything outside it is identical in every
# repository (validate.sh diffs it against the template). Do not edit outside the block; change the template instead
# and bump the version marker above.
# Rule for the body: every environment variable may be unset (containers, `env -i`, cron): write ${HOME:-}, ${SHELL:-},
# ${PATH:-}, ${TMPDIR:-/tmp}, never a bare $HOME / $SHELL / $PATH.
set -eu
# pipefail is not POSIX but dash 0.5.12+, bash and zsh have it. Use it where available.
# shellcheck disable=SC3040
(set -o pipefail) 2>/dev/null && set -o pipefail || true

# ==== CONFIG START (project-specific; derive every value from `gh release view --json assets`, never guess) ====
# Installs the latest released vpr from GitHub Releases. Run it again to upgrade.
#
#   curl -fsSL https://raw.githubusercontent.com/ianwijma/visualize-prs/develop/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/ianwijma/visualize-prs/develop/install.sh | sh -s -- --version 1.2.3
#
# Environment: VPR_VERSION, VPR_INSTALL_DIR, VPR_PRE, VPR_NO_MODIFY_PATH, GITHUB_TOKEN (only used for --pre).
# Linux and macOS (x86_64, arm64). Windows: use WSL.
repo="ianwijma/visualize-prs"
bin="vpr"
tag_prefix="v"                 # release tags look like v1.2.3; "" when they have no prefix
sums_name="SHA256SUMS.txt"     # the published checksum file; "" ONLY if the release really has none
version_arg="--version"        # prints "vpr 1.2.3"
identity_pattern='^vpr [0-9]'  # the version output must look like this before a copy on PATH counts as ours
default_dir=".local/bin"       # relative to $HOME, or an absolute path
extra_tools="tar"              # tools extract_archive needs (e.g. "tar", "unzip")
bin_in_archive="$bin"          # path of the binary inside the archive
allow_pre="1"                  # "1" adds --pre (newest release incl. pre-releases, via the rate-limited API)
modify_path="1"                # "1": add the install dir to the shell startup file when it is not on PATH (--no-modify-path opts out)
env_version="${VPR_VERSION:-}"
env_dir="${VPR_INSTALL_DIR:-}"
env_pre="${VPR_PRE:-}"
env_no_path="${VPR_NO_MODIFY_PATH:-}"
usage_extra="Environment: VPR_VERSION, VPR_INSTALL_DIR, VPR_PRE=1, VPR_NO_MODIFY_PATH=1, GITHUB_TOKEN (only used for --pre)"

# asset_name: the release file name for ${os}/${arch}/${version}. os is linux|darwin, arch is x86_64|aarch64.
# Linux builds are musl only (static), so they run on glibc and musl systems alike.
asset_name() {
  case "${os}-${arch}" in
    linux-x86_64) printf '%s\n' "${bin}-${version}-x86_64-unknown-linux-musl.tar.gz" ;;
    linux-aarch64) printf '%s\n' "${bin}-${version}-aarch64-unknown-linux-musl.tar.gz" ;;
    darwin-x86_64) printf '%s\n' "${bin}-${version}-x86_64-apple-darwin.tar.gz" ;;
    darwin-aarch64) printf '%s\n' "${bin}-${version}-aarch64-apple-darwin.tar.gz" ;;
    *) die "${bin} ${version} has no published build for ${os}/${arch}" ;;
  esac
}

# extract_archive <archive> <dir>: unpack so that "<dir>/${bin_in_archive}" exists.
extract_archive() { tar -xzf "$1" -C "$2" "$bin_in_archive"; }

# extra_flag <args...>: handle a project-specific flag. vpr has none beyond the template's.
extra_flag() { return 1; }

# post_install: list the tools vpr drives that are missing here. It works without the optional ones.
post_install() {
  missing=0
  tool gh required "reads GitHub pull requests with your own login" "https://cli.github.com  (then: gh auth login)"
  tool claude required "the AI analysis and review, through your Claude login" "https://claude.com/claude-code"
  tool codex optional "a second AI reviewer next to Claude" "https://github.com/openai/codex"
  tool git optional "open-in-editor and stack detection from a local checkout" "https://git-scm.com/downloads"
  if [ "$missing" -gt 0 ]; then say "Install the missing tools above, then:"; fi
  say "Run:  vpr <pull request URL>"
}

# tool <name> <required|optional> <what for> <where to get it>: reports a tool that is not installed.
tool() {
  if command -v "$1" >/dev/null 2>&1; then return 0; fi
  if [ "$missing" -eq 0 ]; then say ""; say "Not found on this machine:"; fi
  missing=$((missing + 1))
  say "  $1 ($2): $3"
  say "      install: $4"
}
# ==== CONFIG END ====

# The whole script is one function, called on the last line: a download cut off halfway runs nothing.
main() {
  version="$env_version"
  dir="$env_dir"
  pre="$env_pre"
  no_path="$env_no_path"
  dry_run=""
  force=""
  extra_consumed=0
  tmp="" # global on purpose: the cleanup trap reads it when it runs

  while [ $# -gt 0 ]; do
    case "$1" in
      --version) [ $# -ge 2 ] || die "--version needs a value"; version="$2"; shift ;;
      --dir) [ $# -ge 2 ] || die "--dir needs a value"; dir="$2"; shift ;;
      --force) force=1 ;;
      --dry-run) dry_run=1 ;;
      --no-modify-path) no_path=1 ;;
      --pre)
        [ -n "$allow_pre" ] || die "unknown option: $1 (try --help)"
        pre=1
        ;;
      -h | --help) usage; return 0 ;;
      *)
        extra_consumed=0
        extra_flag "$@" || true
        [ "$extra_consumed" -gt 0 ] || die "unknown option: $1 (try --help)"
        shift $((extra_consumed - 1))
        ;;
    esac
    shift
  done

  # An explicit --dir / env always wins. Otherwise upgrade the copy already on PATH, but only when it is proven ours
  # (install receipt, plus identity_pattern when set), so an unrelated program with the same name is never overwritten.
  if [ -z "$dir" ]; then
    dir="$(existing_install_dir)" || dir=""
  fi
  if [ -z "$dir" ]; then
    case "$default_dir" in
      /*) dir="$default_dir" ;;
      *) [ -n "${HOME:-}" ] || die "HOME is not set; pass --dir PATH"; dir="${HOME}/${default_dir}" ;;
    esac
  fi
  case "$dir" in
    /*) ;;
    *) dir="${PWD:-.}/${dir}" ;;
  esac

  need uname
  need mktemp
  for t in $extra_tools; do need "$t"; done
  detect_platform

  if [ -z "$version" ]; then
    if [ -n "$pre" ]; then
      # An explicit pre-release request never falls back to stable: latest_prerelease explains the failure.
      version="$(latest_prerelease)" || exit 1
    else
      version="$(latest_version)" || die "could not find the latest release of ${repo} (does it have a published, non-draft, non-pre-release release?)"
    fi
  fi
  version="${version#"$tag_prefix"}"
  # Only plain version characters: the value ends up in a URL and a file name.
  case "$version" in
    [0-9]*) ;;
    *) die "not a version: ${version}" ;;
  esac
  case "$version" in
    *[!0-9A-Za-z._+-]*) die "not a version: ${version}" ;;
  esac

  asset="$(asset_name)"
  base="https://github.com/${repo}/releases/download/${tag_prefix}${version}"
  say "Installing ${bin} ${version} for ${os}/${arch}"
  if [ -n "$dry_run" ]; then
    say "${base}/${asset}"
    return 0
  fi

  # Compare with what is installed. Unreadable version (old build, binary will not run): just reinstall.
  current=""
  had_old=""
  if [ -f "$dir/$bin" ]; then
    had_old=1
    current="$(installed_version "$dir/$bin")" || current=""
  fi
  if [ -n "$current" ] && [ "$current" = "$version" ] && [ -z "$force" ]; then
    say "${bin} is already up to date (v${version}) at ${dir}/${bin}. Use --force to reinstall."
    return 0
  fi

  # A different program with the same name is on PATH: leave it alone, install to the chosen dir, and say so.
  other="$(command -v "$bin" 2>/dev/null || true)"
  if [ -n "$other" ] && [ "$other" != "$dir/$bin" ]; then
    say "Note: another ${bin} is already on your PATH at ${other} (not installed by this script). It is left alone; this one goes to ${dir}/${bin} and may shadow it, or be shadowed by it."
  fi

  check_install_dir
  tmp="$(mktemp -d "${TMPDIR:-/tmp}/${bin}-install.XXXXXX")" || die "could not create a temporary directory"
  trap cleanup EXIT
  trap 'exit 1' HUP INT TERM

  fetch "${base}/${asset}" "$tmp/$asset" || die "could not download ${base}/${asset} (is there a build of ${version} for ${os}/${arch}?)"

  if [ -n "$sums_name" ]; then
    fetch "${base}/${sums_name}" "$tmp/$sums_name" || die "could not download ${sums_name}"
    want="$(awk -v f="$asset" '{ n = $2; sub(/^\*/, "", n); if (n == f) { print $1; exit } }' "$tmp/$sums_name")"
    [ -n "$want" ] || die "${sums_name} has no entry for ${asset}"
    got="$(sha256_of "$tmp/$asset")"
    [ "$want" = "$got" ] || die "checksum mismatch for ${asset}; nothing was installed"
  else
    say "Warning: this release publishes no checksums, so the download is not verified."
  fi

  mkdir "$tmp/out"
  extract_archive "$tmp/$asset" "$tmp/out"
  src="$tmp/out/$bin_in_archive"
  [ -f "$src" ] || die "${asset} does not contain ${bin_in_archive}"

  # Stage next to the destination (same filesystem), test it, then rename: a failed install never leaves a half-written
  # file. rename(2) over the old file also works while the old binary is running (never write into it in place).
  staged="$dir/.${bin}.new.$$"
  cp "$src" "$staged"
  chmod 755 "$staged"
  # macOS: files fetched with curl are not quarantined, but a browser download of this binary would be. Harmless if absent.
  if [ "$os" = darwin ]; then xattr -d com.apple.quarantine "$staged" >/dev/null 2>&1 || true; fi
  if ! "$staged" "$version_arg" >/dev/null 2>&1; then
    rm -f "$staged"
    die "the downloaded ${bin} does not run on this machine; nothing was installed"
  fi
  # When the binary can report its version it must be the one we meant to install.
  reported="$(installed_version "$staged")" || reported=""
  if [ -n "$reported" ] && [ "$reported" != "$version" ]; then
    rm -f "$staged"
    die "the downloaded ${bin} reports version ${reported}, expected ${version}; nothing was replaced"
  fi
  mv -f "$staged" "$dir/$bin"

  if [ -n "$current" ] && [ "$current" != "$version" ]; then say "${bin} upgraded v${current} -> v${version} at ${dir}/${bin}"
  elif [ -n "$had_old" ]; then say "${bin} reinstalled v${version} at ${dir}/${bin}"
  else say "${bin} installed v${version} at ${dir}/${bin}"; fi
  record_receipt
  case ":${PATH:-}:" in
    *":${dir}:"*) ;;
    *) if [ -n "$modify_path" ] && [ -z "$no_path" ] && [ -n "${HOME:-}" ]; then add_to_path "$dir"; fi ;;
  esac
  post_install
  path_hint
}

usage() {
  say "Usage: install.sh [--version X.Y.Z] [--dir PATH] [--force] [--dry-run]"
  say "  --version X.Y.Z  install exactly this version (default: the latest release)"
  say "  --dir PATH       install into PATH (default: where this installer put it before, else ~/${default_dir})"
  say "  --force          reinstall even when this version is already installed"
  say "  --dry-run        print the download URL and stop"
  if [ -n "$allow_pre" ]; then say "  --pre            install the newest release including pre-releases (GITHUB_TOKEN lifts the API rate limit)"; fi
  if [ -n "$modify_path" ]; then say "  --no-modify-path do not add the install directory to your shell's startup file"; fi
  if [ -n "$usage_extra" ]; then say "$usage_extra"; fi
}

say() { printf '%s\n' "$*"; }
die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "\`$1\` is required but was not found"; }

# $tmp is read when the trap fires, so a quote or space in the path cannot break it.
cleanup() { if [ -n "${tmp:-}" ]; then rm -rf "$tmp"; fi; }

# detect_platform: sets os (linux|darwin) and arch (x86_64|aarch64).
detect_platform() {
  case "$(uname -s)" in
    Linux) os=linux ;;
    Darwin) os=darwin ;;
    MINGW* | MSYS* | CYGWIN*) die "native Windows is not supported. Run this inside WSL: https://learn.microsoft.com/windows/wsl/install" ;;
    *) die "unsupported system: $(uname -s). Supported: Linux and macOS (Windows: WSL)." ;;
  esac
  case "$(uname -m)" in
    x86_64 | amd64) arch=x86_64 ;;
    arm64 | aarch64) arch=aarch64 ;;
    *) die "unsupported processor: $(uname -m). Supported: x86_64 and arm64." ;;
  esac
  # An Intel shell running under Rosetta 2 on an Apple silicon Mac reports x86_64. Install the native build.
  if [ "$os" = darwin ] && [ "$arch" = x86_64 ]; then
    if [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]; then arch=aarch64; fi
  fi
  # WSL is Linux here. Pitfalls: /mnt/c is slow and loses the exec bit (check_install_dir), and a Windows binary of the
  # same name earlier on PATH can shadow the install (path_hint).
}

# The install receipt lists every path this installer put a ${bin} at. It is what proves a copy on PATH is ours.
receipt_file() {
  rbase="${XDG_STATE_HOME:-}"
  if [ -z "$rbase" ]; then
    [ -n "${HOME:-}" ] || return 1
    rbase="${HOME}/.local/state"
  fi
  printf '%s\n' "${rbase}/${bin}-install/receipt"
}

record_receipt() {
  rfile="$(receipt_file)" || return 0
  if [ -f "$rfile" ] && grep -qxF -- "$dir/$bin" "$rfile"; then return 0; fi
  { mkdir -p "${rfile%/*}" && printf '%s\n' "$dir/$bin" >> "$rfile"; } 2>/dev/null || true
}

# existing_install_dir: prints the folder of the ${bin} on PATH when it is proven ours: listed in the install receipt,
# a regular file (not a symlink: Homebrew and friends link), in a folder we can write to, and, when identity_pattern is
# set, its version output matches. Anything else (danobi/prr vs ianwijma/prr, a package-manager copy) fails, so the
# default dir is used and path_hint warns about the other copy.
existing_install_dir() {
  found="$(command -v "$bin" 2>/dev/null)" || return 1
  case "$found" in
    /*) ;;
    *) return 1 ;;
  esac
  [ -f "$found" ] && [ ! -L "$found" ] || return 1
  rfile="$(receipt_file)" || return 1
  [ -f "$rfile" ] && grep -qxF -- "$found" "$rfile" || return 1
  if [ -n "$identity_pattern" ]; then
    said="$("$found" "$version_arg" 2>/dev/null)" || return 1
    printf '%s\n' "$said" | grep -E -- "$identity_pattern" >/dev/null || return 1 # no -q: it races with pipefail
  fi
  edir="${found%/*}"
  [ -n "$edir" ] && [ -w "$edir" ] || return 1
  printf '%s\n' "$edir"
}

# installed_version <file>: the version that binary reports, e.g. "0.1.1"; fails when it cannot be read.
installed_version() {
  out="$("$1" "$version_arg" 2>/dev/null)" || return 1
  v="$(printf '%s\n' "$out" | sed -n 's/^[^0-9]*\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*[0-9A-Za-z.+-]*\).*/\1/p' | head -n 1)"
  [ -n "$v" ] || return 1
  printf '%s\n' "$v"
}

check_install_dir() {
  case "$dir" in
    /mnt/[a-z]/*) say "Warning: ${dir} is on a Windows drive (WSL). Linux binaries there can be slow or lose their executable bit. Prefer a path under your Linux home." ;;
  esac
  mkdir -p "$dir" 2>/dev/null || die "cannot create ${dir}. Pass --dir PATH to a folder you can write to."
  [ -w "$dir" ] || die "${dir} is not writable. Pass --dir PATH to a folder you can write to (no sudo needed for ~/.local/bin)."
}

# add_to_path <dir>: appends one PATH line to the startup file of the user's shell, once. Needs HOME.
add_to_path() {
  ap_dir="$1"
  ap_shell="${SHELL:-}"
  ap_shell="${ap_shell##*/}"
  # Only the "$HOME/" prefix (or HOME itself) becomes $HOME; /home/ian2/bin must stay as it is when HOME=/home/ian.
  ap_shown="$ap_dir"
  if [ "$HOME" != "/" ]; then
    # shellcheck disable=SC2016 # the literal text $HOME is wanted, it is written to the startup file
    case "$ap_dir" in
      "$HOME") ap_shown='$HOME' ;;
      "${HOME%/}"/*) ap_shown="\$HOME/${ap_dir#"${HOME%/}"/}" ;;
    esac
  fi
  ap_line="export PATH=\"${ap_shown}:\$PATH\""
  ap_now="export PATH=\"${ap_dir}:\$PATH\""
  case "$ap_shell" in
    zsh) ap_rc="${ZDOTDIR:-$HOME}/.zshrc" ;;
    bash)
      ap_rc="$HOME/.bashrc"
      # macOS terminals start bash as a login shell, which reads ~/.bash_profile instead.
      if [ -f "$HOME/.bash_profile" ]; then
        if [ "$os" = darwin ] || [ ! -f "$ap_rc" ]; then ap_rc="$HOME/.bash_profile"; fi
      fi
      ;;
    fish)
      ap_rc="${XDG_CONFIG_HOME:-$HOME/.config}/fish/config.fish"
      ap_line="fish_add_path \"${ap_shown}\""
      ap_now="fish_add_path \"${ap_dir}\""
      ;;
    *) ap_rc="$HOME/.profile" ;;
  esac
  if [ -f "$ap_rc" ] && grep -qF -- "$ap_line" "$ap_rc"; then
    say "${ap_dir} is already set up in ${ap_rc}. Open a new terminal to use ${bin}."
  elif mkdir -p "${ap_rc%/*}" 2>/dev/null && printf '\n# Added by the %s installer\n%s\n' "$bin" "$ap_line" >> "$ap_rc"; then
    say "Added ${ap_dir} to your PATH in ${ap_rc}."
    say "Open a new terminal, or run this now:  ${ap_now}"
  else
    # PATH stays as it is, so the PATH hint that follows prints the line to add by hand.
    say "Could not write ${ap_rc}."
    return 0
  fi
  # New terminals now have the directory first on PATH. Use the same PATH for the checks that follow.
  PATH="${ap_dir}:${PATH:-}"
}

path_hint() {
  case ":${PATH:-}:" in
    *":${dir}:"*) ;;
    *) say "${dir} is not on your PATH. Add this to your shell startup file:  export PATH=\"${dir}:\$PATH\"" ;;
  esac
  # command -v can return a different copy first (another program, an older install, or a Windows .exe via WSL's PATH).
  found="$(command -v "$bin" 2>/dev/null || true)"
  if [ -n "$found" ] && [ "$found" != "$dir/$bin" ]; then
    say "Note: another ${bin} is first on your PATH: ${found}. It was left alone. Run ${dir}/${bin}, or put ${dir} earlier in PATH."
  fi
}

# fetch <url> <file>: https only, TLS 1.2+, retries. curl first, wget as fallback.
fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --tlsv1.2 \
      --retry 3 --retry-delay 1 --output "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget --quiet --https-only --tries=3 --output-document="$2" "$1"
  else
    die "curl or wget is required"
  fi
}

# latest_version: newest full release, read from the github.com /releases/latest redirect (no API, no rate limit).
# It lands on .../releases/tag/<tag>; with no full release it lands on .../releases and we fail.
latest_version() {
  url="https://github.com/${repo}/releases/latest"
  if command -v curl >/dev/null 2>&1; then
    final="$(curl --fail --silent --show-error --location --head --proto '=https' --proto-redir '=https' --tlsv1.2 \
      --retry 3 --retry-delay 1 --output /dev/null --write-out '%{url_effective}' "$url")" || return 1
  elif command -v wget >/dev/null 2>&1; then
    final="$(wget --spider --server-response --max-redirect=0 --https-only "$url" 2>&1 | sed -n 's/^ *[Ll]ocation: *//p' | head -n 1 | tr -d '\r')" || true
  else
    die "curl or wget is required"
  fi
  case "$final" in
    */releases/tag/*) tag="${final##*/releases/tag/}" ;;
    *) return 1 ;;
  esac
  [ -n "$tag" ] || return 1
  printf '%s\n' "${tag#"$tag_prefix"}"
}

# latest_prerelease: newest version including pre-releases (--pre). Only the API lists them, and it allows 60 anonymous
# requests an hour per IP (403 after). GITHUB_TOKEN, when set, goes to api.github.com only. On any failure it explains
# and fails: the caller stops, it never installs stable instead.
latest_prerelease() {
  api="https://api.github.com/repos/${repo}/releases?per_page=30"
  status=""
  json=""
  if command -v curl >/dev/null 2>&1; then
    set -- --header 'Accept: application/vnd.github+json' --header "User-Agent: ${bin}-install"
    if [ -n "${GITHUB_TOKEN:-}" ]; then set -- "$@" --header "Authorization: Bearer ${GITHUB_TOKEN}"; fi
    out="$(curl --silent --location --proto '=https' --proto-redir '=https' --tlsv1.2 --retry 3 --retry-delay 1 "$@" \
      --write-out '\n%{http_code}' "$api" 2>/dev/null)" || out=""
    status="$(printf '%s\n' "$out" | tail -n 1)"
    json="$(printf '%s\n' "$out" | sed '$d')"
  elif command -v wget >/dev/null 2>&1; then
    set -- --header='Accept: application/vnd.github+json'
    if [ -n "${GITHUB_TOKEN:-}" ]; then set -- "$@" --header="Authorization: Bearer ${GITHUB_TOKEN}"; fi
    if json="$(wget --quiet --https-only --tries=3 "$@" --output-document=- "$api" 2>/dev/null)"; then status=200; fi
  fi
  case "$status" in
    200) ;;
    403 | 429)
      printf '%s\n' "install.sh: GitHub's API rate limit was hit while listing releases for --pre. Wait an hour, set GITHUB_TOKEN, or pass --version X.Y.Z. Nothing was installed." >&2
      return 1
      ;;
    *)
      printf '%s\n' "install.sh: could not list the releases of ${repo} for --pre (HTTP ${status:-none}). If you are rate limited, set GITHUB_TOKEN; or pass --version X.Y.Z. Nothing was installed." >&2
      return 1
      ;;
  esac
  # Tags look like v1.2.3 or v1.2.3-rc.0: take the highest version, not the most recently created one.
  newest="$(printf '%s\n' "$json" | tr ',' '\n' | sed -n "s/.*\"tag_name\": *\"${tag_prefix}\\([0-9][^\"]*\\)\".*/\\1/p" | sort_versions | tail -n 1)"
  if [ -z "$newest" ]; then
    printf '%s\n' "install.sh: no release found for ${repo}. Nothing was installed." >&2
    return 1
  fi
  printf '%s\n' "$newest"
}

# sort_versions: semver lines ascending, a pre-release before its release (1.3.0-rc.1 < 1.3.0). Not `sort -V`: BSD sort on
# macOS orders 1.3.0-rc.1 after 1.3.0. A zero-padded key built in awk and a plain C-locale sort work everywhere.
sort_versions() {
  awk '{ v = $0; core = v; pre = ""; i = index(v, "-"); if (i) { core = substr(v, 1, i - 1); pre = substr(v, i + 1) }
         split(core, p, "."); key = sprintf("%09d.%09d.%09d", p[1], p[2], p[3])
         if (pre == "") key = key " 1"
         else { n = split(pre, ids, "."); o = ""
                for (j = 1; j <= n; j++) o = o "." (ids[j] ~ /^[0-9]+$/ ? sprintf("0%09d", ids[j]) : "1" ids[j])
                key = key " 0" o }
         print key "\t" v }' | LC_ALL=C sort -t "$(printf '\t')" -k1,1 | awk -F '\t' '{ print $2 }'
}

# sha256_of <file>: sha256sum on Linux, shasum on macOS, openssl as a last resort.
sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{ print $1 }'
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | awk '{ print $1 }'
  elif command -v openssl >/dev/null 2>&1; then openssl dgst -sha256 -r "$1" | awk '{ print $1 }'
  else die "sha256sum, shasum or openssl is required to verify the download"; fi
}

main "$@"
