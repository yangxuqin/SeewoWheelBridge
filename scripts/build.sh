#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

TARGET="${TARGET:-x86_64-pc-windows-gnu}"

echo "==> checking formatting"
cargo fmt --check

echo "==> checking with clippy ($TARGET)"
cargo clippy --target "$TARGET" --all-targets -- -D warnings

echo "==> building release ($TARGET)"
cargo build --release --target "$TARGET"

mkdir -p dist
cp "target/$TARGET/release/SeewoWheelBridge.exe" dist/SeewoWheelBridge.exe

echo
echo "built: dist/SeewoWheelBridge.exe"
sha256sum dist/SeewoWheelBridge.exe
