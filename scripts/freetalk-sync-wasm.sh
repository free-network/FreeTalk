#!/bin/bash
# FreeTalk: build the board index contract WASM and copy it to its committed
# location. Called at the end of scripts/sync-wasm.sh, so the generated WASM
# commit (freetalk-rebase skill) rebuilds it with River's WASM.
#
# A separate cargo invocation from River's room-contract/chat-delegate
# co-build: cargo unifies features across the packages of ONE invocation, so
# building the index contract beside them could change River's WASM bytes.
#
# Before a rebuild that changes the bytes, record the committed generation in
# freetalk/index_contracts.toml (scripts/freetalk-add-index-migration.sh), as
# add-room-contract-migration does for the room contract: every board index
# moves to a new key with the WASM.
#
# Usage: scripts/freetalk-sync-wasm.sh
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

echo "Building freetalk-index-contract WASM with rustc $(rustc --version | awk '{print $2}')..."
cargo build --locked --release --target wasm32-unknown-unknown -p freetalk-index-contract --target-dir target

SRC="target/wasm32-unknown-unknown/release/freetalk_index_contract.wasm"
DST="ui/public/contracts/freetalk_index_contract.wasm"
[ -f "$SRC" ] || { echo "ERROR: Build output not found: $SRC"; exit 1; }
cp "$SRC" "$DST"
echo "  Copied $(basename "$SRC") -> $DST"
