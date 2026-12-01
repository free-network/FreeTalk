#!/bin/bash
# FreeTalk: record the committed file contract WASM as a legacy
# generation in freetalk/file_contracts.toml, BEFORE a rebuild changes it.
# The UI derives every file's key from (parameters, code), so a new
# WASM moves every file; with the old code hash listed, a client GETs the
# old key and copies the file forward (a file is authorized by its hash).
#
# Usage: scripts/freetalk-add-file-migration.sh PROTOCOL VERSION "description"
#   PROTOCOL: the FileParamsV1::protocol the old WASM served (1 today)
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TOML="$REPO_ROOT/freetalk/file_contracts.toml"
COMMITTED="$REPO_ROOT/ui/public/contracts/freetalk_file_contract.wasm"

die() { echo "ERROR: $*" >&2; exit 1; }
command -v b3sum >/dev/null 2>&1 || die "b3sum not found. Install with: cargo install b3sum"
[ -f "$COMMITTED" ] || die "Committed file contract WASM not found: $COMMITTED"

PROTOCOL="${1:?Usage: freetalk-add-file-migration.sh PROTOCOL VERSION DESCRIPTION}"
VERSION="${2:?Usage: freetalk-add-file-migration.sh PROTOCOL VERSION DESCRIPTION}"
DESCRIPTION="${3:?Usage: freetalk-add-file-migration.sh PROTOCOL VERSION DESCRIPTION}"
CODE_HASH=$(b3sum "$COMMITTED" | cut -d' ' -f1)

if grep -qF "$CODE_HASH" "$TOML"; then
    echo "$CODE_HASH is already in $TOML, nothing to do."
    exit 0
fi

cat >> "$TOML" << EOT

[[entry]]
version = "$VERSION"
protocol = $PROTOCOL
description = "$DESCRIPTION"
date = "$(date +%Y-%m-%d)"
code_hash = "$CODE_HASH"
EOT
echo "Added $VERSION ($CODE_HASH) to $TOML"
