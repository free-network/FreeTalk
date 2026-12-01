---
name: freetalk-rebase
description: Rebase the FreeTalk patchset (branch `freetalk`) onto the latest River main, regenerate its two generated commits (rebrand, WASM + pointer records), verify, and ship. Use when asked to update FreeTalk to a newer River, rebase the patchset, pull in upstream River, or regenerate the generated commits.
---

# Rebasing FreeTalk onto River

FreeTalk is a patchset on River `main` (branch `freetalk`; GitHub
`free-network/FreeTalk` `trunk`). The branch has a fixed shape:

```
main (River) ... → hand-written FreeTalk commits → [generated] chore: apply FreeTalk rebrand
                                                  → [generated] chore: rebuild FreeTalk WASM and sign its pointer records
```

The two generated commits are **never rebased**: drop them, rebase the rest, regenerate
them on top. Their commit messages carry the exact regeneration commands; reuse them.

Read first: `FREETALK.md`, `AGENTS.md`, `.claude/rules/wasm-safety.md`,
`.claude/rules/delegate-migration.md`, and the `freetalk-dev-env` skill (sccache, nix,
Playwright on NixOS).

## 1. Prepare

```bash
git status --short                       # must be clean (untracked target-boards/ is fine)
git fetch origin && git checkout main && git merge --ff-only origin/main
OLD=$(git rev-parse freetalk)
git branch freetalk-before-rebase-$(date +%F) $OLD
REB=$(git log --format=%H --grep='chore: apply FreeTalk rebrand' -1 $OLD)
WASM=$(git log --format=%H --grep='chore: rebuild FreeTalk WASM' -1 $OLD)
git log --oneline -3 $OLD                # REB and WASM must be the last two
```

If anything landed after the generated commits (it happens when work continues on the
tip), move it below them first (step 5 shows the pattern) or include those commits in the rebase.

## 2. Rebase the hand-written commits

```bash
git checkout -b rebase-tmp $REB^         # tip minus the two generated commits
git rebase main
```

Where conflicts come from, and how to resolve them:

| File | Why it conflicts | Resolution |
|---|---|---|
| `ui/src/components.rs` (volatile `value:` audit), `ui/src/util/signal_guard.rs` (site counts) | Exact inventories both sides edit | Keep both sides' entries; recount |
| `ui/src/components/app.rs` | FreeTalk replaces River's three-pane layout with the forum router; River edits that block often | Keep FreeTalk's router block, carry River's new modals/effects over |
| `ui/src/components/conversation.rs` | `pub(crate)` visibility of send helpers; the `ReadOnlyHistory` guards | Re-apply the small FreeTalk hunks to River's new code |
| `legacy_delegates.toml`, `common/legacy_room_contracts.toml`, `scripts/legacy-delegate-gate/manifest.txt` | Only touched by the WASM commit, which you dropped | Should not conflict; if River re-keyed, River's own rows arrive here |
| `Makefile.toml`, `published-contract/contract-id.txt`, `scripts/*republish*`, `ui/Dioxus.toml` | FreeTalk's web contract id `Dr6q4B1…` replaces River's `raAqMh…` | Keep FreeTalk's id |
| `common/src/room_state/{content,message,configuration}.rs` | Titles, categories, `max_title_size` | Keep River's change and FreeTalk's appended fields; new fields stay LAST with `serde(default, skip_serializing_if)` |

After each conflict: `RUSTC_WRAPPER= cargo check -p river-core -p river-ui`.
`git rebase --continue`. Never `git add -A` (WASM).

## 3. Test the rebased hand-written commits

The board index, archive and file WASMs are embedded by `freetalk/client/src/protocol.rs`
(`include_bytes!`; the UI and riverctl both depend on `freetalk-client`), and only the WASM
commit adds them. Put the old ones in the working tree (uncommitted) first, or `river-ui`
and `riverctl` do not compile:

```bash
git show $WASM:ui/public/contracts/freetalk_index_contract.wasm > ui/public/contracts/freetalk_index_contract.wasm
git show $WASM:ui/public/contracts/freetalk_archive_contract.wasm > ui/public/contracts/freetalk_archive_contract.wasm
git show $WASM:ui/public/contracts/freetalk_file_contract.wasm > ui/public/contracts/freetalk_file_contract.wasm
(cd ui && npm ci && npm run build:css)
nix develop -c env RUSTC_WRAPPER= cargo make test
nix develop -c env RUSTC_WRAPPER= cargo test -p river-ui --bins
(cd apps && nix develop .. -c env RUSTC_WRAPPER= cargo test --locked --lib)
```

Source-scan pins (volatile values, signal-guard counts, handler `defer`) fail when River
moved code; fix the inventory or the code, never weaken the rule. If River changed a
string a FreeTalk test or spec pins, see step 4 (the rebrand rules own UI strings).

## 4. Regenerate the rebrand commit

```bash
python3 scripts/freetalk-rebrand.py      # exits 1 with DRIFT lines if a rule no longer matches
```

DRIFT means River reworded or moved a string. For each DRIFT rule: find River's new
wording (`git log -p main -S'<old text>'`) and update or drop the rule. Commit the script change
as a normal commit (`build: update rebrand rules for River <sha>`), then:

```bash
python3 scripts/freetalk-rebrand.py
python3 scripts/freetalk-rebrand.py --check   # must be clean; a 2nd run makes 0 replacements
git diff --name-only | grep -E '\.wasm$|styles\.css$'   # must print nothing
git add $(git diff --name-only)
git commit -F <(git show -s --format=%B $REB)  # then amend the stats line in the message
```

New River UI strings that say "room"/"River" are NOT drift: add rules for them
(user-visible text only; never identifiers, keys, testids, URLs, armour of other apps).

## 5. Regenerate the WASM commit

Follow the command sequence in `git show -s $WASM` exactly. Key points:
- Record River's **current** generation as the next `V<N>` in both legacy lists
  (`add-migration`, `add-room-contract-migration`, plus the manifest line), so a River
  user's rooms carry over into FreeTalk's keys.
- `pointer-records.toml` comes from `$WASM` (keeps versions and FreeTalk's author key
  `river:v1:vk:3Ah7Cwj…`, key file `~/.config/river/web-container-keys.toml`, mode 600).
- Update the `chat_delegate_wasm_is_byte_identical` pin with `b3sum` of the new delegate.
- **FreeTalk's board index contract** (`ui/public/contracts/freetalk_index_contract.wasm`)
  is rebuilt by `scripts/freetalk-sync-wasm.sh`, which `sync-wasm` runs last, in its own
  cargo invocation (so River's co-build stays as River has it). Its legacy list is
  `freetalk/index_contracts.toml`, the analogue of `common/legacy_room_contracts.toml`:
  every index key derives from (parameters, WASM), so a new index WASM moves every board's
  index, and the UI (`ui/src/board_index/protocol.rs`) finds old ones by the listed code
  hashes and copies them forward. Before `sync-wasm`, with the OLD WASM restored, run
  `scripts/freetalk-add-index-migration.sh 1 I<n> "<what changed>"` (it does nothing when the
  hash is already listed); after it, if `b3sum` shows the index WASM unchanged, drop the
  new row again (only previous generations belong there). Add both files to the commit.
- **FreeTalk's archive contract** (`ui/public/contracts/freetalk_archive_contract.wasm`,
  phase 6) is built by the same script, in its own cargo invocation. Its legacy list is
  `freetalk/archive_contracts.toml` (rows `A<n>`): before `sync-wasm`, with the OLD WASM
  restored, run `scripts/freetalk-add-archive-migration.sh 1 A<n> "<what changed>"`, and
  drop the row again if the archive WASM did not change. The file is gitignored like the
  other contracts: add it with `git add -f`.
- **FreeTalk's file contract** (`ui/public/contracts/freetalk_file_contract.wasm`,
  phase 7) is built by the same script, in its own cargo invocation. Its legacy list is
  `freetalk/file_contracts.toml` (rows `F<n>`, empty after phase 7, its first
  generation): before `sync-wasm`, with the OLD WASM restored, run
  `scripts/freetalk-add-file-migration.sh 1 F<n> "<what changed>"`, and drop the row
  again if the file WASM did not change. A new file WASM moves every image to a new
  key; clients walk the list on a miss. Add it with `git add -f` too.
- Commit with `git commit -F <(git show -s --format=%B $WASM)`.

If River's `common/` changes do not affect the WASM, `sync-wasm` still re-keys (new
compiler/deps). That is expected: FreeTalk always ships its own keys.

## 6. Verify and ship

```bash
nix develop -c env RUSTC_WRAPPER= PATH=$HOME/.cargo/bin:$PATH cargo make check-pointer-freshness
nix develop -c env RUSTC_WRAPPER= cargo make test
nix develop -c env RUSTC_WRAPPER= cargo test -p river-ui --bins
```

Then the Playwright suite (`freetalk-dev-env` skill: chromium, firefox, mobile-chrome;
webkit cannot start on NixOS), then:

```bash
git branch -f freetalk HEAD && git checkout freetalk && git branch -D rebase-tmp
```

and the `freetalk-publish` skill (deploy-tool, then `git push --force-with-lease` to
`free-network/FreeTalk` `trunk`).

## Moving late commits below the generated ones

When work lands after the generated commits, restack (proven pattern):

```bash
TIP=$(git rev-parse HEAD)
git checkout -b restack $REB^
for c in $(git rev-list --reverse $WASM..$TIP); do git cherry-pick -X theirs $c; done
python3 scripts/freetalk-rebrand.py && git add $(git diff --name-only) && git commit -F <(git show -s --format=%B $REB)
git checkout $TIP -- ui/public/contracts/room_contract.wasm ui/public/contracts/chat_delegate.wasm \
  cli/contracts/room_contract.wasm ui/public/contracts/freetalk_index_contract.wasm \
  ui/public/contracts/freetalk_archive_contract.wasm freetalk/archive_contracts.toml \
  ui/public/contracts/freetalk_file_contract.wasm freetalk/file_contracts.toml \
  freetalk/index_contracts.toml pointer-records.toml legacy_delegates.toml \
  common/legacy_room_contracts.toml scripts/legacy-delegate-gate/manifest.txt \
  ui/src/components/app/chat_delegate.rs
git commit -F <(git show -s --format=%B $WASM)
git diff $TIP                             # must be empty (or rustfmt-only from the script)
```

`freetalk/client` is client-only (no contract builds it), so moving commits that touch
it is fine; they still change the root `Cargo.lock`, so prove the copy as below.
Only valid when the moved commits do not touch `common/`, `contracts/`, `delegates/`,
`freetalk/index-core`, `freetalk/index-contract`, `freetalk/archive-core`,
`freetalk/archive-contract`, `freetalk/file-core`, `freetalk/file-contract`, or the root
`Cargo.toml`/`Cargo.lock`;
otherwise regenerate the WASM instead of copying it, or prove the copy right: run
`scripts/sync-wasm.sh` with the system cargo (`freetalk-dev-env` skill) and check
`git diff --stat ui/public/contracts/ cli/contracts/` is empty.
