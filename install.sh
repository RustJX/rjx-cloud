#!/bin/sh
# RJX Cloud CLI. Download one native executable without sudo or shell profile edits.
set -eu

fail() { printf '%s\n' "$*" >&2; exit 1; }

install_rjx() {
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) target=aarch64-apple-darwin ;;
    Darwin-x86_64) target=x86_64-apple-darwin ;;
    Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
    Linux-aarch64|Linux-arm64) target=aarch64-unknown-linux-gnu ;;
    *) fail "RJX Cloud supports macOS and Linux on x86_64 and ARM64." ;;
  esac
  dir=${RJX_INSTALL_DIR:-"$HOME/.local/bin"}
  case "$dir" in /*) ;; *) fail "Use an absolute RJX_INSTALL_DIR." ;; esac
  dest="$dir/rjx"
  if [ -e "$dest" ] || [ -L "$dest" ]; then
    fail "Already exists: $dest. Check its origin and move it before installing."
  fi
  if command -v rjx >/dev/null 2>&1 && [ -z "${RJX_INSTALL_DIR:-}" ]; then
    fail "An rjx command is already on PATH. Check it before installing to avoid a name collision."
  fi
  command -v curl >/dev/null || fail "Install curl first."
  mkdir -p "$dir"
  tmp=$(mktemp -d "$dir/.rjx-install.XXXXXXXX")
  trap 'rm -f "$tmp/rjx" "$tmp/SHA256SUMS"; rmdir "$tmp"' EXIT
  trap 'exit 1' HUP INT TERM
  base=https://github.com/RustJX/rjx-cloud/releases/latest/download
  file=rjx-$target
  curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 "$base/SHA256SUMS" -o "$tmp/SHA256SUMS"
  expected=$(awk -v file="$file" 'NF==2 && $2==file { print $1 }' "$tmp/SHA256SUMS")
  case "$expected" in *[!0-9a-f]*) fail "Invalid checksum." ;; esac
  [ "${#expected}" = 64 ] || fail "Missing or duplicate checksum for $file."
  curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 "$base/$file" -o "$tmp/rjx"
  if command -v sha256sum >/dev/null; then
    actual=$(sha256sum < "$tmp/rjx")
  elif command -v shasum >/dev/null; then
    actual=$(shasum -a 256 < "$tmp/rjx")
  else
    fail "Install sha256sum or shasum first."
  fi
  [ "${actual%% *}" = "$expected" ] || fail "Checksum mismatch. Nothing was installed."
  chmod 755 "$tmp/rjx"
  ln "$tmp/rjx" "$dest" || fail "Could not install $dest."
  printf 'Installed RJX Cloud CLI at %s\n' "$dest"
  case ":${PATH}:" in
    *":$dir:"*) ;;
    *) printf 'Add %s to PATH before running rjx.\n' "$dir" ;;
  esac
  if [ "$(uname -s)" = Linux ] && [ ! -x /usr/bin/secret-tool ]; then
    printf 'Login requires Secret Service and secret-tool (libsecret-tools on Ubuntu).\n'
  fi
  printf 'Run rjx --version and rjx login to get started.\n'
}
install_rjx
