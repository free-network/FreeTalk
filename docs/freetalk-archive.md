# FreeTalk archive contracts (design sketch)

Status: implemented in FreeTalk phase 6 (`docs/freetalk-plaza-port.md`,
"Phase 6 decisions", which records where the code departs from this sketch).

## Problem

A FreeTalk board is one River room, which is one contract state. River's
`post_apply_cleanup` keeps the newest `max_recent_messages` messages, ordered
by `(time, id)`. For a board created with `Configuration::forum()` that is
10,000. Cleanup also prunes members who have no messages left. For a forum,
this means:

1. **Old threads disappear.** After 10,000 newer messages, a thread is gone
   for every peer, including its replies, edits and reactions.
2. **Categories disappear too (a latent bug today).** A category is an
   ordinary message (`CONTENT_TYPE_CATEGORY`). Once 10,000 newer messages
   exist, the category record is pruned. Posts that still live in the room
   then point at a category nobody holds. A thread's root post can be pruned
   in the same way while its replies remain.
3. **The proof of authorship goes too.** When their messages go, their
   authors' member records (and the invite chains through them) are pruned,
   so a copy kept elsewhere can no longer be checked against the room.

Raising the cap does not solve this: every peer holds and merges the whole
state, so the cap bounds the cost of every sync.

## Idea

The room stays exactly as River has it and holds the live window. Cold
content is **copied** into append-only archive contracts before the room
prunes it. Readers show the union of the room and its archives,
deduplicated by `MessageId`: an archived message is the same signed
`AuthorizedMessageV1`, byte for byte.

Nothing in River's room state, contract or merge changes, so the patchset
stays rebasable and River's re-key cadence is unaffected. Everything is new
files: one new contract crate and new UI modules.

Compared with Plaza: Plaza moves *live* writes into per-topic and
per-section contracts. That is why it needs authority propagation, Merkle
authority roots and historical authority proofs. Here, live writes still go
to the room, and the archive only receives finished, already-signed records,
so its authority model is small.

## Contracts

One new crate, `contracts/freetalk-archive-contract`, built on `river-core`'s
types and verification (`AuthorizedMessageV1`, `AuthorizedMember`, invite
chain checks, `MemberInfo` deputies). It serves two kinds of state,
selected by a parameter:

```rust
ArchiveParamsV1 {
    protocol: u16,            // 1; bumps when the WASM changes, see "Upgrades"
    board_owner: VerifyingKey,
    category: MessageId,      // [0; 32] for the board-level index
    segment: u32,             // 0 = index for this category, 1.. = segments
}
```

The key is `ContractKey::from_params_and_code(params, code)`, so any reader
can derive every archive key from the board owner's key and a category id.
The room needs no index field, and no River state changes.

### Index (`segment = 0`)

Small, subscribed to by readers, rewritten often.

- **Board-level index** (`category = [0; 32]`): every category record
  (`CONTENT_TYPE_CATEGORY` messages and `ACTION_TYPE_EDIT_CATEGORY` edits), so
  categories never disappear. This alone fixes problem 2.
- **Category index**: one header per archived thread (root id, title, author,
  created, last activity, reply count, the segments holding it), plus the
  number of the newest segment.

Each header is signed by an archivist. Per thread, the highest
`(version, digest)` wins: a version-plus-digest rank, as in
`merge-laws.md`.

### Segment (`segment >= 1`)

Append-only. It holds about 2 MiB or 2,000 messages, whichever comes first
(constants to tune against Freenet's state size limit).

```rust
ArchiveSegmentV1 {
    owner_info: Option<AuthorizedMemberInfo>,                 // owner-signed; names the deputies; highest version wins
    members: BTreeMap<MemberId, AuthorizedMember>,            // only those the held messages' chains need
    batches: BTreeMap<BatchId, AuthorizedArchiveBatch>,       // archivist-signed lists of (MessageId, digest), chained per archivist
    revocations: BTreeMap<MemberId, AuthorizedArchivistRevocation>, // owner-signed frontiers, see "Revoking an archivist"
    messages: BTreeMap<MessageId, AuthorizedMessageV1>,       // the room's own signed records, unchanged
    tombstones: BTreeMap<MessageId, AuthorizedTombstone>,     // moderator removals: drop the body, keep the id
    sealed: Option<AuthorizedSeal>,                           // archivist: segment full, continue at segment + 1
}
```

## Authorization (AGENTS.md hard rule)

Every record is self-authorizing. Anyone can therefore PUT or merge a segment,
and migrating to a new contract key stays permissionless.

| Record | Valid when |
|---|---|
| Member | Invite chain back to `board_owner` (the parameter) |
| Owner info | Signed by `board_owner`. It names the deputies |
| Batch, header, seal, tombstone | Signed by the owner, or by a deputy named in the held owner info. A signer the owner info no longer names counts only through a frontier revocation (below); until one arrives, that signer's records are ignored |
| Message | Author signature verifies, the author's chain is held, **and** a held batch lists its id and digest |

The batch requirement is what stops injection. Without it, a banned or
pruned member could sign a backdated message and push it into the archive,
because the archive cannot replay the room's "member at the time it was
added" check. The archivist only lists messages it saw in the room.

Merge laws hold, because every field only grows or is resolved by a
deterministic rank:
- set union on `members`, `batches` and `messages`;
- a tombstone beats its message;
- the highest-versioned owner info wins;
- the cap is decided in cleanup over sorted batches (`(archived_at, BatchId)`,
  keeping batches until the cap). Nothing depends on arrival order.

### Reject only what the record alone decides

The archive follows `merge-laws.md` (memvault's DESIGN.md §5–6 states the same
rule):

- **Rejected (`Err`)** only for what the record decides by itself: a bad
  signature or a malformed record.
- **Ignored** for anything that depends on other records: a message no held
  batch lists, a batch whose signer has been revoked (see below), a record
  over a cap. It is skipped on arrival and dropped where held, by the same
  rule in both places, so peers that saw records in different orders end
  with the same state. The UI keeps the reason for debugging, like memvault's
  `Materialized::ignored`.
- **Waiting:** a message whose batch has not arrived yet is ignored now and
  admitted when the batch arrives. A merge never `Err`s because of an
  ordering gap.

Summaries are `BTreeSet`s of ids, with digests for ranked records
(`contract-summary-determinism.md`).

### Revoking an archivist: frontiers, not timestamps

Signed times are claims. A contract has no clock, so it must never decide
authority by comparing them. Plaza does this, and a revoked admin or a
banned member can backdate records to before the revocation. The archive
takes memvault's **frontier** rule instead (DESIGN.md §6):

- **Chained batches.** Every batch carries `prev`, the digest of its
  archivist's previous batch (`None` for the first), so each archivist's
  batches form a hash chain.
- **Revocation.** When the owner removes a deputy, the owner's client writes
  an `ArchivistRevocation { archivist, frontier }`. The frontier is the set
  of that archivist's chain heads the owner holds (several if the chain
  forked). It also lists the authority-log heads the owner had seen, so the
  revocation is judged only by its own causal past.
- **The rule.** A batch from a revoked archivist counts only if it is at or
  below a frontier head in its signer's chain. Earlier batches stay valid,
  so the archive keeps its history. A new batch cannot be placed below a
  frontier that already exists, so backdating is useless. Batches the owner
  had not seen yet are ignored; that is accepted, since the archivist was
  being revoked.
- **Deterministic.** Validity depends only on the batches and revocations
  held, never on arrival order or claimed time.

A revoked archivist's earlier batches therefore never need re-signing.

## Who archives, and when

The **archivist** is the client of the owner or of any deputy: a background
task in the UI, like River's secret-rotation catch-up, or headless:
`riverctl freetalk sync <board>` (`FREETALK.md`).

- **Trigger:** the room holds more than 80% of `max_recent_messages`, or a
  thread has been idle for more than N days. Whole threads are archived,
  oldest activity first. Category records go to the board index as soon as
  they appear.
- **What it copies:** the root post, its replies, every action that targets
  them (edits, deletes, reactions), and the member records along their
  authors' chains. It then signs one batch, updates the category index header,
  and seals and rolls the segment when it is full.
- The room prunes as before. The archive copy is already in place.
- **A revived thread:** new replies land in the room. When the thread goes
  cold again, a new batch appends them and the header lists the extra
  segment.

## Reading

- `forum::current_board()` / `BoardView` (FreeTalk-owned) merges the live
  room with the board index and the category indexes, and pages segments in
  lazily when a thread or older page is opened. Actions (edits, deletes,
  reactions) apply across both sources, so an edit in the room still targets
  an archived post.
- **Subscriptions:** only the indexes. Segments are fetched with GET and
  cached locally. A sealed segment never changes.
- **Moderation after archiving:** an owner or deputy tombstone in the
  segment. A ban in the room does not reach the archive by itself. The
  archivist can tombstone a banned member's archived posts when the ban is
  issued (a policy choice; River also removes a banned member's messages from
  the room).

## Private boards

Messages are stored as they were signed: ciphertext under secret version
`v`. A member who holds version `v` in their delegate can read them. A member
who joins later cannot read them today, and has the same limit in the room.

Fixing that takes **chained secrets** (memvault's key epochs, DESIGN.md §6),
kept in the board index so River's room state is untouched:

- On every rotation to version `v`, the owner's client writes a record
  holding secret `v-1` encrypted under secret `v`, signed by the owner.
  Whoever holds the current secret can therefore walk back and unlock the
  whole history. A new member needs only the current secret, which River
  already hands them.
- Each record **names its basis**: the authority state it was written
  against. A member removed before that basis is never handed a key through
  it, even by a peer that has not yet seen the removal.
- Removing a member already rotates the secret in River, so that member
  never learns later secrets, and the chain only ever points backwards.

This is phase 4. Until then, private-board archives are readable only by
members who were present when the messages were sent.

## Upgrades

A change to the archive WASM changes every archive key, as with the room
contract. `protocol` in the parameters selects the code version. The client
keeps a dispatch table (`protocol` to code) and an `archive_contracts.toml`
legacy list like `legacy_room_contracts.toml`, regenerated in the WASM commit
(`freetalk-rebase` skill). Because every record is self-authorizing, any
client can copy an old archive's state to the new key.

## Phases

1. **Board index with categories.** Fixes the orphaned-category bug. One
   contract kind, archivist for category records only.
2. **Category indexes and segments.** Thread archiving and the reader union
   in `BoardView`.
3. **Moderation.** Tombstones, frontier revocation of archivists, ban
   policy.
4. **Private boards.** Chained secrets in the board index.
5. **Headless archivist** (`riverctl archive`) for boards whose owner is
   rarely online.

## Open questions

- **Freenet's state size limit and retention.** Answered (2026-12-01): a
  Freenet node deletes contracts only when its contract storage (about
  1 GB) is full; there is no time-based expiry, so nothing needs a renewal
  timer. The risk is eviction under storage pressure. So segments stay
  small (the 1.5 MiB / 1500-message fill), and a reader or archivist that
  holds a segment and gets a miss on GET PUTs its copy again (the headless
  archivist does; `docs/freetalk-plaza-port.md`, "Headless archivist
  decisions"). The state size limit still decides the segment caps.
- **Upstream.** River has the same pruning for long-lived rooms. A
  forum-agnostic version (archive segments keyed by room, not by category)
  could be proposed to River, so FreeTalk carries only the category index.
- **Authorized archivists.** Should the owner be able to name archivists who
  are not deputies, for example a bot key? That needs an owner-signed list in
  the board index, revoked by the same frontier rule; deputies cover v1. If
  FreeTalk later ports Plaza's roles, model them as memvault-style groups
  (DESIGN.md §9: a grant names a key, a role or a group; group owners manage
  membership; removal carries a frontier), and archivists become one group.
