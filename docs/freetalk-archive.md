# FreeTalk archive contracts (design sketch)

Status: draft for discussion. Nothing here is implemented.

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
    batches: BTreeMap<BatchId, AuthorizedArchiveBatch>,       // archivist-signed lists of (MessageId, digest)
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
| Batch, header, seal, tombstone | Signed by the owner, or by a deputy named in the held owner info |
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

Per `merge-laws.md`, a validly signed record that is not admitted is skipped
and dropped, never an `Err`. Examples: a message no batch lists, or a batch
from a revoked deputy. Summaries are `BTreeSet`s of ids, with digests for
ranked records (`contract-summary-determinism.md`).

Revoking a deputy drops that deputy's batches, and with them the messages
they admitted. The owner's client therefore re-signs a revoked deputy's
batches when it sees the revocation. This is cheap: a batch is a list of ids.

## Who archives, and when

The **archivist** is the client of the owner or of any deputy: a background
task in the UI, like River's secret-rotation catch-up. Later, a headless
`riverctl archive` command can do the same.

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

Fixing that means **secret escrow** in the board index: the owner or a deputy
re-seals old secret versions to current members, using the same ECIES blob
format as `AuthorizedEncryptedSecretForMember`. This is phase 4. Until then,
private-board archives work for members who were present.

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
3. **Moderation.** Tombstones, re-batching after a deputy revocation, ban
   policy.
4. **Private boards.** Secret escrow.
5. **Headless archivist** (`riverctl archive`) for boards whose owner is
   rarely online.

## Open questions

- **Freenet's state size limit and retention.** Does an unsubscribed,
  rarely read segment stay on the network? (Plaza added image "renewal",
  which suggests it may not.) This decides segment size, and whether the
  archivist should keep segments alive.
- **Upstream.** River has the same pruning for long-lived rooms. A
  forum-agnostic version (archive segments keyed by room, not by category)
  could be proposed to River, so FreeTalk carries only the category index.
- **Authorized archivists.** Should the owner be able to name archivists who
  are not deputies, for example a bot key? That needs an owner-signed list in
  the board index; deputies cover v1.
