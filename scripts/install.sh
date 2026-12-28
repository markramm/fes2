#!/bin/sh
set -eu

REPO="markramm/fes2"
DEFAULT_VERSION="v0.1.0"
VERSION="$DEFAULT_VERSION"
VARIANT="semantic"
PREFIX=""
PRINT_URL=0

usage() {
  cat <<'EOF'
Install prebuilt FeS2 (`fes` and `fes2`) binaries from GitHub Releases.

Usage:
  install.sh [--version <tag>] [--variant semantic|lexical] [--prefix <dir>] [--print-url]

Options:
  --version <tag>           Release tag to install (default: v0.1.0)
  --variant <name>          Build variant: semantic (default) or lexical
  --prefix <dir>            Install prefix; binaries go to <dir>/bin (default: ~/.local)
  --print-url               Print the resolved archive URL and exit without downloading
  -h, --help                Show this help text
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version)
      [ "$#" -ge 2 ] || { echo "error: --version requires a value" >&2; exit 2; }
      VERSION="$2"
      shift 2
      ;;
    --variant)
      [ "$#" -ge 2 ] || { echo "error: --variant requires a value" >&2; exit 2; }
      VARIANT="$2"
      shift 2
      ;;
    --prefix)
      [ "$#" -ge 2 ] || { echo "error: --prefix requires a value" >&2; exit 2; }
      PREFIX="$2"
      shift 2
      ;;
    --print-url)
      PRINT_URL=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option '$1'" >&2
      usage >&2
      exit 2
      ;;
  esac
done

case "$VERSION" in
  ""|*/*|*..*)
    echo "error: invalid --version '$VERSION'" >&2
    exit 2
    ;;
esac
if ! printf '%s' "$VERSION" | grep -Eq '^v?[0-9A-Za-z][0-9A-Za-z._+-]*$'; then
  echo "error: invalid --version '$VERSION'" >&2
  exit 2
fi

case "$VARIANT" in
  semantic|lexical) ;;
  *)
    echo "error: --variant must be 'semantic' or 'lexical' (got '$VARIANT')" >&2
    exit 2
    ;;
esac

if [ -z "$PREFIX" ]; then
  if [ "$PRINT_URL" -eq 0 ]; then
    [ -n "${HOME:-}" ] || { echo "error: HOME is unset; pass --prefix <dir>" >&2; exit 2; }
    PREFIX="${HOME}/.local"
  fi
fi

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Darwin)
    case "$ARCH" in
      arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
      x86_64)
        echo "error: there is no prebuilt download for Intel Macs; build from source with Rust:" >&2
        echo "  cargo install --locked --no-default-features --git https://github.com/${REPO} fes2-surfaces" >&2
        exit 1
        ;;
      *)
        echo "error: unsupported macOS architecture '$ARCH'" >&2
        exit 1
        ;;
    esac
    ;;
  Linux)
    case "$ARCH" in
      x86_64|amd64)  TARGET="x86_64-unknown-linux-gnu" ;;
      aarch64|arm64) TARGET="aarch64-unknown-linux-gnu" ;;
      *)
        echo "error: unsupported Linux architecture '$ARCH'" >&2
        exit 1
        ;;
    esac
    ;;
  *)
    echo "error: unsupported operating system '$OS' (supported: macOS, Linux)" >&2
    exit 1
    ;;
esac

STEM="fes2-${VERSION}-${TARGET}-${VARIANT}"
ARCHIVE="${STEM}.tar.gz"
BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
ARCHIVE_URL="${BASE_URL}/${ARCHIVE}"
SUMS_URL="${BASE_URL}/SHA256SUMS.txt"

if [ "$PRINT_URL" -eq 1 ]; then
  printf '%s\n' "$ARCHIVE_URL"
  exit 0
fi

command -v curl >/dev/null 2>&1 || { echo "error: curl is required" >&2; exit 1; }
command -v tar >/dev/null 2>&1 || { echo "error: tar is required" >&2; exit 1; }

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    echo "error: neither sha256sum nor shasum is installed" >&2
    exit 1
  fi
}

TMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

echo "Downloading ${ARCHIVE_URL}..."
curl -fsSL -o "${TMP_DIR}/${ARCHIVE}" "$ARCHIVE_URL"
curl -fsSL -o "${TMP_DIR}/SHA256SUMS.txt" "$SUMS_URL"

EXPECTED_SHA="$(awk -v name="$ARCHIVE" '{ sub(/^\*/, "", $2); if ($2 == name) print $1 }' "${TMP_DIR}/SHA256SUMS.txt")"
if [ -z "$EXPECTED_SHA" ]; then
  echo "error: '${ARCHIVE}' not found in SHA256SUMS.txt" >&2
  exit 1
fi
ACTUAL_SHA="$(sha256_file "${TMP_DIR}/${ARCHIVE}")"
if [ "$EXPECTED_SHA" != "$ACTUAL_SHA" ]; then
  echo "error: SHA-256 mismatch for ${ARCHIVE} (expected ${EXPECTED_SHA}, got ${ACTUAL_SHA})" >&2
  exit 1
fi
echo "Verified SHA-256 checksum for ${ARCHIVE}."

tar -C "$TMP_DIR" -xzf "${TMP_DIR}/${ARCHIVE}"
# Stop before replacing a working install with a binary that this system's C library cannot run.
START_OUTPUT="$("${TMP_DIR}/${STEM}/fes" --version 2>&1 || true)"
case "$START_OUTPUT" in
  *GLIBC_*)
    echo "error: this Linux system is too old for the ${VARIANT} build: ${START_OUTPUT}" >&2
    if [ "$VARIANT" = "semantic" ]; then
      echo "Try the lexical build, which runs on older systems: --variant lexical" >&2
    fi
    exit 1
    ;;
esac
BIN_DIR="${PREFIX}/bin"
mkdir -p "$BIN_DIR"
install -m 0755 "${TMP_DIR}/${STEM}/fes" "${BIN_DIR}/fes"
ln -sf fes "${BIN_DIR}/fes2"

echo "Installed fes and fes2 to ${BIN_DIR}."
case ":${PATH}:" in
  *":${BIN_DIR}:"*) ;;
  *)
    # `curl | sh` runs in sh, so take the shell that the user types in from SHELL.
    RC_FILE=""
    case "${SHELL:-}" in
      */zsh) RC_FILE="~/.zshrc" ;;
      */bash)
        # A macOS terminal opens login shells, which do not read ~/.bashrc.
        if [ "$OS" = "Darwin" ]; then RC_FILE="~/.bash_profile"; else RC_FILE="~/.bashrc"; fi
        ;;
    esac
    PATH_LINE="export PATH=\"${BIN_DIR}:\$PATH\""
    echo ""
    echo "One more step: your shell does not look in ${BIN_DIR} yet, so it cannot find \`fes\`."
    if [ -n "$RC_FILE" ]; then
      echo "Paste this line and press Return, then open a new terminal window:"
      echo ""
      echo "  echo '${PATH_LINE}' >> ${RC_FILE}"
    else
      echo "Add ${BIN_DIR} to your PATH in your shell's startup file. In most shells the line is:"
      echo ""
      echo "  ${PATH_LINE}"
    fi
    ;;
esac
