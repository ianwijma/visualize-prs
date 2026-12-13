#!/bin/sh
# install-script template v2
# Canonical installer: only the CONFIG block below is project-specific. Everything outside it is identical in every
# repository (validate.sh diffs it against the template). Do not edit outside the block; change the template instead
# and bump the version marker above.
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
default_dir=".local/bin"       # relative to $HOME, or an absolute path
extra_tools="tar"              # tools extract_archive needs (e.g. "tar", "unzip")
bin_in_archive="$bin"          # path of the binary inside the archive
env_version="${VPR_VERSION:-}"
env_dir="${VPR_INSTALL_DIR:-}"
pre="${VPR_PRE:-}"
no_path="${VPR_NO_MODIFY_PATH:-}"
usage_extra="  --pre            also consider pre-releases (VPR_PRE=1)
  --no-modify-path do not add the install directory to your shell's startup file (VPR_NO_MODIFY_PATH=1)
Environment: VPR_VERSION, VPR_INSTALL_DIR, GITHUB_TOKEN (only used for --pre)"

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

# extra_flag <args...>: handle a project-specific flag. On a match set extra_consumed to the number of arguments used
# (1 for a switch, 2 for a flag with a value) and return 0.
extra_flag() {
  case "$1" in
    --pre) pre=1; extra_consumed=1 ;;
    --no-modify-path) no_path=1; extra_consumed=1 ;;
    *) return 1 ;;
  esac
}

# custom_latest: with --pre, the highest version among all releases, pre-releases included. This needs the GitHub API
# (60 anonymous requests an hour per IP address). When it cannot answer, say why and fail, so the default lookup
# (latest stable, no API) is used instead.
custom_latest() {
  [ -n "$pre" ] || return 1
  if ! command -v curl >/dev/null 2>&1; then
    printf '%s\n' "install.sh: --pre needs curl; using the latest stable release instead." >&2
    return 1
  fi
  set -- -H 'Accept: application/vnd.github+json' -H 'User-Agent: vpr-install'
  # The token goes to api.github.com only.
  if [ -n "${GITHUB_TOKEN:-}" ]; then set -- "$@" -H "Authorization: Bearer ${GITHUB_TOKEN}"; fi
  out="$(curl --silent --location --proto '=https' --proto-redir '=https' --tlsv1.2 "$@" \
    --write-out '\n%{http_code}' "https://api.github.com/repos/${repo}/releases?per_page=30" 2>/dev/null)" || out=""
  code="$(printf '%s\n' "$out" | tail -n 1)"
  case "$code" in
    200) ;;
    403 | 429)
      printf '%s\n' "install.sh: GitHub's API rate limit was hit while listing releases for --pre. Wait an hour, set GITHUB_TOKEN, or pass --version X.Y.Z. Using the latest stable release instead." >&2
      return 1
      ;;
    *)
      printf '%s\n' "install.sh: could not list releases for --pre (HTTP ${code:-none}). Using the latest stable release instead." >&2
      return 1
      ;;
  esac
  # Tags look like v1.2.3 or v1.2.3-rc.0: take the highest version, not the most recently created one.
  found_pre="$(printf '%s\n' "$out" | tr ',' '\n' | sed -n 's/.*"tag_name": *"v\([0-9][^"]*\)".*/\1/p' | sort_versions | tail -n 1)"
  [ -n "$found_pre" ] || return 1
  printf '%s\n' "$found_pre"
}

# Sorts semver lines ascending; a pre-release sorts before its release (1.3.0-rc.1 < 1.3.0). Plain C-locale sort on a
# built key, because version sort differs between BSD (macOS) and GNU.
sort_versions() {
  awk '{ v = $0; core = v; pre = ""; i = index(v, "-"); if (i) { core = substr(v, 1, i - 1); pre = substr(v, i + 1) }
         split(core, p, "."); key = sprintf("%09d.%09d.%09d", p[1], p[2], p[3])
         if (pre == "") key = key " 1"
         else { n = split(pre, ids, "."); out = ""
                for (j = 1; j <= n; j++) out = out "." (ids[j] ~ /^[0-9]+$/ ? sprintf("0%09d", ids[j]) : "1" ids[j])
                key = key " 0" out }
         print key "\t" v }' | LC_ALL=C sort -t "$(printf '\t')" -k1,1 | awk -F '\t' '{ print $2 }'
}

# post_install: put the install directory on PATH through the shell's startup file (unless --no-modify-path), then list
# the tools vpr drives that are missing here.
post_install() {
  case ":${PATH:-}:" in
    *":${dir}:"*) ;;
    *)
      if [ -z "$no_path" ]; then
        add_to_path "$dir"
        PATH="${dir}:${PATH:-}" # it is set up now, so the generic PATH hint that follows stays quiet
      fi
      ;;
  esac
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

# add_to_path <dir>: appends one PATH line to the startup file of the user's shell, once.
add_to_path() {
  case "$1" in
    "$HOME"/*) shown="\$HOME${1#"$HOME"}" ;;
    *) shown="$1" ;;
  esac
  line="export PATH=\"${shown}:\$PATH\""
  now="export PATH=\"$1:\$PATH\""
  user_shell="${SHELL:-}"
  case "${user_shell##*/}" in
    zsh) rc="${ZDOTDIR:-$HOME}/.zshrc" ;;
    bash)
      rc="$HOME/.bashrc"
      # macOS terminals start bash as a login shell, which reads ~/.bash_profile instead.
      if [ -f "$HOME/.bash_profile" ]; then
        if [ "$os" = darwin ] || [ ! -f "$rc" ]; then rc="$HOME/.bash_profile"; fi
      fi
      ;;
    fish)
      rc="${XDG_CONFIG_HOME:-$HOME/.config}/fish/config.fish"
      line="fish_add_path \"${shown}\""
      now="fish_add_path \"$1\""
      ;;
    *) rc="$HOME/.profile" ;;
  esac
  if [ -f "$rc" ] && grep -qF "$line" "$rc"; then
    say "$1 is already set up in ${rc}. Open a new terminal to use vpr."
    return 0
  fi
  if mkdir -p "${rc%/*}" 2>/dev/null && printf '\n# Added by the vpr installer\n%s\n' "$line" >> "$rc"; then
    say "Added $1 to your PATH in ${rc}."
    say "Open a new terminal, or run this now:  ${now}"
  else
    say "Could not write ${rc}. Add this line to your shell's startup file:  ${line}"
  fi
}
# ==== CONFIG END ====

# The whole script is one function, called on the last line: a download cut off halfway runs nothing.
main() {
  version="$env_version"
  dir="$env_dir"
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

  # An explicit --dir / env always wins. Otherwise upgrade the copy already on PATH, so a re-run never makes a second one.
  if [ -z "$dir" ]; then
    dir="$(existing_install_dir)" || dir=""
  fi
  if [ -z "$dir" ]; then
    case "$default_dir" in
      /*) dir="$default_dir" ;;
      *) [ -n "${HOME:-}" ] || die "HOME is not set; pass --dir PATH"; dir="$HOME/$default_dir" ;;
    esac
  fi

  need uname
  need mktemp
  for t in $extra_tools; do need "$t"; done
  detect_platform

  if [ -z "$version" ]; then
    version="$(custom_latest)" || version=""
  fi
  if [ -z "$version" ]; then
    version="$(latest_version)" || die "could not find the latest release of ${repo} (does it have a published, non-draft, non-pre-release release?)"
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
    current="$(installed_version)" || current=""
  fi
  if [ -n "$current" ] && [ "$current" = "$version" ] && [ -z "$force" ]; then
    say "${bin} is already up to date (v${version}) at ${dir}/${bin}. Use --force to reinstall."
    return 0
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
  mv -f "$staged" "$dir/$bin"

  if [ -n "$current" ]; then say "${bin} upgraded v${current} -> v${version} at ${dir}/${bin}"
  elif [ -n "$had_old" ]; then say "${bin} reinstalled v${version} at ${dir}/${bin}"
  else say "${bin} installed v${version} at ${dir}/${bin}"; fi
  post_install
  path_hint
}

usage() {
  say "Usage: install.sh [--version X.Y.Z] [--dir PATH] [--force] [--dry-run]"
  say "  --version X.Y.Z  install exactly this version (default: the latest release)"
  say "  --dir PATH       install into PATH (default: where it is already installed, else ~/${default_dir})"
  say "  --force          reinstall even when this version is already installed"
  say "  --dry-run        print the download URL and stop"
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

# existing_install_dir: prints the folder of a ${bin} already on PATH that this installer could have put there: a regular
# file (not a symlink: Homebrew and friends link), in a folder we can write to, outside package-manager locations.
# Prints nothing and fails otherwise, so the default dir is used.
existing_install_dir() {
  found="$(command -v "$bin" 2>/dev/null)" || return 1
  case "$found" in
    /*) ;;
    *) return 1 ;;
  esac
  case "$found" in
    /usr/bin/* | /bin/* | /usr/sbin/* | /sbin/* | /opt/homebrew/* | /home/linuxbrew/* | /snap/* | /nix/* | /mnt/* | */Cellar/*) return 1 ;;
  esac
  [ -f "$found" ] && [ ! -L "$found" ] || return 1
  edir="${found%/*}"
  [ -n "$edir" ] && [ -w "$edir" ] || return 1
  printf '%s\n' "$edir"
}

# installed_version: the version the installed binary reports, e.g. "0.1.1"; fails when it cannot be read.
installed_version() {
  out="$("$dir/$bin" "$version_arg" 2>/dev/null)" || return 1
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

path_hint() {
  case ":${PATH:-}:" in
    *":${dir}:"*) ;;
    *) say "${dir} is not on your PATH. Add this to your shell startup file:  export PATH=\"${dir}:\$PATH\"" ;;
  esac
  # command -v can return a different copy first (an older install, or a Windows .exe via WSL's PATH).
  found="$(command -v "$bin" 2>/dev/null || true)"
  if [ -n "$found" ] && [ "$found" != "$dir/$bin" ]; then
    say "Note: your shell currently finds ${found} first, not the one just installed."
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
# Pre-releases need the API (rate limited: 60/hour anonymous, 403 after that). Do that in custom_latest: send
# "Authorization: Bearer $GITHUB_TOKEN" to api.github.com only, and print a rate-limit message on 403/429,
# never "no release found". Do not use `sort -V` there (BSD sort on macOS orders 1.3.0-rc.1 after 1.3.0): build a
# zero-padded key in awk (pre-release sorts before release) and use `LC_ALL=C sort`.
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

# sha256_of <file>: sha256sum on Linux, shasum on macOS, openssl as a last resort.
sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{ print $1 }'
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | awk '{ print $1 }'
  elif command -v openssl >/dev/null 2>&1; then openssl dgst -sha256 -r "$1" | awk '{ print $1 }'
  else die "sha256sum, shasum or openssl is required to verify the download"; fi
}

main "$@"
