#!/bin/sh
set -eu
sandbox=$(mktemp -d)
trap 'rm -rf "$sandbox"' EXIT
export RJX_INSTALL_DIR="$sandbox/bin" PATH="$sandbox:$PATH"
cat > "$sandbox/uname" <<'SH'
#!/bin/sh
case "$1" in -m) echo "$ARCH" ;; -s) echo "$OS" ;; esac
SH
cat > "$sandbox/curl" <<'SH'
#!/bin/sh
set -eu
while [ "$1" != -o ]; do url=$1; shift; done
case "$url" in
  https://github.com/RustJX/rjx-cloud/releases/latest/download/SHA256SUMS)
    printf '%s  rjx-%s\n' "$HASH" "$TRIPLE" > "$2" ;;
  https://github.com/RustJX/rjx-cloud/releases/latest/download/rjx-"$TRIPLE")
    printf fixture > "$2" ;;
  *) exit 1 ;;
esac
SH
chmod +x "$sandbox/uname" "$sandbox/curl"
HASH=$(printf fixture | shasum -a 256 | cut -d' ' -f1)
export HASH OS ARCH TRIPLE
while read -r OS ARCH TRIPLE; do
  sh install.sh >/dev/null
  test -x "$RJX_INSTALL_DIR/rjx"
  test "$(cat "$RJX_INSTALL_DIR/rjx")" = fixture
  if sh install.sh >/dev/null 2>&1; then exit 1; fi
  rm "$RJX_INSTALL_DIR/rjx"
done <<'MATRIX'
Darwin arm64 aarch64-apple-darwin
Darwin x86_64 x86_64-apple-darwin
Linux aarch64 aarch64-unknown-linux-gnu
Linux x86_64 x86_64-unknown-linux-gnu
MATRIX
OS=Linux ARCH=x86_64 TRIPLE=x86_64-unknown-linux-gnu
HASH=0000000000000000000000000000000000000000000000000000000000000000
if sh install.sh >"$sandbox/log" 2>&1; then exit 1; fi
grep -q 'Checksum mismatch' "$sandbox/log"
test ! -e "$RJX_INSTALL_DIR/rjx"
