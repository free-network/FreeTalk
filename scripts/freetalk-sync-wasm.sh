#!/bin/bash
# FreeTalk: build the board index, archive and file contract WASMs and copy them to
# their committed locations. Called at the end of scripts/sync-wasm.sh, so the generated WASM
# commit (freetalk-rebase skill) rebuilds it with River's WASM.
#
# A separate cargo invocation from River's room-contract/chat-delegate
# co-build: cargo unifies features across the packages of ONE invocation, so
# building the index contract beside them could change River's WASM bytes.
#
# Before a rebuild that changes the bytes, record the committed generation in
# freetalk/index_contracts.toml (scripts/freetalk-add-index-migration.sh),
# freetalk/archive_contracts.toml (scripts/freetalk-add-archive-migration.sh) and
# freetalk/file_contracts.toml (scripts/freetalk-add-file-migration.sh),
# as add-room-contract-migration does for the room contract: every board index,
# every archive and every file move to a new key with its WASM.
#
# Usage: scripts/freetalk-sync-wasm.sh
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

build() {
    local pkg="$1" name="$2"
    echo "Building $pkg WASM with rustc $(rustc --version | awk '{print $2}')..."
    cargo build --locked --release --target wasm32-unknown-unknown -p "$pkg" --target-dir target
    local src="target/wasm32-unknown-unknown/release/$name.wasm"
    local dst="ui/public/contracts/$name.wasm"
    [ -f "$src" ] || { echo "ERROR: Build output not found: $src"; exit 1; }
    cp "$src" "$dst"
    echo "  Copied $(basename "$src") -> $dst"
}

# One cargo invocation each, like River's own: the contracts never share
# a feature resolution.
build freetalk-index-contract freetalk_index_contract
build freetalk-archive-contract freetalk_archive_contract
build freetalk-file-contract freetalk_file_contract
