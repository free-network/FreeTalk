#!/bin/bash
# FreeTalk: record the committed archive contract WASM as a legacy
# generation in freetalk/archive_contracts.toml, BEFORE a rebuild changes it.
# The UI derives every archive's key from (parameters, code), so a new
# WASM moves every archive; with the old code hash listed, a client GETs the
# old key and copies its records forward (every record is self-authorizing).
#
# Usage: scripts/freetalk-add-archive-migration.sh PROTOCOL VERSION "description"
#   PROTOCOL: the ArchiveParamsV1::protocol the old WASM served (1 today)
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TOML="$REPO_ROOT/freetalk/archive_contracts.toml"
COMMITTED="$REPO_ROOT/ui/public/contracts/freetalk_archive_contract.wasm"

die() { echo "ERROR: $*" >&2; exit 1; }
command -v b3sum >/dev/null 2>&1 || die "b3sum not found. Install with: cargo install b3sum"
[ -f "$COMMITTED" ] || die "Committed archive contract WASM not found: $COMMITTED"

PROTOCOL="${1:?Usage: freetalk-add-archive-migration.sh PROTOCOL VERSION DESCRIPTION}"
VERSION="${2:?Usage: freetalk-add-archive-migration.sh PROTOCOL VERSION DESCRIPTION}"
DESCRIPTION="${3:?Usage: freetalk-add-archive-migration.sh PROTOCOL VERSION DESCRIPTION}"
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
