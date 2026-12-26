#!/usr/bin/env bash
set -euo pipefail

# Build all 55 native Rust plugins (or a selected subset) and optionally copy
# {plugin.toml, lib<name>.so/.dylib} into a Soulshale plugins directory.
#
# Usage:
#   ./scripts/build_all.sh
#   ./scripts/build_all.sh --target /path/to/soulshale/plugins
#   ./scripts/build_all.sh --target /path/to/soulshale/plugins chunkforge permcore

PROFILE="release"
TARGET_DIR=""
PLUGINS=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --debug)
      PROFILE="debug"
      shift
      ;;
    --target)
      TARGET_DIR="$2"
      shift 2
      ;;
    *)
      PLUGINS+=("$1")
      shift
      ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT_DIR"

CARGO_ARGS=(build)
if [[ "$PROFILE" == "release" ]]; then
  CARGO_ARGS+=(--release)
fi

if [[ ${#PLUGINS[@]} -eq 0 ]]; then
  CARGO_ARGS+=(--workspace)
  mapfile -t PLUGINS < <(find plugins -mindepth 1 -maxdepth 1 -type d -exec basename {} \; | sort)
else
  for p in "${PLUGINS[@]}"; do
    CARGO_ARGS+=(-p "$p")
  done
fi

echo "[build_all] cargo ${CARGO_ARGS[*]}"
cargo "${CARGO_ARGS[@]}"

if [[ -n "$TARGET_DIR" ]]; then
  case "$(uname -s)" in
    Darwin) EXT="dylib"; PREFIX="lib" ;;
    *)      EXT="so";    PREFIX="lib" ;;
  esac
  BIN_DIR="$ROOT_DIR/target/$PROFILE"
  for p in "${PLUGINS[@]}"; do
    LIB_NAME="${PREFIX}${p//-/_}.${EXT}"
    DEST_DIR="$TARGET_DIR/$p"
    mkdir -p "$DEST_DIR"
    cp -f "$ROOT_DIR/plugins/$p/plugin.toml" "$DEST_DIR/plugin.toml"
    cp -f "$BIN_DIR/$LIB_NAME" "$DEST_DIR/$LIB_NAME"
    echo "[build_all] Installed $p -> $DEST_DIR"
  done
fi
