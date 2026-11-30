# Porting FreeTalk Plaza onto FreeTalk (River base, memvault patterns)

Status: plan for discussion. Nothing here is implemented.

FreeTalk Plaza (github.com/HostFat/FreeTalk-Plaza) is a fork of the
pre-port FreeTalk. It has about 480 commits and 114k lines, with its own board
schema and about a dozen contracts. This plan brings over what is worth having,
on top of this repo's River base, using design patterns from memvault
(`~/plan-ai/memvault/DESIGN.md`) where they fit. It builds on
[`freetalk-archive.md`](freetalk-archive.md).

## What we keep from each side

- **From River:** the room contract unchanged, its current-state membership
  and bans, its merge laws, migrations, encryption, DMs and identity. River
  removes a banned member's messages and decides membership from the current
  owner-rooted state. That is order-independent, and it is why posts never
  need timestamp-based authority.
- **From Plaza:** the features and the UX: roles, moderation, reports,
  polls, restricted categories, images, history and the forum layout. Not its
  schema or its authority model. Plaza decides authority by comparing
  signer-chosen timestamps (`signed_at`, `created_at`), so a revoked role
  holder or a banned member can backdate records past their revocation, and
  `RolesV1::apply_delta` returns `Err` on order-dependent checks.
- **From memvault:**
  - claimed time never orders records or decides authority;
  - revocations carry a frontier;
  - ignore, don't reject;
  - groups as principals;
  - backward-chained key epochs with a named basis;
  - deterministic geneses;
  - files as a genesis plus leaf chunks.

## Architecture

Four planes. The first is River's; the rest are new FreeTalk contracts in new
crates, which keeps the patchset rebasable.

| Plane | Contract | Holds | Written by |
|---|---|---|---|
| Live data | River room (unchanged) | posts, replies, reactions, edits, votes, reports, FreeTalk member records | any member; River's contract enforces membership, bans, signatures, caps |
| Control | **board index** (new) | the authority log: groups, grants, revocations, categories, moderation, key epochs, audit | owner, admins, group holders |
| Cold data | **archive segments** (new, `freetalk-archive.md`) | threads pruned from the room | archivists |
| Blobs | **file contracts** (new) | images | any member, displayed per grants |

The rule that decides where a record goes: **anything a plain member may
write goes into the room** (River checks membership). **Anything that needs
more authority than membership goes into the board index**, where the
authority log can judge it.

### FreeTalk records in the room need no River change

River keeps unknown content types intact (`DecodedContent::Unknown`) and only
the UI interprets them. River's own edits, deletes and reactions already work
this way: they are action messages that readers fold into `actions_state`.
FreeTalk adds its member-writable records as new content types (votes,
reports, poll definitions) and interprets them in `forum::current_board()`.
River's contract and its WASM do not change, so there is no re-key.

### The board index: one memvault-style collection

The board index is the board-level index from the archive design, extended
into the board's control plane. Its address comes from the board owner's key
(`ArchiveParamsV1 { category: [0; 32], segment: 0 }`), so it is a
deterministic genesis: every client derives it and nobody needs to announce
it.

```rust
IndexRecord {
    parents: Vec<RecordId>,    // the index heads the signer held, at most 64
    signer: VerifyingKey,
    body: IndexBody,           // see the table below
    signature: Signature,      // over parents, signer, body
}
RecordId = blake3(record bytes)
```

- **Records form a DAG.** Each record lists every head its writer held, as
  in memvault §3, so a record's causal past is well defined. That is what
  frontiers need.
- **Ignore, don't reject** (memvault §5–6, River `merge-laws.md`).
  - A record is rejected only for what it decides on its own: a bad
    signature or malformed bytes.
  - A record whose parents have not arrived waits.
  - A record whose signer lacks authority at its position is stored and
    ignored, with the reason recorded.
  - Every peer computes the same authority state from the same set,
    whatever the arrival order.
- **Authority is judged at the record's position.** A signer's authority
  comes from the grants in the record's causal past. A revocation carries a
  **frontier**: the heads of the revoked principal's records that the revoker
  held. After a revocation, a record by that principal counts only if it is
  an ancestor of the frontier. Backdating is useless, and two admins revoking
  each other concurrently both lose power.
- **Concurrent records on one subject** (two pins, two moves of one thread):
  a record supersedes those in its causal past, and concurrent ones resolve
  by the highest record id. That is deterministic and order-free.
- **Size:** records are small and the index is never pruned. Per-kind caps
  keep it bounded, and large frontiers are paged as memvault does.

### Materializing a board

`forum::current_board()` becomes a pure function of (room state, board
index, fetched archive segments). Readers apply the index's moderation and
grants to the posts from the room and the archive.

Make it **deterministic and tested**: a property test applies the same
records in random orders and asserts an identical `BoardView`, like River's
fork fuzz and memvault's merge tests.

**What reader-side enforcement means.** Hiding, closing or moving changes
what every FreeTalk client shows. It does not remove bytes: they stay in the
room until pruned, and in the archive until tombstoned. Real removal is
River's: banning the author drops all their messages from the room. Archive
tombstones drop bodies. A moderator purge enforced by the contract would be a
River feature to propose upstream.

## Feature map

Legend:
- **River:** already there.
- **UI:** UI-only.
- **Room:** a new content type in the room.
- **Index:** a record in the board index.
- **Contract:** a new FreeTalk contract.
- **Skip:** not ported.

### Access and authority

| Plaza feature | Where | Design |
|---|---|---|
| Private boards, secret hand-off | River | as is |
| Admins, revoke admin | River + Index | Admins are an index group the owner manages. The owner's client keeps River's deputies in sync (deputies give River-level ban power). Revocation uses a frontier, not Plaza's generation and time pair |
| Roles with powers (edit, delete, close, pin, move, trash, images) and section scopes | Index | memvault §9 groups. A role is a group with owners. A grant is `(principal, powers, scope: categories)`. Removal carries a frontier. "Manage access" means owning the group |
| Reusable invite links | River | River's invitations and public-room admission. Open question: whether FreeTalk should restrict who may invite (River lets members invite) |
| Restricted categories, per-category keys, key rotation, keys in invite links | Index | memvault key epochs: one epoch chain per restricted category. Each epoch is wrapped to the members of the category's group at a named basis, and its predecessor is encrypted under it, so new members unlock the history. Removing a member starts a new epoch. The owner is always a recipient (escrow). Posts in the category are sealed with the epoch key inside their room message |
| Post-quantum (ML-KEM) hybrid | Skip | belongs in River's encryption, propose upstream |
| Ownership transfer, admin-quorum succession, timelock | Skip | River fixes the owner key in the room's parameters. Moving a room belongs to River's contract-upgrade path. A memvault-style offline recovery key could come later |
| Per-board derived identities | Skip | River identity question; revisit upstream |
| Leave board, remove board from list | River + UI | |
| Nickname permissions, nickname requests | Skip | low value. An admin override of display names could be an index record later |
| Freenet Mail address bridge | Skip | |

### Moderation

| Plaza feature | Where | Design |
|---|---|---|
| Pin, close, announce | Index | One record per action. **Close carries a frontier**: the reply ids that count. Replies outside it are hidden, so a backdated reply cannot enter a closed topic |
| Move, merge, split threads | Index | Records naming posts and a target category or thread. Concurrent moves resolve by DAG position, then record id |
| Hide, trash, restore | Index | Hide is a record and restore supersedes it. Content stays in the room or archive, so Plaza's encrypted trash contract and trash keys are unnecessary |
| Purge, illegal content | River + archive | Ban the author (River drops their messages) and tombstone archived copies. A replacement topic notice is an index record |
| Reason codes, typed confirmations, purge audit | Index + UI | Reasons are fields on the records. The index DAG is the audit log |
| Reports | Room | Member-written, so they go in the room, sealed to the moderators' group key (an index key epoch). Resolution is an index record |
| Approval queue, auto-moderated categories | Index | Posts in a moderated category are hidden until an approval record names them |
| Auto-moderated topics (author removes replies) | Room | The topic author's own action records, honored by readers when the topic opts in |
| Warnings | Index | A record shown to the member |
| Suspensions, temporary bans, auto-lift | River + Index | A suspension is a River ban plus an index note. **Expiry is not enforced by claimed time** (contracts have no clock). The client of an owner or moderator issues the unban when the date passes, as memvault renews trusts by hand |
| Deterministic rate limits | Skip | They need trusted time. Keep River's caps plus a UI send cooldown |
| Signed edit history | UI | River keeps edit actions; show them |

### Content and community

| Plaza feature | Where | Design |
|---|---|---|
| Polls | Room | A poll and its votes are content types. A member's newer vote supersedes their older one: ordering one signer's *own* records by its claimed time is safe, since only the signer is affected. Closing is an author record with a **frontier of counted votes**. "Hide results until you vote" is a UI courtesy only: votes are readable in the room |
| Poll edits before the first vote | Room | Valid only when no counted vote is in the edit's frontier |
| Reactions, join an existing reaction | River + UI | |
| Mentions, autocomplete, chips | River + UI | |
| Quote, multi-quote, permalinks, markdown preview and toolbar | UI | |
| Drafts, saved drafts, search with filters | UI | local |
| Unread badges, notifications, per-board notification modes, section subscriptions | UI | local |
| Homepage groups, nested child boards, compact rows, sticky headers, paging, breadcrumbs | UI + Index | layout in the UI. Category nesting and grouping are index category records |
| Link metadata previews | UI | never fetch remote resources from the reader's browser (Plaza's 2026-11-26 security pass fixed IP-leaking markdown images; check ours) |
| Backup and restore, multiple profiles, device reset | River + UI | River's identity export is the base |
| Board sync chip, outcome feedback for every action | UI | |
| Build identity in About | UI | |

### Images

| Plaza feature | Where | Design |
|---|---|---|
| Image upload and display | Contract | memvault §3 files. A file contract's genesis holds name, MIME type, size, chunk size and chunk count. The chunks are leaf records, sealed with the board's or category's epoch key on private boards. The key is derived from the content hash, so identical uploads collapse. Readers check they hold every chunk |
| Per-role and per-section image permissions | Index | an `attach images` power. Readers show a post's images only when its author held the power at the post's index position, or always for public uploads if the owner allows |
| Takedown, denylist, retire | Index | a denylist record. Readers never fetch denied files |
| Formats, metadata stripping, HEIC, crop, rotate, paste and drop, lightbox, thumbnails | UI | |
| Upload queue, retry, renewal | UI | renewal depends on Freenet retention, an open question shared with the archive |

### Scale

| Plaza feature | Where | Design |
|---|---|---|
| Topic contracts, section sharding, profile and member shards, activity contract | Skip | Replaced by the room (live window), the board index and archive segments. Live writes stay in River's room, so the authority-propagation machinery is not needed |
| Topic pages, sealed pages | Contract | archive segments, sealed when full |
| Scale benchmarks | later | measure room, index and segment sizes against Freenet's limits |

### Also skipped

- Plaza's DM contract and DM delegate: River has DMs.
- Windows deploy scripts: `deploy-tool` covers it. A persistent target dir
  for faster deploys could go into deploy-tool itself.
- The development-snapshot warnings.

## Contracts and upgrades

- **River room:** unchanged. No FreeTalk re-key beyond what River does.
- **New crates:** the board index and archive segments (one crate, two
  kinds) and the file contract, all new files. Their WASM lands in the
  generated WASM commit (`freetalk-rebase` skill) with their own legacy lists
  (`archive_contracts.toml`, `file_contracts.toml`).
- **Addresses** derive from parameters and code, so a WASM change moves every
  index, segment and file. `protocol` in the parameters selects the code
  version, through a dispatch table in the client. Every record is
  self-authorizing (signatures, the owner key in the parameters, grants in
  the DAG), so any client can copy a state to its new address, as River's
  `contract-upgrade.md` describes for rooms.

## Phases

| # | Phase | Size | Notes |
|---|---|---|---|
| 0 | Board index foundation: the record DAG, ignore-not-reject, groups, frontier revocation, category records (fixes the pruned-category bug), the materializer with order-permutation tests | L | everything else builds on it |
| 1 | UI-only parity: quote, permalinks, markdown, drafts, search, unread, notifications, layout, feedback layer | M | no protocol work; can run alongside phase 0 |
| 2 | Moderation: pin, close with frontier, announce, move, merge, split, hide and restore, reasons, audit view, role-scoped powers | M | |
| 3 | Reports (sealed to moderators), approval queue, warnings, suspensions with manual lift | M | needs the group key epochs from phase 5 for sealed reports; can ship unsealed on public boards first |
| 4 | Polls | S | |
| 5 | Restricted categories: key epochs, backward chain, named basis, escrow | L | also gives private-board archives their chained secrets |
| 6 | Archive segments and the archivist (`freetalk-archive.md` phases 2–5) | L | |
| 7 | Images: file contract, permissions, denylist, UI tooling | L | after the Freenet retention question is answered |

## Open questions

- **Freenet retention and size limits** for the index, segments and files.
  This decides segment size, image size limits and whether something must
  renew them.
- **Who may invite.** River lets members invite. Does FreeTalk need an
  "access managers only" mode, and can it be done without a River change?
- **Upstream candidates for River:** a moderator purge enforced by the
  contract, post-quantum hybrid secrets, room ownership transfer, and maybe
  the archive itself in a room-level form.
- **Plaza's audit findings.** Its 2026-11-26 security pass found stored XSS,
  IP-leaking markdown images and secret leaks in the UI. Check FreeTalk's
  markdown and link rendering for the same classes before porting Plaza's UI
  code.
- **Working with HostFat.** This plan reuses Plaza's feature design, not its
  code. Agreeing on it would avoid two FreeTalks publishing separately.
