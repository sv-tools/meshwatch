#!/usr/bin/env bash
set -euo pipefail

OUT_DIR="${1:-target/wasm-site}"
CUSTOM_DOMAIN="${MESHWATCH_WEB_CNAME:-meshwatch.vilgelm.com}"

echo "Building mw-web (wasm32-unknown-unknown, wasm-release)..."
cargo build --target wasm32-unknown-unknown --profile wasm-release --locked -p mw-web

rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR/pkg"

echo "Generating JS/WASM bindings into $OUT_DIR/pkg..."
wasm-bindgen \
  --target web \
  --no-typescript \
  --remove-name-section \
  --remove-producers-section \
  --out-dir "$OUT_DIR/pkg" \
  target/wasm32-unknown-unknown/wasm-release/mw_web.wasm

if command -v wasm-opt >/dev/null 2>&1; then
  echo "Optimizing with wasm-opt -Oz..."
  wasm-opt -Oz -o "$OUT_DIR/pkg/mw_web_bg.wasm" "$OUT_DIR/pkg/mw_web_bg.wasm"
fi

cp crates/mw-web/web/index.html "$OUT_DIR/index.html"
cp crates/mw-app/assets/app_icon_256.png "$OUT_DIR/icon.png"
touch "$OUT_DIR/.nojekyll"
if [[ -n "$CUSTOM_DOMAIN" ]]; then
  printf '%s\n' "$CUSTOM_DOMAIN" > "$OUT_DIR/CNAME"
fi

ls -lh "$OUT_DIR" "$OUT_DIR/pkg"
