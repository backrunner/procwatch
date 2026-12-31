#!/usr/bin/env sh
set -eu

REPO="${PROCWATCH_GITHUB_REPOSITORY:-backrunner/procwatch}"
VERSION="${PROCWATCH_VERSION:-${PROCWATCH_RELEASE_VERSION:-}}"
INSTALL_DIR="${PROCWATCH_INSTALL_DIR:-"$HOME/.local/bin"}"
INSTALL_PREFIX="$(dirname "$INSTALL_DIR")"
LIB_DIR="${PROCWATCH_LIB_DIR:-"$INSTALL_PREFIX/lib/procwatch"}"

require_command() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Missing required command: $1" >&2
    exit 1
  fi
}

require_command curl
require_command tar
require_command sha256sum
require_command awk
require_command sed
require_command uname

if [ "$(uname -s)" != "Linux" ]; then
  echo "This installer is for Linux. Use Homebrew, npm, or a platform-specific release archive on other systems." >&2
  exit 1
fi

if [ -z "$VERSION" ]; then
  if ! latest_json="$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest")"; then
    echo "Could not fetch a stable Procwatch release. Set PROCWATCH_VERSION to a published version from https://github.com/$REPO/releases." >&2
    exit 1
  fi
  VERSION="$(printf '%s\n' "$latest_json" | sed -n 's/.*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' | sed 's/^v//' | awk 'NF { print; exit }')"
fi

if [ -z "$VERSION" ]; then
  echo "Could not resolve Procwatch release version. Set PROCWATCH_VERSION=vX.Y.Z or PROCWATCH_VERSION=X.Y.Z." >&2
  exit 1
fi

VERSION="${VERSION#v}"

case "$(uname -m)" in
  arm64 | aarch64)
    ARCH="aarch64"
    ;;
  x86_64 | amd64)
    ARCH="x86_64"
    ;;
  *)
    echo "Unsupported Linux architecture: $(uname -m)" >&2
    exit 1
    ;;
esac

TARGET="$ARCH-unknown-linux-gnu"
ARCHIVE_NAME="procwatch-v$VERSION-$TARGET.tar.gz"
CHECKSUM_NAME="procwatch-v$VERSION-checksums.txt"
BASE_URL="https://github.com/$REPO/releases/download/v$VERSION"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/procwatch-install.XXXXXX")"
STAGED_BINARY=""

cleanup() {
  if [ -n "$STAGED_BINARY" ]; then
    rm -f "$STAGED_BINARY"
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

echo "Installing Procwatch v$VERSION for $TARGET"
curl -fL "$BASE_URL/$ARCHIVE_NAME" -o "$TMP_DIR/$ARCHIVE_NAME"
curl -fL "$BASE_URL/$CHECKSUM_NAME" -o "$TMP_DIR/$CHECKSUM_NAME"

EXPECTED="$(awk -v name="$ARCHIVE_NAME" '{ for (i = 1; i <= NF; i++) if ($i == name) { print $1; exit } }' "$TMP_DIR/$CHECKSUM_NAME")"
if [ -z "$EXPECTED" ]; then
  echo "Checksum for $ARCHIVE_NAME was not found in $CHECKSUM_NAME" >&2
  exit 1
fi

ACTUAL="$(sha256sum "$TMP_DIR/$ARCHIVE_NAME" | awk '{ print $1 }')"
if [ "$ACTUAL" != "$EXPECTED" ]; then
  echo "Checksum mismatch for $ARCHIVE_NAME" >&2
  exit 1
fi

EXTRACT_DIR="$TMP_DIR/extract"
mkdir -p "$EXTRACT_DIR"
tar -xzf "$TMP_DIR/$ARCHIVE_NAME" -C "$EXTRACT_DIR"

if [ -f "$EXTRACT_DIR/procwatch-v$VERSION-$TARGET/procwatch" ]; then
  BINARY="$EXTRACT_DIR/procwatch-v$VERSION-$TARGET/procwatch"
elif [ -f "$EXTRACT_DIR/bin/procwatch" ]; then
  BINARY="$EXTRACT_DIR/bin/procwatch"
elif [ -f "$EXTRACT_DIR/procwatch" ]; then
  BINARY="$EXTRACT_DIR/procwatch"
else
  echo "Procwatch binary was not found in $ARCHIVE_NAME" >&2
  exit 1
fi

mkdir -p "$INSTALL_DIR"
# Replacing a running binary in place can fail with ETXTBSY or alter a symlink target.
STAGED_BINARY="$(mktemp "$INSTALL_DIR/.procwatch.XXXXXX")"
cp "$BINARY" "$STAGED_BINARY"
chmod 0755 "$STAGED_BINARY"
mv -f "$STAGED_BINARY" "$INSTALL_DIR/procwatch"
STAGED_BINARY=""

ASSET_ROOT=""
if [ -d "$EXTRACT_DIR/procwatch-v$VERSION-$TARGET/lib/procwatch" ]; then
  ASSET_ROOT="$EXTRACT_DIR/procwatch-v$VERSION-$TARGET/lib/procwatch"
elif [ -d "$EXTRACT_DIR/lib/procwatch" ]; then
  ASSET_ROOT="$EXTRACT_DIR/lib/procwatch"
fi

if [ -n "$ASSET_ROOT" ]; then
  mkdir -p "$LIB_DIR"
  rm -rf "$LIB_DIR/node-support" "$LIB_DIR/cluster-shim"
  cp -R "$ASSET_ROOT/." "$LIB_DIR/"
  echo "Installed Procwatch runtime assets to $LIB_DIR"
else
  echo "Warning: runtime assets were not found in $ARCHIVE_NAME; JavaScript config loading and cluster mode may require PROCWATCH_NODE_SUPPORT_LOADER and PROCWATCH_CLUSTER_SHIM." >&2
fi

echo "Installed Procwatch to $INSTALL_DIR/procwatch"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    echo "Add this directory to PATH if procwatch is not found:"
    echo "  export PATH=\"$INSTALL_DIR:\$PATH\""
    ;;
esac
echo "Try: procwatch --version"
