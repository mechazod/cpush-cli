#!/usr/bin/env bash
set -euo pipefail

REPO="${CPUSH_REPO:-mechazod/cpush-cli}"
VERSION="latest"
INSTALL_DIR="${CPUSH_INSTALL_DIR:-}"

usage() {
  cat <<EOF
Install cpush (CodePush-compatible CLI)

Usage:
  curl -sSL https://mechazod.github.io/cpush-cli/install.sh | bash -s stable
  curl -sSL https://mechazod.github.io/cpush-cli/install.sh | bash -s -- --version v0.9.0

Options:
  -s, --stable         Install the latest stable release (default)
  -v, --version <tag>  Install a specific release tag (e.g. v0.9.0)
  -d, --dir <path>     Install directory (default: /usr/local/bin or ~/.local/bin)
  -h, --help           Show this help
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    -s|--stable|stable)
      VERSION="latest"
      shift
      ;;
    -v|--version)
      VERSION="${2:?Missing version tag}"
      shift 2
      ;;
    -d|--dir)
      INSTALL_DIR="${2:?Missing install directory}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage
      exit 1
      ;;
  esac
done

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Linux)
    case "$ARCH" in
      x86_64|amd64) ASSET="cpush-linux-x64" ;;
      *) echo "Unsupported Linux architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  Darwin)
    case "$ARCH" in
      arm64|aarch64) ASSET="cpush-macos-arm64" ;;
      x86_64)        ASSET="cpush-macos-x64" ;;
      *) echo "Unsupported macOS architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  *)
    echo "Unsupported OS: $OS (for Windows, download cpush-windows-x64.exe from GitHub Releases)" >&2
    exit 1
    ;;
esac

if [[ "$VERSION" == "latest" ]]; then
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
else
  BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading ${ASSET} (${VERSION})..."
curl -fsSL "${BASE_URL}/${ASSET}" -o "${TMP_DIR}/${ASSET}"
curl -fsSL "${BASE_URL}/${ASSET}.sha256" -o "${TMP_DIR}/${ASSET}.sha256"

echo "Verifying SHA-256 checksum..."
(
  cd "$TMP_DIR"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum -c "${ASSET}.sha256"
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 -c "${ASSET}.sha256"
  else
    echo "Warning: neither sha256sum nor shasum found; skipping checksum verification." >&2
  fi
)

chmod +x "${TMP_DIR}/${ASSET}"

if [[ -z "$INSTALL_DIR" ]]; then
  if [[ -w /usr/local/bin ]]; then
    INSTALL_DIR="/usr/local/bin"
  elif command -v sudo >/dev/null 2>&1 && [[ -t 0 ]]; then
    INSTALL_DIR="/usr/local/bin"
  else
    INSTALL_DIR="${HOME}/.local/bin"
  fi
fi

mkdir -p "$INSTALL_DIR" 2>/dev/null || true

if [[ -w "$INSTALL_DIR" ]]; then
  mv "${TMP_DIR}/${ASSET}" "${INSTALL_DIR}/cpush"
else
  echo "Installing to ${INSTALL_DIR} (requires sudo)..."
  sudo mv "${TMP_DIR}/${ASSET}" "${INSTALL_DIR}/cpush"
fi

echo ""
echo "cpush installed to ${INSTALL_DIR}/cpush"
if ! command -v cpush >/dev/null 2>&1; then
  echo "Add ${INSTALL_DIR} to your PATH:"
  echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
fi
"${INSTALL_DIR}/cpush" --version || true
