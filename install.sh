#!/bin/sh
# Installer for dnshe-tool (Linux, macOS, Termux).
# Usage: sh install.sh [--prefix DIR] [--version VERSION] [--help]

set -eu

REPO="jdjdhdh82727/dnshe-tool-rust"
BIN="dnshe-tool"
DEFAULT_VERSION="1.0.0"

VERSION="$DEFAULT_VERSION"
PREFIX=""
PREFIX_EXPLICIT=0
ENV_PREFIX="${PREFIX:-}"
ORIG_PATH="$PATH"

# ── Output helpers ──────────────────────────────────────────────────────────

info()  { printf "\033[1;34m==>\033[0m %s\n" "$1"; }
warn()  { printf "\033[1;33mWARN:\033[0m %s\n" "$1"; }
error() { printf "\033[1;31mERROR:\033[0m %s\n" "$1" >&2; exit 1; }

usage() {
  cat <<EOF
Install ${BIN} v${DEFAULT_VERSION}

Usage:
  sh install.sh [options]

Options:
  --prefix DIR      Install directory (default: /usr/local/bin, or \$PREFIX/bin in Termux)
  --version VER     Release version to install (default: ${DEFAULT_VERSION})
  -h, --help        Show this help

Examples:
  sh install.sh
  sh install.sh --prefix "\$HOME/.local/bin"
  sh install.sh --version ${DEFAULT_VERSION} --prefix "\$HOME/.local/bin"
EOF
  exit 0
}

# ── 1. Arguments ────────────────────────────────────────────────────────────

while [ $# -gt 0 ]; do
  case "$1" in
    --prefix)
      if [ $# -lt 2 ]; then echo "Error: --prefix requires a directory argument." >&2; exit 1; fi
      PREFIX="$2"; PREFIX_EXPLICIT=1; shift 2 ;;
    --version)
      if [ $# -lt 2 ]; then echo "Error: --version requires a version argument." >&2; exit 1; fi
      VERSION="$2"; shift 2 ;;
    --help|-h)  usage ;;
    *)          echo "Unknown option: $1" >&2; exit 1 ;;
  esac
done

# Strip an optional leading "v" from the version.
VERSION="${VERSION#v}"

# ── 2. Preflight ────────────────────────────────────────────────────────────

OS_RAW="$(uname -s 2>/dev/null || echo unknown)"
ARCH_RAW="$(uname -m 2>/dev/null || echo unknown)"

IS_TERMUX=0
if [ "$OS_RAW" = "Linux" ]; then
  if [ -n "${TERMUX_VERSION:-}" ] || [ -d /data/data/com.termux/files/usr ] || \
     case "$(uname -o 2>/dev/null || true)" in Android) true ;; *) false ;; esac; then
    IS_TERMUX=1
  fi
fi

case "$OS_RAW" in
  Linux)  OS="linux" ;;
  Darwin) OS="darwin" ;;
  *)      error "Unsupported operating system: ${OS_RAW}. This installer supports Linux and macOS." ;;
esac

case "$ARCH_RAW" in
  x86_64|amd64)     ARCH="x86_64" ;;
  aarch64|arm64)    ARCH="aarch64" ;;
  armv7l|armv7)     error "Unsupported architecture: ${ARCH_RAW}. No 32-bit ARM build exists. In Termux, try: pkg install rust && cargo install --git https://github.com/${REPO}.git --tag v${VERSION}" ;;
  *)                error "Unsupported architecture: ${ARCH_RAW}." ;;
esac

# Map OS+arch to the Rust target triple used in release archive names.
case "${OS}-${ARCH}" in
  linux-x86_64)   TRIPLE="x86_64-unknown-linux-gnu" ;;
  linux-aarch64)  TRIPLE="aarch64-unknown-linux-gnu" ;;
  darwin-x86_64)  TRIPLE="x86_64-apple-darwin" ;;
  darwin-aarch64) TRIPLE="aarch64-apple-darwin" ;;
  *)              error "No prebuilt binary for ${OS} ${ARCH}." ;;
esac

# Default prefix: Termux uses its own bin directory, others use /usr/local/bin.
if [ "$PREFIX_EXPLICIT" -eq 0 ]; then
  if [ "$IS_TERMUX" -eq 1 ]; then
    PREFIX="${ENV_PREFIX:-$HOME/.local}/bin"
  else
    PREFIX="/usr/local/bin"
  fi
fi

BASE_URL="https://github.com/${REPO}/releases/download/v${VERSION}"
ARCHIVE="${BIN}-v${VERSION}-${TRIPLE}.tar.gz"

command -v tar >/dev/null 2>&1 || error "tar is required to extract ${ARCHIVE} but was not found."

DOWNLOADER=""
if command -v curl >/dev/null 2>&1; then
  DOWNLOADER="curl"
elif command -v wget >/dev/null 2>&1; then
  DOWNLOADER="wget"
else
  error "curl or wget is required to download ${ARCHIVE}, but neither was found."
fi

download() {
  # download URL OUTFILE
  if [ "$DOWNLOADER" = "curl" ]; then
    curl -fL --retry 3 --connect-timeout 20 -o "$2" "$1"
  else
    wget -O "$2" "$1"
  fi
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 "$1" | awk '{print $NF}'
  else
    return 1
  fi
}

# ── 3. Download and verify ──────────────────────────────────────────────────

WORK_DIR="$(mktemp -d 2>/dev/null || mktemp -d -t dnshe-tool)"
cleanup() { rm -rf "$WORK_DIR"; }
trap cleanup EXIT INT TERM

info "Downloading ${ARCHIVE}..."
download "${BASE_URL}/${ARCHIVE}" "${WORK_DIR}/${ARCHIVE}" || error "Failed to download ${ARCHIVE}. Check the version (${VERSION}) and your network connection."

info "Downloading SHA256SUMS..."
download "${BASE_URL}/SHA256SUMS" "${WORK_DIR}/SHA256SUMS" || warn "Could not download SHA256SUMS — skipping checksum verification."

if [ -f "${WORK_DIR}/SHA256SUMS" ]; then
  info "Verifying checksum..."
  EXPECTED="$(grep -E "[[:space:]]${ARCHIVE}\$" "${WORK_DIR}/SHA256SUMS" | awk '{print $1}' | head -n 1 || true)"
  if [ -z "$EXPECTED" ]; then
    warn "No checksum entry found for ${ARCHIVE} — skipping checksum verification."
  else
    ACTUAL="$(sha256_of "${WORK_DIR}/${ARCHIVE}")" || error "No SHA-256 tool found (need sha256sum, shasum or openssl)."
    if [ "$ACTUAL" != "$EXPECTED" ]; then
      error "Checksum mismatch for ${ARCHIVE}. Expected ${EXPECTED}, got ${ACTUAL}. Aborting."
    fi
    info "Checksum OK."
  fi
fi

# ── 4. Extract ──────────────────────────────────────────────────────────────

EXTRACT_DIR="${WORK_DIR}/extract"
mkdir -p "$EXTRACT_DIR"
tar -xzf "${WORK_DIR}/${ARCHIVE}" -C "$EXTRACT_DIR" || error "Failed to extract ${ARCHIVE}."

if [ ! -f "${EXTRACT_DIR}/${BIN}" ]; then
  error "Unexpected archive layout — expected a '${BIN}' binary at the archive root."
fi
chmod +x "${EXTRACT_DIR}/${BIN}"

# ── 5. Termux fallback: build from source with cargo ────────────────────────

SOURCE_BIN="${EXTRACT_DIR}/${BIN}"
if [ "$IS_TERMUX" -eq 1 ]; then
  if ! "${SOURCE_BIN}" --version >/dev/null 2>&1; then
    warn "The prebuilt binary cannot run on this Termux system."
    if command -v cargo >/dev/null 2>&1; then
      info "Building ${BIN} from source with cargo (this can take a few minutes)..."
      CARGO_ROOT="${WORK_DIR}/cargo-root"
      if cargo install --git "https://github.com/${REPO}.git" --tag "v${VERSION}" --root "$CARGO_ROOT" 2>&1 | tail -n 5; then
        SOURCE_BIN="${CARGO_ROOT}/bin/${BIN}"
        [ -f "$SOURCE_BIN" ] || error "cargo install finished but ${BIN} was not found."
      else
        error "cargo install failed. Install Rust with 'pkg install rust' and try again, or download a Termux package."
      fi
    else
      error "The prebuilt binary cannot run on this Termux system, and cargo is not installed. Run 'pkg install rust' and re-run this script."
    fi
  fi
fi

# ── 6. Install to prefix ────────────────────────────────────────────────────

SUDO=""
if [ "$IS_TERMUX" -eq 0 ] && [ ! -w "$PREFIX" ]; then
  if [ -d "$PREFIX" ]; then
    info "Write permission required for ${PREFIX} — will use sudo."
    SUDO="sudo"
  else
    # Try to create the directory; if that fails, use sudo.
    if ! mkdir -p "$PREFIX" 2>/dev/null; then
      info "Cannot create ${PREFIX} — will use sudo."
      SUDO="sudo"
    fi
  fi
fi

# If elevation is required, make sure sudo actually exists before relying on it,
# so locked-down/minimal hosts get an actionable message instead of "command not found".
if [ -n "$SUDO" ] && ! command -v sudo >/dev/null 2>&1; then
  error "Installing to ${PREFIX} requires elevated permissions, but 'sudo' was not found. Re-run with --prefix pointing to a writable directory, e.g. --prefix \"\$HOME/.local/bin\"."
fi

if [ -n "$SUDO" ]; then
  $SUDO mkdir -p "$PREFIX"
else
  mkdir -p "$PREFIX" || error "Cannot create ${PREFIX}."
fi

if command -v install >/dev/null 2>&1; then
  $SUDO install -m 755 "$SOURCE_BIN" "${PREFIX}/${BIN}" || error "Failed to install ${BIN} to ${PREFIX}."
else
  $SUDO cp "$SOURCE_BIN" "${PREFIX}/${BIN}" || error "Failed to install ${BIN} to ${PREFIX}."
  $SUDO chmod 755 "${PREFIX}/${BIN}"
fi
info "Binary installed to ${PREFIX}/${BIN}"

# ── 7. Success ──────────────────────────────────────────────────────────────

echo ""
info "${BIN} (v${VERSION}) installed successfully!"
echo ""
echo "  Binary:    ${PREFIX}/${BIN}"
echo "  Verify:    ${BIN} --version"
echo ""
if ! printf '%s' ":${ORIG_PATH}:" | grep -qF ":${PREFIX}:"; then
  warn "${PREFIX} is not on your PATH — add it to use '${BIN}' directly."
  echo "             export PATH=\"${PREFIX}:\$PATH\""
fi
echo "Share this one-liner with your team:"
echo ""
echo "  sh -c \"\$(curl -fsSL https://raw.githubusercontent.com/${REPO}/main/install.sh)\""
echo ""
