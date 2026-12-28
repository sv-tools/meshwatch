#!/usr/bin/env bash
set -euo pipefail

# Assembles a macOS meshwatch.app bundle from release binaries, Info.plist, and AppIcon.icns.
# Usage:
#   scripts/package-macos-app.sh [--bin-dir <dir>] [--out-dir <dir>] [--version <semver>] [--zip <output.zip>]

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="${ROOT_DIR}/target/release"
OUT_DIR="${ROOT_DIR}/target/release"
ZIP_OUT=""
VERSION=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bin-dir)
            BIN_DIR="$2"
            shift 2
            ;;
        --out-dir)
            OUT_DIR="$2"
            shift 2
            ;;
        --version)
            VERSION="$2"
            shift 2
            ;;
        --zip)
            ZIP_OUT="$2"
            shift 2
            ;;
        -h|--help)
            sed -n '3,7p' "$0"
            exit 0
            ;;
        *)
            echo "error: unknown option '$1'" >&2
            exit 1
            ;;
    esac
done

if [[ -z "$VERSION" ]]; then
    VERSION="$(python3 - "${ROOT_DIR}/Cargo.toml" <<'PY'
import sys, tomllib
with open(sys.argv[1], "rb") as f:
    print(tomllib.load(f)["workspace"]["package"]["version"])
PY
)"
fi

APP_BIN="${BIN_DIR}/meshwatch"
CLI_BIN="${BIN_DIR}/meshwatch-cli"
ICON_SRC="${ROOT_DIR}/assets/icon/AppIcon.icns"
PLIST_SRC="${ROOT_DIR}/packaging/macos/Info.plist"

for required in "$APP_BIN" "$CLI_BIN" "$ICON_SRC" "$PLIST_SRC"; do
    if [[ ! -f "$required" ]]; then
        echo "error: required file not found: $required" >&2
        echo "hint: run 'cargo build --release --workspace' first" >&2
        exit 1
    fi
done

APP_BUNDLE="${OUT_DIR}/meshwatch.app"
rm -rf "$APP_BUNDLE"
mkdir -p "${APP_BUNDLE}/Contents/MacOS" "${APP_BUNDLE}/Contents/Resources"

cp "$APP_BIN" "${APP_BUNDLE}/Contents/MacOS/meshwatch"
cp "$CLI_BIN" "${APP_BUNDLE}/Contents/MacOS/meshwatch-cli"
chmod +x "${APP_BUNDLE}/Contents/MacOS/meshwatch" "${APP_BUNDLE}/Contents/MacOS/meshwatch-cli"

cp "$ICON_SRC" "${APP_BUNDLE}/Contents/Resources/AppIcon.icns"
printf 'APPLMWCH' > "${APP_BUNDLE}/Contents/PkgInfo"

sed "s/@VERSION@/${VERSION}/g" "$PLIST_SRC" > "${APP_BUNDLE}/Contents/Info.plist"

if command -v plutil >/dev/null 2>&1; then
    plutil -lint "${APP_BUNDLE}/Contents/Info.plist" >/dev/null
fi

echo "Assembled ${APP_BUNDLE} (v${VERSION})"

if [[ -n "$ZIP_OUT" ]]; then
    mkdir -p "$(dirname "$ZIP_OUT")"
    rm -f "$ZIP_OUT"
    if command -v ditto >/dev/null 2>&1; then
        ditto -c -k --sequesterRsrc --keepParent "$APP_BUNDLE" "$ZIP_OUT"
    else
        (cd "$OUT_DIR" && zip -qry "$ZIP_OUT" "meshwatch.app")
    fi
    echo "Packaged ${ZIP_OUT}"
fi
