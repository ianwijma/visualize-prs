#!/usr/bin/env bash
# Installs the latest released vpr for this machine.
#
#   curl -fsSL https://raw.githubusercontent.com/ianwijma/visualize-prs/develop/install.sh | bash
#
# Options (after `bash -s --` when piping, or as environment variables):
#   --pre            also consider pre-releases            (VPR_PRE=1)
#   --version X.Y.Z  install exactly this version          (VPR_VERSION=X.Y.Z)
#   --dir PATH       install into PATH, default ~/.local/bin (VPR_INSTALL_DIR=PATH)
#   --no-modify-path do not add the install directory to your shell's startup file (VPR_NO_MODIFY_PATH=1)
#
# It downloads the archive for this platform from the GitHub release, checks it against the release's SHA256SUMS.txt,
# and puts the `vpr` binary in the install directory. If that directory is not on your PATH, one line is added to your
# shell's startup file (~/.bashrc, ~/.zshrc, fish config or ~/.profile); nothing else is changed. Linux and macOS, plus Git Bash on Windows.
set -euo pipefail

# Everything runs from main, called on the last line, so a download that was cut off halfway runs nothing.
main() {
  tmp="" # global, so the EXIT trap can read it after main returns
  local repo="ianwijma/visualize-prs"
  local pre="${VPR_PRE:-}" version="${VPR_VERSION:-}" dir="${VPR_INSTALL_DIR:-$HOME/.local/bin}"
  local no_path="${VPR_NO_MODIFY_PATH:-}"
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --pre) pre=1 ;;
      --version) version="${2:?--version needs a value}"; shift ;;
      --no-modify-path) no_path=1 ;;
      --dir) dir="${2:?--dir needs a value}"; shift ;;
      -h | --help) sed -n '2,14p' "${BASH_SOURCE[0]:-/dev/null}" 2>/dev/null | sed 's/^# \{0,1\}//'; return 0 ;;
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
    local rc=0
    version="$(latest "$repo" "$pre")" || rc=$?
    [[ "$rc" -ne 3 ]] || exit 1 # latest already explained the rate limit
    if [[ -z "$version" ]]; then
      if [[ -n "$pre" ]]; then die "no release found for ${repo}"; fi
      die "no stable release found for ${repo} (pre-releases only? run again with --pre)"
    fi
  fi
  [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || die "not a version: ${version}"

  local asset="vpr-${version}-${target}.${ext}"
  local base="https://github.com/${repo}/releases/download/v${version}"
  tmp="$(mktemp -d "${TMPDIR:-/tmp}/vpr-install.XXXXXX")"
  trap 'rm -rf "$tmp"' EXIT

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
  local path_note=""
  case ":${PATH}:" in
    *":${dir}:"*) ;;
    *)
      if [[ -n "$no_path" ]]; then
        path_note="${dir} is not on your PATH. Add it:  export PATH=\"${dir}:\$PATH\""
      else
        add_to_path "$dir"
      fi
      ;;
  esac
  [[ -z "$path_note" ]] || say "$path_note"

  # The tools vpr drives. It works without the optional ones.
  local missing=0
  tool gh required "reads GitHub pull requests with your own login" "https://cli.github.com  (then: gh auth login)"
  tool claude required "the AI analysis and review, through your Claude login" "https://claude.com/claude-code"
  tool codex optional "a second AI reviewer next to Claude" "https://github.com/openai/codex"
  tool git optional "open-in-editor and stack detection from a local checkout" "https://git-scm.com/downloads"
  if [[ "$missing" -gt 0 ]]; then say "Install the missing tools above, then:"; fi
  say "Run:  vpr <pull request URL>"
}

say() { printf '%s\n' "$*"; }
die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "\`$1\` is required"; }

# tool <name> <required|optional> <what for> <where to get it>: reports a tool that is not installed.
tool() {
  command -v "$1" >/dev/null 2>&1 && return 0
  if [[ "$missing" -eq 0 ]]; then say ""; say "Not found on this machine:"; fi
  missing=$((missing + 1))
  say "  $1 ($2): $3"
  say "      install: $4"
}

# add_to_path <dir>: appends one PATH line to the startup file of the user's shell, once.
add_to_path() {
  local d="$1" shell rc line shown
  shell="$(basename "${SHELL:-}")"
  shown="${d/#$HOME/\$HOME}"
  case "$shell" in
    zsh) rc="${ZDOTDIR:-$HOME}/.zshrc"; line="export PATH=\"${shown}:\$PATH\"" ;;
    bash)
      rc="$HOME/.bashrc"
      # macOS terminals start bash as a login shell, which reads ~/.bash_profile instead.
      if [[ "$(uname -s)" == Darwin || ! -f "$rc" ]] && [[ -f "$HOME/.bash_profile" ]]; then rc="$HOME/.bash_profile"; fi
      line="export PATH=\"${shown}:\$PATH\""
      ;;
    fish) rc="${XDG_CONFIG_HOME:-$HOME/.config}/fish/config.fish"; line="fish_add_path \"${shown}\"" ;;
    *) rc="$HOME/.profile"; line="export PATH=\"${shown}:\$PATH\"" ;;
  esac
  if [[ -f "$rc" ]] && grep -qF "$line" "$rc"; then
    say "${d} is already set up in ${rc}. Open a new terminal to use vpr."
    return 0
  fi
  if mkdir -p "$(dirname "$rc")" && printf '\n# Added by the vpr installer\n%s\n' "$line" >> "$rc"; then
    say "Added ${d} to your PATH in ${rc}."
    say "Open a new terminal, or run this now:  ${line/\$HOME/$HOME}"
  else
    say "Could not write ${rc}. Add this line to your shell's startup file:  ${line}"
  fi
}

fetch() { curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 -o "$2" "$1"; }

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | awk '{print $1}'
  else die "\`sha256sum\` or \`shasum\` is required"; fi
}

# latest <repo> <pre>: the newest release version, without the leading v. Stable only unless <pre> is set.
latest() {
  local api="https://api.github.com/repos/$1" json tag
  if [[ -z "$2" ]]; then
    # Stable: follow the /releases/latest redirect on github.com. The API allows only 60 anonymous requests an hour per
    # IP address (shared by offices and VPNs) and then answers 403, which made the installer fail for no visible reason.
    tag="$(curl -fsSIL --proto '=https' --proto-redir '=https' -o /dev/null -w '%{url_effective}' "https://github.com/$1/releases/latest" 2>/dev/null)" || return 1
    case "$tag" in */releases/tag/v[0-9]*) printf '%s\n' "${tag##*/releases/tag/v}"; return 0 ;; esac
    return 1
  fi
  local auth=() out code
  [[ -z "${GITHUB_TOKEN:-}" ]] || auth=(-H "Authorization: Bearer ${GITHUB_TOKEN}")
  out="$(curl -sSL --proto '=https' -H 'Accept: application/vnd.github+json' -H 'User-Agent: vpr-install' ${auth[@]+"${auth[@]}"} -w '\n%{http_code}' "$api/releases?per_page=30" 2>/dev/null)" || return 1
  code="${out##*$'\n'}"
  json="${out%$'\n'*}"
  if [[ "$code" == 403 || "$code" == 429 ]]; then
    printf '%s\n' "install.sh: GitHub's API rate limit was hit while listing releases for --pre. Wait an hour, set GITHUB_TOKEN, or pass --version X.Y.Z" >&2
    return 3
  fi
  [[ "$code" == 200 ]] || return 1
  # Tags look like v1.2.3 or v1.2.3-rc.0; with --pre take the highest version, not the most recently created one.
  printf '%s' "$json" | grep -oE '"tag_name": *"v[0-9][^"]*"' | sed -E 's/.*"v([^"]*)"/\1/' | sort_versions | tail -n 1
}

# Sorts semver lines ascending; a pre-release sorts before its release (1.3.0-rc.1 < 1.3.0). Plain C-locale sort on a
# built key, because `sort -V` differs between BSD (macOS) and GNU.
sort_versions() {
  awk '{ v = $0; core = v; pre = ""; i = index(v, "-"); if (i) { core = substr(v, 1, i - 1); pre = substr(v, i + 1) }
         split(core, p, "."); key = sprintf("%09d.%09d.%09d", p[1], p[2], p[3])
         if (pre == "") key = key " 1"
         else { n = split(pre, ids, "."); out = ""
                for (j = 1; j <= n; j++) out = out "." (ids[j] ~ /^[0-9]+$/ ? sprintf("0%09d", ids[j]) : "1" ids[j])
                key = key " 0" out }
         print key "\t" v }' | LC_ALL=C sort -t "$(printf '\t')" -k1,1 | awk -F '\t' '{print $2}'
}

main "$@"
