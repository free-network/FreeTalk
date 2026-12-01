# Porting FreeTalk Plaza onto FreeTalk (River base, memvault patterns)

Status: plan for discussion. Phases 0 to 7 are implemented; see their
"decisions" sections.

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

A **restricted category** is the exception to "one board, one room". It is
its own private River room. See "Restricted categories are their own rooms"
below.

### Restricted categories are their own rooms

A category with its own members, its own keys and its own moderators is
exactly what a private River room already is. So instead of FreeTalk-made
key epochs, a restricted category gets a private room, and River's contract
enforces its membership, bans and secret rotation. Ordinary categories stay
in the board's main room. Splitting every category would multiply
identities, invitations and subscriptions for every user, and break moving
posts, to solve a history problem the archive already solves.

- **Owner key.** A River room's only parameter is its owner key, so each
  category room needs its own. It is derived from the board owner's signing
  key and the category id (a BLAKE3 `derive_key` with the context
  `"freetalk category room v1"`, giving an ed25519 seed). The board owner
  can always re-derive it. An owner-signed index record
  `CategoryRoom { category, room_owner_vk }` tells readers where the room
  is.
- **Who belongs.** The category's access group in the board index is the
  source of truth, using the phase 0 groups. The room's member list follows
  it.
- **Sync job.** A reconciler compares the index's groups with each category
  room and fixes the difference. It is idempotent, and safe for several
  admins to run at once, because River merges the result.
  - Invites members of the access group, using their existing board key, so
    their identity stays the same across rooms.
  - Removes or bans members dropped from the group. River then rotates the
    room's secret.
  - Copies board-level bans from the main room into every category room.
  - Makes board admins and the category's moderator group deputies of the
    room.

  It runs in the client of the owner or an admin, and later headless
  (together with `riverctl archive`). Admins can invite as members and ban
  as deputies. Only the owner, who holds the derived keys, can change
  deputies.
- **Moderators.** The category's moderator group maps to the room's River
  deputies, so bans inside the category are enforced by the contract.
  Finer powers (pin, close, move) are still index grants (phase 2).
- **Reading.** The materializer merges the main room, the category rooms the
  reader belongs to, and their archives. A category room is subscribed only
  by its members.
- **Moving posts.** River signs messages to their room (`MessageV1`
  contains `room_owner`), so moving a post into or out of a restricted
  category means a moderator reposts a copy and hides the original. The
  copy credits the original author but is not their signature.
- **Delay.** Until the sync runs, a member dropped from the group can still
  read and post in the category room. River removes their messages once the
  ban lands. If every admin is offline, nothing syncs, which is why the
  headless reconciler matters.
- **Fallback.** If River rooms turn out not to fit (see open questions), the
  earlier design (chained key epochs in the board index) remains possible.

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
| Restricted categories, per-category keys, key rotation, keys in invite links | River + Index | Each one is its own private River room, with a derived owner key, membership from an index access group, and a sync job (see "Restricted categories are their own rooms"). River handles keys and rotation |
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
| Image upload and display | Contract | memvault §3 files. A file contract's genesis holds MIME type, size, chunk size and chunk count, the content hash and each chunk's hash; the key is the genesis's hash, so identical uploads collapse and every byte authorizes itself by its hash. The chunks are leaf records, sealed with the room's River secret on private boards (the content hash then keyed, so the id names no plaintext). Readers check they hold every chunk. Done in phase 7 |
| Per-role and per-section image permissions | Index | an `attach images` power. Readers show a post's images only when its author holds the power for the post's category now (posts have no index position, as for approvals), or always if the owner switched public uploads on |
| Takedown, denylist, retire | Index | a denylist record (`RetireImages` on the whole board). Readers never fetch denied files |
| Formats, metadata stripping, HEIC, crop, rotate, paste and drop, lightbox, thumbnails | UI | PNG, JPEG, WebP, GIF; canvas re-encode strips metadata (GIFs: extensions stripped, frames kept); HEIC only where the browser decodes it |
| Upload queue, retry, renewal | UI | No renewal timer: Freenet evicts contracts only when a node's store (about 1 GB) is full, never by age. Files stay small (4 MiB cap) and whoever holds a whole verified copy (the uploader, any reader) PUTs it again when a GET misses |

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
| 3 | Reports (private to moderators), approval queue, warnings, suspensions with manual lift | M | private reports go into a moderators-only category room from phase 5; they can ship visible to all on public boards first |
| 4 | Polls | S | |
| 5 | Restricted categories as private rooms: derived owner keys, `CategoryRoom` index record, access and moderator groups, the sync job, reading several rooms, repost-to-move | L | private-board archives still need the chained secrets from `freetalk-archive.md` phase 4 |
| 6 | Archive segments and the archivist (`freetalk-archive.md` phases 2–5) | L | |
| 7 | Images: file contract, permissions, denylist, UI tooling | L | done; retention answered (storage-pressure eviction only) |

## Phase 0 decisions

Phase 0a (the board index contract and its library, no UI) is implemented in
`freetalk/index-core` (crate `freetalk-index-core`) and
`freetalk/index-contract`. Where it fills a gap in this plan or in
`freetalk-archive.md`, or departs from them:

**Crates.** Both crates are members of the root workspace. A separate
workspace (like `apps/`) would keep the root `Cargo.lock` untouched, but the
UI in phase 0b must depend on `freetalk-index-core`, which would then be
built from two lockfiles with two resolutions of river-core's dependencies.
In the root workspace the lock gains only the two path packages, and a
co-build of `room-contract` and `chat-delegate` stays byte-identical to the
committed WASM. Check with the toolchain the WASM commit names (rustc
1.97.0-nightly 2026-04-16, the system `cargo`): the flake's rustc 1.100.1
does not reproduce the committed WASM even on an untouched tree.

**Parameters.** `IndexParamsV1 { protocol: u16, board_owner, category:
Option<MessageId>, segment: u32 }`. River's `MessageId` is a 64-bit hash, not
32 bytes, so the board-level index is `category: None`, not `[0; 32]`.
Protocol 1 serves only the board-level index (`None`, segment 0); every
contract call with other parameters returns an error.

**Records.** CBOR (ciborium). `RecordId = blake3` of the record's canonical
encoding, signature included. The signature covers `("freetalk-index/v1",
board_owner, parents, signer, body)`: bound to the board, so a record cannot
be replayed into another board, and not to `protocol`, so a state copies
unchanged to a later protocol's address. Signatures are checked with
`verify_strict`. Ids, keys and signatures encode as CBOR byte strings. Body
variant and `Power` names are wire format. Golden vectors for a record, its
id and the summary are in `tests/golden_test.rs`. Limits a record decides
alone: at most 64 parents, strictly ascending; 1024 frontier ids inline and
per page, 32 pages; 64 principals per group; 64 categories per grant; names
128 bytes, descriptions 2048.

**State and what is stored.** The state is the set of held records,
encoded in id order. Only a malformed record or a bad signature is an
`Err`, plus the work bounds below. A record is held when it is signed by
the owner, or when all its ancestors are held and complete, its signer is
named as a key by an `AdminAdd`, `GroupCreate`, `GroupAdd` or `Grant` in its
causal past, and its causal past holds fewer records of its kind than the
kind's cap. Every condition reads only the record and its ancestors, which
its id fixes, so peers agree whatever the order. Consequences:

- **Pending is owner-only.** An owner record whose parents are missing is
  held as pending (listed in the summary and in `AuthorityView::pending`,
  applied when the parents arrive). A non-owner record without its
  ancestry would be unauthorized data (AGENTS.md: include the authorization
  in the delta), so it is skipped and arrives again with its ancestors:
  deltas are topological prefixes.
- **A key nobody named cannot write to the index at all.** A named key
  without the needed power is stored and ignored with a reason.
- **Merge of held states is set union**, so commutativity, associativity,
  idempotence and delta idempotence hold exactly (property tests over random
  multi-replica histories, including backdating). Order independence is
  tested as "any delivery order and partition, plus the network's
  summary/delta sync, ends in the same bytes and view".
- `validate_state` requires the canonical encoding and a state the storage
  rule keeps whole.

**Caps and work bounds.** Per kind, judged in the record's causal past and
for non-owner records only (the owner's client enforces its own): admin 128,
group 256, group membership 2048, grant 512, category 1024, frontier page
256. A held state holds at most 4096 records and a delta 256 (a merge past
these is an `Err`, a work bound). With parents = all heads a causal-past cap
is a cap on the index. It does not bound width: a named key that writes
many concurrent records can fill the index to 4096, after which merges that
would pass it fail. Revoking the key does not remove what it wrote. Open
for phase 2: a per-signer bound that no arrival order can change.

**Folds** are not written in phase 0: `IndexRecord::sign` refuses more than
64 parents. An index that ever holds more than 64 heads cannot be written to
until folds exist.

**Summary and delta.** The summary is the heads of the complete part plus
the pending ids (not every id). A delta is every held record not at or
below a summary head and not pending, ancestors first, trimmed to 256.

**Authority.** No `ComposableState`: the state is one set, so the core
crate has plain `merge`, `apply_delta`, `summarize`, `delta`, `validate` and
`materialize`. The materializer returns `AuthorityView { owner, admins,
groups, grants, categories, pending, ignored: BTreeMap<RecordId, Reason> }`
with `Reason` one of `NotAuthorized`, `MissingPower(power)`, `Revoked`,
`UnknownTarget`, `BadFrontier`.

- The owner holds every power. Only the owner adds admins; the owner **or an
  admin** removes one (two admins revoking each other must be possible). An
  admin holds every power, creates groups, adds and removes group owners, and
  grants and revokes. Group owners add and remove members. `ManageAccess` is
  data only: phase 0 has no delegated granting.
- An entry (admin add, group entry, grant) counts for a record when it is in
  the record's causal past and no effective removal that saw it ends it: the
  record must be at or below the removal's frontier. For an ordinary record
  every effective removal counts; a removal is judged only by its own causal
  past. So mutual concurrent revocations both end, and a revoked admin can
  still take another admin down with a backdated removal (as in memvault; it
  never keeps power, and the owner can re-add). Re-adding after a removal
  restores the key for records after the new add.
- Frontier entries must be in the removal's causal past; pages must be
  parents and `FrontierPage` records by the removal's signer. Otherwise the
  removal is ignored (`BadFrontier`).
- Groups nest (a principal is a key or a group). Each group is explored once
  per question, so a cycle admits nobody through itself. Owners of a group
  are not its members.
- A grant with no categories covers the board. At a record's position the
  scope matches the record's category or the parent it names; `has_power`
  (now) also matches any ancestor in the current category tree.

**Categories** are index-native records `Category { category: MessageId,
content: Option<CategoryContentV1> }`, keyed by the id of the room's
category message so posts keep resolving, with River's own
`CategoryContentV1` as the body (`None` retires the category). Embedding the
room's signed message verbatim was rejected: checking it needs the author's
member record and invite chain, which River prunes along with the author's
messages, so the index would have to hold room member records forever, and
the authority to edit a category would be split between room deputies and
the index. The owner's or an admin's client mirrors room categories into
index records (phase 0b). A category record needs `ManageCategories` for the
category or its parent. Concurrent records on a category resolve as the plan
says: the maximal valid ones, then the highest id.

**Example data.** `freetalk_index_core::fixtures::example_index()` builds a
fixed index for the sample board and for tests: owner, an admin, a revoked
admin, a "Moderators" group containing a nested "Helpers" group, a
category-scoped grant and a board-wide one, a frontier revocation with a
record before it that stands and a backdated one that is ignored, an edited
category, a subcategory, a category edited through the nested group's
grant, and a pending owner record.

**Cost.** Native, release: validating a 4000-record state takes about
125 ms (mostly signatures), a merge into an empty state 110 ms, materialize
4 ms. The contract WASM is 440 KB and imports only `__frnt__fill_buffer`, as
the room contract does.

**Phase 0b** (the index in the app, `ui/src/board_index/`) filled these gaps:

- **WASM and keys.** The contract is committed as
  `ui/public/contracts/freetalk_index_contract.wasm`, built by
  `scripts/freetalk-sync-wasm.sh`, which `scripts/sync-wasm.sh` runs last in
  a cargo invocation of its own: cargo unifies features across one
  invocation, so building it beside River's co-build could move River's
  bytes. It lands in the generated WASM commit. The UI embeds it
  (`include_bytes!`) and the web build also serves it from `public/`, about
  440 KB each. A board's index key is
  `ContractKey::from_params_and_code(IndexParamsV1 { protocol, owner, None,
  0 }, code)`.
- **Dispatch and legacy generations.** `PROTOCOLS` maps protocol to code and
  carries only the current protocol's WASM. Earlier generations are listed by
  code hash in `freetalk/index_contracts.toml` (empty today), mirroring
  `common/legacy_room_contracts.toml`, and appended by
  `scripts/freetalk-add-index-migration.sh` before a rebuild. The UI parses
  it with a line parser (it has no `toml` dependency; a test keeps the file
  valid). When the current key answers NotFound, the client GETs the legacy
  keys once and pushes what they hold to the current key: any client may,
  every record being self-authorizing.
- **Sync.** Every board in `ROOMS` (local-only boards and local example
  indexes excluded) is GET with `subscribe` while connected, and asked again
  after a reconnect. An index that exists is also sent an explicit Subscribe
  until a `SubscribeResponse` confirms it: `freenet local` 0.2.168 answers a
  subscribing GET without subscribing, and answers a GET of an unknown
  contract with the error `missing contract: <id>`, which the client reads as
  NotFound. The client keeps `remote`, the union of what the network
  has shown it, and pushes the held state's difference as an UPDATE delta, or
  a PUT of the whole state when the index does not exist yet, then re-reads
  after 8 s and resends with backoff (15 s doubling to 5 min) until a read
  confirms it. Anti-entropy instead of a request queue, because the node's
  errors carry no request id. A 3 s timer drives it, outside every signal;
  the views read snapshots written from `defer`. Answers reach it through
  guarded early returns in River's response handler, as `discover_index`'s
  do.
- **Writers.** Nothing is written before the index answered (so the client
  knows what the network holds), nor while disconnected, nor for local
  boards. The owner's client adds River's deputies as index admins and
  removes index admins who are no longer deputies, with the heads of their
  records it holds as the frontier. The owner's, an admin's or a
  `ManageCategories` holder's client mirrors the room's authorized categories
  that the index lacks. A River category edit is mirrored only while the
  index still holds the category's original content, so an index-native edit
  is never reverted by an older room version; a category deleted in the room
  is retired, and a retired one is never re-created from the room. A
  category edited in this UI is written to the index as well as the room.
  Every rule compares the effect with the index first, so the writer is
  idempotent (`write_all` runs it to a fixed point; tests run it twice).
  **Private boards mirror no categories:** the index is a public contract
  and their category names are sealed in the room.
- **Signing.** Records are signed with the room's `self_sk` in the UI. The
  chat delegate has no generic signer (each `Sign*` request is typed), and
  adding one changes the delegate WASM, so a device whose key lives only in
  the delegate writes nothing to the index.
- **Materializer.** `board_view(room, index)`: categories are the room's ∪
  the index's by id; where the index names one, its winning record decides
  name, description, icon, color and parent and marks it edited if that
  differs from the room's; a retired one is hidden (its posts go to the
  root); an index-only category is ordered by its oldest post (the index has
  no time), else the epoch. The output is sorted by (time, id) and reactors
  are sorted, so it is a pure function of the room state and the record set;
  `board_view_is_order_independent` shuffles the room's messages and delivers
  the records in random orders and partitions.
- **Example data.** The sample board's index is the fixture signed with the
  board's own keys (a new member, Rita, is the revoked admin) and overrides
  the room's General and Announcements; Off-topic exists only in the index,
  with a room post filed under it. The example data's forum board gets the
  fixture with its owner and deputy but keeps the fixture's category ids, so
  all its index categories are index-only and the room's keep their names.
  Both are local indexes, never synced and never written.

Still open after 0b: how a room post's position is placed against the index
DAG for the later powers; a board opened read-only by `?room=` link reads no
index (it is not in `ROOMS`); editing or deleting an index-only category in
the UI sends a room action for a message the room does not hold (the index
edit applies, the delete does nothing); an index whose heads exceed 64
stops this client's writes until folds exist.

## Phase 1b decisions

Phase 1b (drafts, search, unread, notifications, the feedback layer and the
build identity) is UI-only and browser-local; nothing under `common/`,
`contracts/`, `delegates/` or `freetalk/` changed, so no WASM moved. The
records and their storage keys are in FREETALK.md, "Local storage".

- **Storage.** `localStorage` under `freetalk:*`, JSON, each record bounded.
  The gateway's sandboxed iframe has no `localStorage`, so there drafts,
  read marks and follows last only for the page's lifetime. Persisting them
  through the chat delegate (its generic key store, which needs no delegate
  change) is the follow-up.
- **Unread** keeps River's one marker per room for what River counts (board
  list badges, the tab title, River's notifications) and adds FreeTalk's own
  marks beside it: a floor per board, started at River's marker the first
  time the forum shows the board, plus a read time per thread. Messages are
  compared by their senders' claimed (clamped) times: a display hint only.
- **Notifications** reuse River's per-board mode (All, Mentions & replies,
  Muted, stored and synced by River) and River's browser notifications.
  FreeTalk adds followed categories, which notify in Mentions & replies mode
  too (one guarded call in River's gate), and a list (`#/notifications`)
  whose items are the unread messages the mode lets through, so reading a
  thread clears them. Nothing logs message text.
- **Feedback layer.** Every forum action is a record that follows River's
  outbox entry (signing, failed), then the board (sent), then the node:
  confirmed when an `UpdateResponse` summary, a GET state or an update
  notification lists the message ids (three non-consuming calls in River's
  response handlers). Board index writes follow the index's anti-entropy
  (`IndexSync`). Failures toast with Retry; a failed post stays visible where
  it will land. Boards that never sync (local boards, `no-sync` builds) end
  in "kept on this device only". Records are memory only, like the outbox.
- **Build identity** is the commit, build time, web app contract and the
  code hashes of the embedded room contract, chat delegate and board index
  (with its protocol), in About from the status bar.

## Phase 1c decisions

Phase 1c (the forum layout, and drafts that outlive a reload on the
published site) changed the board index contract; River's room contract and
chat delegate WASM did not change (checked by co-building with the WASM
commit's toolchain).

- **Storage through the chat delegate.** Drafts, read marks and follows
  (`freetalk:{drafts,read,notify}:v1`) go to River's chat delegate with its
  generic `StoreRequest`/`GetRequest`, as River keeps its own markers, so
  the delegate WASM is untouched. Reads come from memory; River's
  delegate-present point (where the avatar seed is read) triggers one load,
  merged with what the session wrote before it (union: drafts by slot, newer
  wins; read marks by maximum; follows), and later writes are stored
  debounced (400 ms); a load that fails is tried again 30 s later, and
  the drafts view's `data-storage` names the store in use. The delegate
  re-keys with every WASM change and
  River's migration carries only River's keys, so a delegate without the
  `freetalk:store:v1` marker is given what the two newest legacy delegates
  hold. `localStorage` is used only where there is no delegate (`no-sync`
  and example builds, or no answer within 20 s), and the console says when
  that fallback fires; values found there move into the delegate. River's
  files gained one call (`chat_delegate.rs`) and one branch that keeps the
  response handler from warning about FreeTalk's keys.
- **Layout is a field on the category record**, not a new record kind:
  `IndexBody::Category { category, content, layout: Option<CategoryLayout> }`
  with `CategoryLayout { group, order, is_group }`, every field optional and
  left out when empty, appended last. A record without a layout encodes
  byte-identically to phase 0 (a golden test with bytes the phase 0 code
  produced). The parent stays in River's `CategoryContentV1`, which could
  not grow without changing `common/`. Authority is the category record's
  (`ManageCategories` on the category or its parent); readers ignore what
  they cannot use (a group that does not exist, a group on a subcategory).
- **Home-page groups are category records with `is_group`**: index-only
  headings with a name, a description and an order, keyed by a random
  category id. A top-level category names its group by that id. A group
  exists without members (the empty group shows "No categories in this group
  yet"); retiring it leaves its categories ungrouped. Categories in no group,
  or in a group that is gone, are listed last under "Other categories".
- **Order**: ascending by `order`, then those without one in their natural
  order (time, then id), the same for groups. A content-only edit (from the
  category row, or River's edit mirrored by the writer) keeps the layout the
  index holds; the editor writes an empty layout to clear one.
- **Nesting**: any depth. A parent the board does not show (deleted,
  retired, never arrived) puts the category at the top level, as before. A
  parent loop, which index records can make, is cut at its lowest id, so
  every reader shows the same tree.
- **Paging**: 20 threads and 20 top-level replies per page (a reply's own
  replies stay with it), in the URL as `/page/<n>` (page 1 is the plain
  route), clamped to the last page. A reply's permalink computes its page.
- **Rows and header**: categories and threads are compact rows (inline
  description, subcategory links, thread and post counts; title, excerpt,
  author, replies, newest activity); each list view has a sticky header with
  the breadcrumbs (board › parents › category › post), and every other board
  route (members, latest events, admin, search) shows the breadcrumbs too.
- **Editor**: the admin view's "Categories and groups" section sets parent,
  group and order and manages groups, for the owner and admins only, and not
  on private boards (the index is public; their categories are sealed in
  the room). Its writes join the feedback layer as a category edit's do;
  example boards' local indexes take the records at once.
- **Public read-only view**: the address bar follows the visitor
  (`?room=…#/board/<b>/post/<p>[/reply/<r>]` or `…/category/<c>`), and a
  reload opens the same place.
- **Example data**: the example index has two groups (Archive empty), two
  ordered categories, a category three deep and an orphan; the sample board
  and `?forum-layout=1` (an example board you own, so the editor works) have
  a category whose list pages and a thread whose replies page.

## Phase 2 decisions

Phase 2 (moderation) adds one index record kind and its materializer, the
UI for it, and example data. It changed the board index contract (a new
generation, `I2` in `freetalk/index_contracts.toml`); River's room contract
and chat delegate WASM did not change (checked by co-building with the WASM
commit's toolchain).

- **One record kind.** `IndexBody::Moderate { action, reason }`, appended as
  the last variant, so every earlier record encodes, signs and hashes as
  before (the existing golden vectors are unchanged; a new one pins it).
  `ModAction` is pin/unpin, announce/unannounce, close (with a frontier of
  reply ids)/reopen, move, merge, split, hide, trash, restore, retitle and a
  purge's replacement notice; every record carries a `ModReason` (a code and
  optional text, left out when empty). Limits a record decides alone:
  reason text 512 bytes, titles 256 bytes on one line, notices 2048 bytes,
  close frontiers 1024 ids (a thread with more replies cannot be closed
  until frontiers page). Non-owner moderation records share a cap of 2048 in
  a record's causal past, inside the index's 4096 records.
- **Authority at the record's position, judged against the room.** A
  moderation record needs a power (pin and announce: `PinPosts`; close and
  reopen: `ClosePosts`; move, merge, split: `MovePosts` for where the post
  is and for its destination; hide: `HidePosts`; trash: `ManageTrash`;
  restore: whichever of the two the record it supersedes needed; retitle:
  `EditPosts`; notice: `HidePosts` for its category). The power is judged as
  for every ordinary record: grants and group entries in the causal past,
  every effective revocation counted, never a claimed time. The category is
  where the post was **at that position**: the room's place, changed by the
  moves, merges and splits in the record's causal past, so a moderator
  scoped to A may act on a post moved into A only after seeing the move.
  Announce needs the power for the whole board. A grant on a category covers
  its subcategories through the board's current category tree (room ∪
  index), which the reader passes in with the posts (`BoardPosts`).
  Unauthorized records are held and ignored with a reason (`MissingPower`,
  `Revoked`, `UnknownTarget` for a post or category the reader does not
  hold); the storage rule is unchanged, so a merge never fails for them.
- **No scope field.** A record does not claim the category it acts in: the
  materializer computes it, so a moderator cannot misstate it. Only the
  purge notice names a category, because its post is gone from the room;
  if the room still holds the post, it must be in that category.
- **Supersession.** Records on one subject of one post (pin, announce,
  close, visibility, place, title, notice) supersede those in their causal
  past; of the concurrent ones left, the highest record id wins. An ignored
  record supersedes nothing. A merge loop (two threads merged into each
  other concurrently) keeps the room's place of its lowest moved post, the
  same rule at a position and now. `materialize_board` is a pure function of
  the record set and the posts; a proptest on random three-replica
  histories with grants, revocations and every action checks any delivery
  order and partition gives the same view.
- **Moderation carries no authority.** `AuthorityView` skips moderation
  records (no grant depends on them); their verdicts are
  `ModerationView::verdicts`, which need the room's posts.
- **Close.** The frontier is every reply the closer's client shows in the
  thread. Replies outside it are hidden with their own replies, whatever
  time they claim, and the thread offers no reply; reopening shows them
  again. A reply sent before the close but not yet seen by the closer is
  hidden too, and so are the replies of a thread merged into a closed one.
- **Reading.** `board_view` applies the view after the index's categories:
  moved posts take their new parent, retitled and split threads their
  title, hidden and trashed posts leave the lists with their replies (the
  admin view lists them with Restore), pinned threads head their list,
  announced threads head every list of the board, and a purge notice stands
  where its post was. The view is memoized per board by a hash of the
  record ids and the posts.
- **Edit power** is retitling only: the index is public, and changing a
  post's body would put the new text there; River's own edits stay the
  author's.
- **Purge** writes the notice record, then opens the author in River's
  member modal, whose Ban (River's ban flow, unchanged) removes their
  messages. Offered to the owner and admins.
- **Roles** are the phase 0 groups and grants: the admin view creates a
  group, adds and removes members, and grants or revokes moderation powers
  for the whole board or one category. A member removal or grant revocation
  carries, as its frontier, the heads of the affected keys' records this
  client holds. Moderators who are not admins get a Moderation link to the
  admin view (the trash list and the log).
- **UI writes.** Records queued from the UI are written when this client
  may: moderation when it holds a moderation power somewhere (the
  materializer then judges the post), roles when it is the owner or an admin
  (or a group's owner for its members). Destructive actions (hide, trash,
  merge, split, purge) ask for their name typed out. **Not on private
  boards**: reasons, titles and notices would be public in the index.
- **Audit view.** The admin view's moderation log is the index DAG newest
  first (reverse topological order: depth, then id): who, what, the target
  post's title, the reason, a close's or revocation's frontier, and why every
  client ignores a record.
- **Example data.** `fixtures::add_example_moderation` on the sample board
  and the `?forum-layout=1` board: a pin, an announcement, a close with a
  reply backdated before the counted ones, a reopen, two concurrent moves,
  a merge then a retitle of its target, a split, a hide undone by a restore,
  a trash by a moderator whose grant is then revoked, a purge notice, and
  four ignored records (a missing power, the revoked moderator's later
  record, the revoked admin's later record, a scoped helper outside her
  category).

Still open after phase 2: the per-signer width bound (a moderator with
standing can still fill the index; revoking them does not remove what they
wrote); folds (an index with more than 64 heads stops writes); paged close
frontiers; and moderation on private boards (it needs the reasons sealed,
for example with a moderators' key epoch, phase 3).

## Phase 3 decisions

Phase 3 (reports, the approval queue, warnings, suspensions, thread
authors' moderation, and the moderators' key epochs) changed the board
index contract (a new generation, `I3` in `freetalk/index_contracts.toml`);
River's room contract and chat delegate WASM did not change (checked by
co-building with the WASM commit's toolchain), and nothing under `common/`
changed.

- **Index records, appended last.** `IndexBody::KeyEpoch`, `Member`
  (warn, suspend, lift) and `Resolve`; `ModAction::Approve` and `Reject`;
  `CategoryLayout::moderated` (left out when false). Every earlier record
  encodes, signs and hashes as before (the existing golden vectors are
  unchanged; new ones pin a warning and an approval). Caps: key epochs 256
  in a record's causal past; member notes and resolutions share
  moderation's 2048. Limits a record decides alone: 256 recipients and 64
  chained epochs per epoch, 48-byte wraps, 16 links per resolution, member
  notes 2048 bytes.
- **Key epochs** (memvault §6). An epoch is a fresh 32-byte key for a
  scope: the board's moderators (owner, admins, every key holding
  `HidePosts` anywhere) or a group's members. Each recipient gets it
  wrapped with River's ECIES (`river_core::ecies::encrypt_secret_for_member`,
  unchanged, deterministic; its plaintext is the key itself, the condition
  its zero nonce needs). It chains backwards: each earlier epoch the writer
  can open is sealed under the new key, so whoever holds the current epoch
  opens every earlier one, and a key left out of an epoch opens nothing
  after it. Owner or admin; for a group also its owners.
- **The basis is the record's position.** The wraps must name members of
  the scope in the epoch's causal past (removals counted there), the chain
  only earlier epochs of the scope, and the number must be one past the
  highest chained one; otherwise the epoch is ignored (`Reason::BadEpoch`),
  even the owner's. An epoch written concurrently with a removal takes
  effect, but it reaches a removed key: `AuthorityView::needs_rotation`
  then holds, `sealable_epoch` refuses it, and the next owner's or admin's
  client rotates (the writer runs `writer::rotation` after the mirror rules,
  with a key from the browser's CSPRNG). A joiner also triggers a rotation,
  and reads every earlier report through the chain.
- **Reports are sealed to a public key.** A reporter holds no epoch, so
  each epoch publishes the X25519 public key derived from its key, and a
  report is sealed to it (`seal::seal_to`: the ephemeral secret derives
  from the sender's key, the epoch and the plaintext, so it needs no
  randomness and never repeats; AES-256-GCM with a nonce derived from the
  key and the plaintext). A keyring counts a key only if it matches its
  epoch's public key. The crypto is the index core's `seal` feature, which
  only the UI and tests enable: the contract carries none of it.
- **Reports live in the room** as a FreeTalk content type (1001; FreeTalk's
  types start at 1000, clear of River's planned 6 and 7): the reported
  post, a reason code and text, all sealed. Non-moderators see nothing, not
  even a count. They are River messages, so they are pruned with the
  room's window and removed with their author's ban: **a report by a banned
  member cannot exist** in a room (the example shows a report about a
  banned member's purged post instead). On a private board River seals the
  whole message again. River's conversation view and notifications skip
  FreeTalk's types (one guard each); River's unread marker still counts
  them, so a report can mark a board unread. Reporting is offered on public
  boards, like moderation, and only while an epoch reaches exactly the
  moderators or a subset (a joiner who cannot read yet leaks nothing).
- **Resolution** is an index record by a moderator: resolved or reopened,
  the action taken, and links to the moderation records about the post that
  took effect (at most 16). Records on one report supersede those in their
  causal past; concurrent ones resolve by the highest id. It names the
  report's message id, so the index shows *that* a report was resolved and
  its note, not what it said.
- **Approval queue.** A category whose index layout has `moderated`: a
  thread filed directly in it shows once an `Approve` record names it
  (`ManageTrash` for its category at the record's position), unless its
  author holds `ManageTrash` there now (the owner, admins, approvers: their
  threads skip the queue, judged now, since room posts have no index
  position). `Reject` keeps it hidden and supersedes an approval (and vice
  versa). Replies inside a waiting thread wait with it. The author sees
  their own waiting or rejected thread, marked; moderators see both lists
  in the admin view. Set with the category editor's Approval switch, on
  public boards only (the index is public).
- **Warnings** are `Member::Warn` by a moderator: shown to the warned member
  as a banner under every list's header, listed in the admin view and the
  moderation log. A warning stands after its signer loses power (judged at
  its position).
- **Suspensions** are `Member::Suspend { until }` beside River's ban (owner
  or admin; the admin view's Suspend writes the note, then opens River's
  member modal for the ban). `until` is the signer's claimed intent and
  authorizes nothing: an owner's or admin's client shows the suspension as
  "due for lift" once its own clock passes it. **River has no unban**
  (bans leave only when their issuer is removed, or at the cap), so Lift
  records the end in the index and the ban stays in the room; an unban is an
  upstream candidate.
- **Thread authors' moderation** is a second room content type (1002): the
  thread's author opts the thread in, then hides or unhides replies in it.
  Readers honour only the thread author's own records, and order one
  author's records by its claimed time (it affects nobody but that author,
  as the plan says for poll votes). A hidden reply leaves with its own
  replies; the thread shows how many, and its author can show them again.
- **Sealed moderation reasons on private boards are not done.** The
  epochs make it cheap in the core (seal a reason to the moderators'
  epoch), but moderation is still public-boards-only in the UI, and
  sealing reasons alone would not hide what the records do. Left for when
  private boards get moderation.
- **Example data.** The sample board: Introductions (moderated) with a
  waiting, an approved and a rejected thread; epochs before and after the
  helper leaves the moderators; four reports (sealed to the old epoch, which
  the helper still opens; resolved with a link to the purge notice; open;
  sealed to an ignored epoch, so nobody opens it); a warning; a suspension
  due for lift and one not yet; a thread whose author hid a reply, and an
  ignored hide by someone else; an ignored record of each new kind (an
  epoch by a non-admin, one wrapped to a non-moderator, an approval without
  `ManageTrash`, a warning by the revoked admin, a suspension by a
  moderator, a resolution by the revoked trash moderator). The example
  data's forum board (you are a member): your own waiting, approved and
  rejected threads, and a warning to you.

Still open after phase 3: an unban in River (suspensions cannot end in the
room); sealed reasons and moderation on private boards; reports counted by
River's unread marker; the per-signer width bound and folds from phase 2.

## Phase 4 decisions

Phase 4 (polls) is UI only: nothing under `common/`, `contracts/`,
`delegates/` or `freetalk/` changed, so River's room contract and chat
delegate WASM and the board index WASM are unchanged (checked by
co-building with the WASM commit's toolchain).

- **Three room content types** (`ui/src/components/forum/polls.rs`, golden
  byte tests): a **poll** (1003) is a thread or a reply of its own type:
  its parent (category, post, reply or none), a title, the question
  (Markdown, the post's text), 2 to 10 options of at most 120 bytes,
  distinct and on one line, single or multiple choice, and "hide results
  until you vote". A **vote** (1004) names the poll, the version it was
  cast on and the chosen options; none withdraws it. A **poll change**
  (1005) is the poll author's `Edit` (a new spec and the votes its author
  had seen) or `Close` (the votes that count). A poll that breaks the spec
  rules, and any edit that does, is ignored, not rejected.
- **A poll is a post.** `board_view` makes a poll message a `ForumMessage`
  (its current version's title and question) and counts it in
  `BoardView::polls`, so it is filed, listed, paged, searched, moderated,
  approved and marked unread like any thread or reply. River's text edits
  do not apply to it and the forum does not offer them; River's delete
  does. Thread rows show a poll badge.
- **Why a poll is not attached to a post.** The composer cannot name the
  post it sends: a message id is the hash of the signed message, known
  only after the outbox signs it. A poll of its own type needs one message.
- **Votes.** Of a member's votes on the poll's current version, the newest
  by its claimed time, then id, counts (ordering one signer's own records,
  which affects only that signer). A vote naming an option the version
  does not have, or several on a single-choice poll, is ignored and
  supersedes nothing. Non-members' votes never enter the room, and River
  removes a banned member's.
- **Versions.** Every vote names the version (the poll's id, or the edit's)
  it was cast on and counts only on that version. An edit takes effect
  only if every vote in its frontier is one the room holds and that did not
  count on the version it replaces; a frontier naming a pruned vote cannot
  be checked and fails. The UI offers Edit only while no vote counts, with
  every held vote as the frontier. An author who claims not to have seen a
  vote can still edit; the votes on the old version then stop counting and
  their voters are told to vote again. That is the author's own poll, and
  it shows "edited".
- **Close.** The earliest close (by its author's claimed time, then id)
  wins, with at most 4096 votes in its frontier. Only votes in it count,
  so a vote backdated to before the close stays out. Edits after the close
  are ignored. A close by anyone else is ignored. The poll's author is the
  only one who closes it (moderators close threads through the index, which
  stops replies, not votes).
- **Hiding results** is a UI courtesy: results show to whoever voted, to
  the poll's author, and to everyone once closed. Every poll and the
  composer say that votes are readable by anyone who can read the board.
- **Pruning.** River's window trims votes and polls like any message, with
  no exemption. A pruned vote stops counting (results count what the room
  still holds); a pruned poll takes its votes' meaning with it; a close
  whose frontier names pruned votes counts the rest.
- **Example data.** `forum_fixture::add_example_polls` on the sample board
  (General chat) and the example forum board (Development): single choice
  with a changed vote, a ten-option reply poll, multiple choice with your
  vote and a vote for a missing option, closed with a backdated vote
  outside its frontier, edited before any vote, an edit after a vote, and
  hidden results. The sample board now starts five days back: with the
  polls, its newest messages claimed future times, which are shown as
  "now" and made `board_view_is_order_independent` fail.
- **River files touched:** `components.rs` (the volatile-binding audit
  lists the poll fields) and one guard in `conversation/history_scroll.rs`:
  a write River defers to the conversation's own `opening_snap_done`
  signal now checks it with `try_peek`. FreeTalk's routes unmount River's
  conversation (leaving Latest events), and the write could then run on a
  dropped signal and panic (`forum-reports.spec.ts` on Firefox, about one
  run in ten). An upstream candidate; `forum/routes.rs` pins the guard.

Still open after phase 4: anonymous or secret ballots (they need the
key epochs or a blind scheme); polls on private boards are sealed with the
room secret like any message but not hidden from members.

## Phase 5 decisions

Phase 5 (restricted categories as their own private River rooms) changed
the board index contract (a new generation, `I4` in
`freetalk/index_contracts.toml`); nothing under `common/`, `contracts/` or
`delegates/` changed, and River's room contract and chat delegate WASM are
byte-identical (checked by co-building with the WASM commit's toolchain).

- **One record kind, appended last.** `IndexBody::CategoryRoom { category,
  room_owner_vk, access, moderators }` (`moderators` left out when `None`),
  its own `Kind::CategoryRoom`. Earlier records encode, sign and hash as
  before (the existing golden vectors are unchanged; a new one pins it).
  The plan named only the category and the room key; the access group and
  the moderator group (both phase 0 groups, by their `GroupCreate` ids) are
  fields of the same record, so one owner record says where the room is and
  who belongs, and the groups must be groups in its causal past
  (`UnknownTarget` otherwise). **Only the owner's records count**: anyone
  else's is held (a named key may store at most 64, the kind's cap) and
  ignored as `NotAuthorized`. Records on one category supersede those in
  their causal past; concurrent ones resolve by the highest id.
  `AuthorityView::category_rooms` holds the winners;
  `category_room_members` is the access group's keys, the admins and the
  moderator group's keys (the board owner is the room's owner, not a
  member); `category_room_deputies` the admins and the moderator group.
  A proptest checks any delivery order and partition gives the same view.
- **The derived key.** `category_room_key(board_owner_sk, category)` =
  ed25519 seed `blake3::derive_key("freetalk category room v1", sk (32
  bytes) || category id (River's 64-bit hash, little-endian))`, behind the
  index core's client-only `seal` feature (the contract never derives).
  Test vectors pin it. It is derived only on the board owner's clients
  (making a category restricted, and adding a room another of the owner's
  devices created), and kept only where River keeps the owner key of a
  room the user owns: `RoomData::self_sk`, and the delegate's signing-key
  store, as River's room creation does.
- **The room** is created by River's own `create_new_room_with_name`
  (private, `Configuration::forum()`), named after the category, with a
  sealed description `FreeTalk restricted category <board>/<category>` so a
  client recognizes it before any index names it. Category rooms are in
  `ROOMS` like any room (River syncs, stores and migrates them), and the
  board lists, notifications, search and the board index sync skip them
  (`category_rooms::is_category_room`).
- **Identity across rooms: yes.** The open question is answered without a
  River change: the room owner signs a member record for the invitee's
  existing board key, and wraps the room secret to it for every version it
  holds. River's inactivity prune keeps a member who holds the current
  version's blob, so the invite stands before the invitee writes anything.
  The invitee needs no invite link: a client whose board key is in a
  category's member set adds the room with that key (`import_room`, like
  River's identity import) and River's synchronizer fetches it.
- **The sync job** (`category_rooms::reconcile`) is a pure plan over the
  index's view, the category room's state and the board room's enforced
  bans, and an apply: invite (owner), remove (ban, then the owner rotates
  the secret), copy the board's bans, add and drop deputies (owner). It is
  idempotent (a second plan is empty) and two owner devices running it at
  once converge through River's merge (tested). It runs every 15 s on a
  connected client for the boards it owns or administers, and from the
  admin view's Sync now. **Admins can only ban** (as the room's deputies):
  an admin's invite carries no owner-signed secret blob, so River would
  prune the invitee at once. Invites and deputies wait for the owner's
  client; the admin view says how many changes wait for it. The headless
  reconciler is not done.
- **Removal is a ban.** River has no plain removal and no unban, so a key
  dropped from the access group is banned in the room, and adding it back
  is shown as blocked ("River has no unban"). The plan said "removes or
  bans".
- **Reading.** `forum::board_view_merged` takes the board room, its index
  and the category rooms this client holds: the posts of each category it
  reads are filed under the category (a top-level message of the room is a
  thread there), the derived owner posts as the board owner, and authors
  the category room does not name are named from the board room (the same
  key, so the same member id). Polls, reposts and edit histories come
  along; FreeTalk's other room records (reports, thread authors' hiding)
  inside category rooms are not read yet. Posts, replies, edits, reactions,
  polls and votes about a restricted category or anything in it go to its
  room (`BoardView::room_for`).
- **Non-members see the name only** (with "Restricted: no access"), not
  nothing: the category is in the board's room and its public index
  anyway, and hiding it would make the board's tree differ by reader. The
  category page says why it shows no posts, and Post is disabled there.
  Board-room posts filed under a category before it was restricted still
  show to every board member (they are readable by every member anyway);
  a moderator moves them into the room.
- **The delay is shown.** The category says "You were removed from this
  category's access group, waiting for sync" to a removed member the room
  still holds, "Waiting for the owner's sync to invite you" to a new one;
  the admin view lists every pending change ("Remove Dave (removed from
  access, waiting for sync)"), the last run on this device and what waits
  for the owner. Nothing syncs while no owner or admin client is open.
- **Moving posts** into or out of a restricted category is a repost: a
  FreeTalk room record of its own type (1006, `forum::repost`) in the
  destination room, carrying the original's title, text, author id, name
  and time, signed by the moderator and shown as "Moved here by X:
  originally posted by Y ... signed by X, not by Y", then a phase 2 hide of
  the original. The Move dialog does this when the destination is in
  another room, and refuses a restricted category the moderator is not in.
  For posts in a category room, the moderation actions that write the
  post's words into the public index (retitle, split, purge notice) are not
  offered, and merges stay within one room. Moderation stays public-boards
  only, as in phase 2.
- **Private boards.** The index is public, so the restricted category's
  groups are named "Restricted category: access/moderators" there rather
  than after the category.
- **Example data.** The sample board: Staff room (restricted, its room on
  the owner's device with the owner's and Carol's threads, Bob's reply,
  Alice's repost of Carol's post from General whose original is hidden,
  the board's bans copied, Alice and Bob deputies, Dave removed from access
  and waiting for sync), Vault (restricted, empty) and an ignored
  `CategoryRoom` by the admin. The example forum board: Moderators' lounge,
  whose access group you are not in, and an empty Archive vault.

Still open after phase 5: the headless reconciler (with `riverctl
archive`; done since as `riverctl freetalk sync`, "Headless archivist
decisions"); reports and other FreeTalk records inside category rooms;
unread and notifications for category rooms (River counts them per room,
the forum does not merge them into the board); an unban in River, so a
removed key can come back; board handover (every derived key comes from
the board owner's secret); archives of private rooms (`freetalk-archive.md`
phase 4).

## Phase 6 decisions

Phase 6 (archive segments and the archivist: `freetalk-archive.md` phases
2 to 5) adds two crates, `freetalk/archive-core` and
`freetalk/archive-contract`, a new contract WASM
(`ui/public/contracts/freetalk_archive_contract.wasm`, its legacy list
`freetalk/archive_contracts.toml`, built by `scripts/freetalk-sync-wasm.sh`
in its own cargo invocation), and two board index record kinds (a new
index generation, `I5`). Nothing under `common/`, `contracts/` or
`delegates/` changed; River's room contract and chat delegate WASM are
byte-identical (checked by co-building with the WASM commit's toolchain).

- **Own crates, not the index's.** The doc's "one crate, two kinds" would
  have put messages, members and batches beside the index's DAG and grown
  the index WASM with River's message verification. An archive is not a
  DAG of authority records: it is a set of River records admitted by
  archivist batches. So `ArchiveParamsV1 { protocol, board_owner,
  category: Option<MessageId>, segment }` (`None` holds threads at the
  board root; a different code than the index, so no clash with its
  parameters), segment 0 a category's index of thread headers, 1 and up
  the segments. Protocol 1 serves every category and segment.
- **Archivists are index grants, carried into every archive.**
  `IndexBody::ArchivistGrant { key }` and `ArchivistRevoke { grant,
  frontier: BTreeSet<ArchiveHead { category, segment, batch }> }`, owner
  only (anyone else's is held and ignored, a named key may store 64,
  `Kind::Archivist`), appended last with golden vectors. An archive never
  reads the index: it holds copies of the owner-signed grant, revocation
  and `CategoryRoom` records, each checked alone with
  `IndexRecord::check(board_owner)`. Deputies are not archivists by
  themselves (the doc's rule): the owner's client grants every index admin
  and revokes a grant whose key is no longer an admin, with the heads of
  the archivist's batch chains it holds as the frontier. A batch names its
  grant, so a key re-granted after a revocation writes under the new grant;
  the owner writes under no grant.
- **Batches.** `ArchiveBatch { prev, grant, signer, body, signature }`,
  signed over the domain `freetalk-archive/v1`, the board owner, category
  and segment (not the protocol), chained per signer through `prev`.
  Bodies: `Messages { messages: id -> (digest, len), members: id ->
  digest }`, `Headers` (segment 0 only), `Tombstones` and `Seal { next }`
  (segments only). Digests are 16-byte BLAKE3 of the record's CBOR. A
  revoked grant's batch counts only at or below a frontier head; anything
  the owner had not seen is ignored, never re-signed.
- **What is held** is decided by one normalization of the candidate set
  (`state.rs`): owner records an archive reads; authorized, chained
  batches, admitted in `(chain depth, id)` order while the caps allow
  (512 batches, 2000 messages and 2 MiB of listed message bytes per
  segment, 4096 headers per index, 2000 tombstones); member records
  listed by an admitted batch (lowest digest of the listed ones, so a
  member nobody listed cannot displace one); messages listed with their
  digest and length, not tombstoned, whose `room_owner` is the board owner
  or a held `CategoryRoom` key of this category, and whose signature
  verifies against the author's key through an invite chain back to that
  room owner; then only the members those chains need; member infos by
  `(version, signature digest)`, verified by the member's or the room
  owner's key. Only a malformed or badly signed batch or owner record is an
  `Err`; the rest is skipped and reported (`Ignored::{NotAuthorized,
  Revoked, Waiting, OverCap}`), never stored. Merge is set union plus that
  normalization; a proptest delivers a two-archivist history with a purge
  and a revocation in random orders and partitions and requires the same
  bytes, idempotence and summary/delta convergence. `validate_state`
  requires the normalized, canonically encoded state.
- **Summary and delta.** `ArchiveSummary` holds `BTreeSet`s of authority,
  batch, member and message ids, and member infos' `(version, digest)`.
  A delta is every missing batch and authority record (both capped), and
  at most 512 messages with the members their chains need.
- **The archivist** (`archive-core`'s `client` feature, never in the
  contract) is a pure planner over the room and the archives the client
  holds: when the room holds 80% of `max_recent_messages`, every thread
  with a message among the oldest `count - 60%` is archived whole (River
  prunes oldest first); Archive now archives every thread. A thread is a
  root and everything whose parent chain reaches it (replies, River's
  actions, polls, votes, poll changes, reposts, thread authors' hiding);
  join events, reports (sealed to moderators) and categories (the index's)
  are not archived. Segments fill to 1500 messages or 1.5 MiB (under the
  contract's caps), then a `Seal` and the next segment. Revived threads
  append to the newest segment and their header lists it. The planner is
  idempotent (tests run it twice). On the UI it runs every 20 s on the
  owner's client and on keys with a standing grant, for the board's room
  and each category room the client holds (a category room's archive is
  its category's).
- **Purges.** Posts named by an owner's or admin's purge notice in the
  index, and archived posts by members the room bans, are tombstoned where
  an archive holds them; a purged root's header is marked removed. Hidden
  and trashed posts stay in the archive and are hidden by the index's
  moderation, as in the room (restorable).
- **Reading.** `current_board()` adds the archived messages (byte-for-byte
  River messages), their members and member infos to copies of the board's
  room and of each category room before `board_view_merged` reads them,
  memoized by a fingerprint. So edits, reactions, polls, moderation,
  approval and paging apply across room and archive, and a pruned author
  is named from the archive. Archived posts by members the room bans and
  tombstoned ones are left out. `BoardView::archived` marks them (a badge
  in thread rows and the thread view). Category indexes of every synced
  board are fetched and subscribed; segments are fetched (GET, never
  subscribed) only for the categories a reader opens or a thread is in,
  and every segment on an archivist's client. A permalink to a pruned
  thread finds its category in the headers and loads it. Answers are
  routed through `board_index`'s delivery functions, so River's response
  handler is unchanged. The read-only `?room=` view reads no archives.
- **Private boards.** Archived messages stay the room's ciphertext;
  headers' titles are River `SealedBytes` under the room's current secret
  (kept unchanged while they open to the same text, since sealing is
  randomized). The doc's chained secrets were not added: River already
  keeps every secret version record in the room, a River invitation
  carries every version its inviter holds (`collect_invitation_secrets`),
  phase 5's invites wrap every held version, and every rotation
  (`build_rotation_encrypted_secrets`) back-fills every held version to
  every current member. So a member who joins later opens archived content
  under older versions, at the latest after the next rotation, the same as
  the room's own history. A chain in the index would matter only if River
  dropped old versions; it remains the fallback.
- **Example data.** The sample board's Off-topic (index-only) holds 22
  archived threads by you and Zoe (a member the room no longer holds) over
  three segments of 18 messages (two sealed), Rita's kept thread, and a
  purged one; Rita's grant is revoked with her first batch as the
  frontier, and her later batch is ignored (the admin view lists it); the
  Staff room's archive is ciphertext with a sealed title; the Vault's index
  is empty. The example data's forum board gets the same Off-topic
  history. Archive now works on both (local archives).
- **River files touched:** `ui/src/main.rs` (`mod archive;`) and
  `ui/src/example_data.rs` (one call); nothing else.

Still open after phase 6 (done since: "Headless archivist decisions"): the
headless archivist. The planner and the archive types are in `archive-core`
(`riverctl` could depend on its `client` feature), but `riverctl archive <board>` also needs the reader for
FreeTalk's content types (in `ui/src/archive/reader.rs` and the forum's
decoders), per-archive GET/PUT/UPDATE with the legacy walk, the index read
for grants, and the category room sync job of phase 5, none of which the
CLI has; not done. Also open: Freenet's retention of rarely read segments
(nothing renews them; answered since: storage-pressure eviction only, see
"Open questions"); a per-signer bound on archivists' batches (two
archivists may archive the same message twice, which costs segment space);
the `?room=` read-only view; FreeTalk's other room records inside category
rooms (as in phase 5).

## Headless archivist decisions

`riverctl freetalk sync <board>` runs a board's background jobs without a UI
(`FREETALK.md`, "Running the archivist headless"): the phase 6 archivist and
the phase 5 category room sync, for a board whose owner key, or an admin's,
riverctl holds. Nothing under `common/`, `contracts/` or `delegates/` changed,
and no contract WASM changed (River's room contract and chat delegate, the
index and the archive WASM are byte-identical: the moved code is client-only
and no contract builds it).

- **One CLI shape: `riverctl freetalk sync`.** Not `riverctl archive`: the
  command runs three jobs (archivist, category room sync, index writer);
  `--no-archive`, `--no-category-rooms` and `--no-index` skip one;
  `--archive-now` is the admin view's Archive now. A `freetalk` subcommand group keeps riverctl's River commands as they
  are (`main.rs` gains one enum arm).
- **Shared code moved, not copied: `freetalk/client` (`freetalk-client`).**
  FreeTalk's room record codecs (reports, thread authors' moderation, polls,
  votes, poll changes, reposts), the archivist's `RoomReader`, the index's
  and archives' contract keys with the legacy-list walk, the archivist's job
  (`build_job`, `plan`, `grant_records`, `chain_heads`) over a plain
  `RoomInput`, and the phase 5 plan. The UI's modules re-export them and
  keep only what reads signals or `RoomData`. The crate embeds the
  committed index and archive WASMs (the UI did before), so it is built
  only on top of the generated WASM commit, like `river-ui`.
- **The category room sync's apply is a pure function** (`reconcile::deltas`)
  returning River deltas in order: bans; the owner's rotation after a removal
  from a private room (River's own construction: `derive_room_secret` and
  `build_rotation_encrypted_secrets`, so it converges with the app's and the
  chat delegate's rotations); invites with the room secret wrapped for every
  held version; the owner's member info with the deputies. Each delta is
  checked against a local copy before it is sent. The UI keeps its
  `RoomData` apply (it also updates the in-memory secrets and the cached
  member info); a test checks both end in the same room.
- **Keys.** The board key is riverctl's stored identity for the board (the
  `--signing-key-file` override applies). On the owner's key, each category
  room's owner key is derived as the app derives it and checked against the
  index's `CategoryRoom`; it is used in memory only and never written to
  `rooms.json`, so riverctl's other commands see no new rooms. On an admin's
  key, a category room the admin is not yet a member of is skipped (the
  owner's pass invites the admin first).
- **Transport.** Rooms go through `ApiClient` (River's generation anchor,
  migration and heals); the index and the archives through a WebSocket of
  their own (`cli/src/freetalk/node.rs`), one request at a time, GETs
  without subscribing: a pass re-reads what it needs, so there is nothing to
  keep subscribed. A GET miss (`NotFound`, or `freenet local`'s
  `missing contract` error) walks the legacy lists newest first and merges
  what it finds; the pass then PUTs the merged copy to the current key.
- **The owner's index writer runs headless too** (`freetalk-client`'s
  `writer`, moved from `ui/src/board_index/writer.rs`), before the grants:
  on the owner's key the index's admins follow River's deputies, so a
  deputy added in River gets its admin record and archivist grant in the
  same pass; on the owner's or an admin's key the room's categories are
  mirrored and the moderators' key epoch rotates (`--no-index` skips it).
- **Re-PUT on a miss (retention).** Freenet evicts contracts only when a
  node's storage is full. In loop mode a `Syncer` keeps every archive it
  read; an archive it saw on the network and now misses is PUT again from
  its copy (reported as `re_put`). `--once` holds nothing between runs, so
  only loop mode repairs evictions; the board index is re-PUT the same way.
- **Safe beside the app.** A pass reads every archive the archivist may
  write (category indexes, the segments their headers list, the chain of
  seals from segment 1) before planning, as the app waits for every tracked
  archive to answer. Writes are signed records the contracts merge, so the
  app and riverctl running the same jobs converge; a pass with nothing to
  do writes nothing (tested). Two archivists may still list the same message
  twice (the open per-signer bound of phase 6).
- **riverctl publishing.** riverctl now depends on FreeTalk's path-only
  crates, so `cargo publish -p riverctl` would fail in this tree. FreeTalk
  never publishes riverctl (it already builds on FreeTalk's own river-core);
  River's release workflow is unchanged and its version untouched.
- **Fixtures.** `freetalk-client`'s `fixtures` feature builds a board at a
  10-message cap with a standing archivist grant (the admin), a revoked one
  (Rita), and a restricted category whose private room has a pending invite
  (Alice) and a member removed from its access group (Dave). The crate's
  tests and riverctl's (`cli/src/freetalk/tests.rs`, against an in-memory
  node that merges like the contracts) run passes over it.
- **River files touched:** `cli/Cargo.toml` (dependencies), `cli/src/lib.rs`
  (`pub mod freetalk;`), `cli/src/main.rs` (the `Freetalk` arm); the root
  `Cargo.toml` (a workspace member) and `Cargo.lock` (the new crate's
  entries). The UI's FreeTalk modules re-export the moved code.

Still open after this: riverctl cannot create a restricted category's room (the app's
`make_restricted` does); a cached copy across `--once` runs (so a timer
could repair evictions too).

## Leftovers decisions

The leftovers of phases 2 to 5 changed the board index contract (a new
generation, `I6` in `freetalk/index_contracts.toml`) and, because the
archive contract carries copies of owner-signed index records, the archive
contract (its first legacy row, `A1` in `freetalk/archive_contracts.toml`). Nothing under `common/`, `contracts/` or `delegates/`
changed; River's room contract and chat delegate WASM are byte-identical
(checked by co-building with the WASM commit's toolchain).

- **Folds.** `IndexBody::Fold` (appended last, `Kind::Fold`, cap 256 in a
  non-owner record's causal past) carries nothing but 2 to 64 parents.
  `IndexState::sign_next` and `write` fold the lowest heads, 64 at a time,
  while more than 64 remain, then sign the record on what is left; every
  writer (freetalk-client's `write_all`, the UI's `edit_local`, `write_now`
  and queued edits, riverctl's grants) goes through them. Signing is
  deterministic, so two devices of one key folding the same heads write the
  same folds. Any key with standing may fold; the storage rule is the one
  every record follows. The phase 0 limit ("an index with more than 64
  heads cannot be written to") is gone. Archive segments need no folds:
  batches chain per signer through one `prev`, so an archive has no
  head-width limit.
- **Per-signer bound.** A non-owner record is held only if its causal past
  holds fewer than `MAX_SIGNER_RECORDS` (1024) records by its signer. The
  rule reads only the record's ancestry, so merge stays set union and the
  merge laws hold exactly; it bounds everything one key writes in sequence
  (an honest client, or a compromised one running the normal writer,
  cites every head it holds). The materializer applies a non-owner
  signer's first 1024 records in topological order (depth, then id) and
  ignores the rest as `Reason::SignerCap`, the same on every peer.
  **Width cannot be bounded in storage.** Records a key writes side by side
  on the same parents are indistinguishable to any rule that reads only a
  record and its ancestry, and any rule that reads the whole set either
  drops honest records that cite a dropped one (in this DAG nearly every
  later record descends from every earlier one) or breaks associativity
  (a record dropped on one peer for a reason only that peer saw cannot be
  told apart from one never seen). So a key with standing can still store
  up to the 4096-record work bound by writing concurrently; what it writes
  past 1024 does nothing.
- **Revocation and compaction.** Decided: readers ignore (as before, a
  revoked principal's records count only at or below the revocation's
  frontier), and nothing drops them from storage, for the same reason: a
  revocation that dropped the revoked key's later records would drop every
  honest record citing them. The per-signer causal-past bound limits what a
  revoked key can still add in sequence. A real compaction is a copy to a
  fresh index generation that leaves out records nothing cites and every
  reader ignores; the legacy walk copies whole states today, so that is
  not done.
- **Paged close frontiers.** `ModAction::Close` gains `pages` (left out
  when empty): `IndexBody::ReplyPage { entries }` records (appended last,
  sharing `Kind::FrontierPage`'s cap of 256) that must be parents of the
  close and signed by its signer, else the close is ignored as
  `BadFrontier`. At most 32 pages, so a close counts up to 33 × 1024
  replies. `sign_close` (and `sign_next` for an oversized close, which is
  what the UI's Close sends) writes the pages side by side on the folded
  heads and the close on the pages.
- **Paged poll closes.** A poll close is a room message, and River's forum
  messages hold 10,000 bytes, so a close could name about 1,000 votes, not
  the 4,096 readers allowed. `PollChange::Close` gains `pages: { set,
  count }` and `PollChange::ClosePage { set, counted }` is appended: the
  author's pages of the set, lowest ids first, `count` of them, add to the
  frontier; someone else's page is ignored; a pruned page's votes stop
  counting, as a pruned vote does. `close_changes` splits at 900 votes,
  and the poll view sends the pages before the close.
- **Category rooms' records.** Reports (1001) inside a restricted
  category's room are read with the board's (with the board index's
  epochs), their authors as the board knows them; thread authors' hiding
  (1002) applies in the category room's own view and its "show again"
  list is carried into the board's. The board list's badge sums River's
  count over the board's room and the category rooms this client holds,
  under the board's mode; `#/notifications` lists their posts as the
  board's; River's gate notifies a thread in a followed restricted
  category; a category room follows its board's notification mode (one
  guarded early return in `Rooms::notification_mode`).
- **Reports and unread.** In All mode the board's badge no longer counts
  FreeTalk's own records (thread authors' hiding, votes, poll changes), and
  counts reports only for the board's moderators. River's tab title still
  counts them (River's code, untouched).
- **Moderation on private boards.** The index carries no readable words for
  a private board: reasons (moderation, suspensions, lifts, resolutions)
  are sealed to the moderators' current key epoch (`Sealed::Epoch`, the
  index core's AES-256-GCM `seal`); titles (retitle, split), purge notices,
  warnings and the layout editor's category content to the board room's
  River secret (`Sealed::Room`). The plan said titles to the moderators'
  epoch too; but then members could not read a retitled thread's title,
  so they go to the room, which every member reads anyway. A warning is
  for the warned member, so it goes to the room too. The new fields
  (`ModReason::sealed`, `sealed_title`, `sealed_text`,
  `Category::sealed`) are appended last and left out when `None`; a sealed
  category record keeps its parent readable (authority reads it) and
  empty strings beside it. `forum::sealed` seals in the UI's one index
  writer (`category_admin::write`) and opens on reading: titles, notices
  and categories with the room's secrets, reasons with the moderators'
  keyring. A member sees what moderation does (hidden posts hidden, a
  closed thread closed, the new title) and "Reason sealed to the
  moderators" in place of a reason. A reason with text needs the
  moderators' epoch on this device; without it only a code can be given.
  Moderation, roles, reports, the approval queue and the category layout
  editor are no longer public-boards-only. Structure still shows: that
  categories exist, their parents, groups and order, who moderates, and
  which (opaque) post ids were acted on.
- **Smaller items.** A moderation record's power is judged on the category
  tree at its position (each category's parent from the winning valid
  index category record in its causal past, else the room's:
  `BoardPosts::room_categories`), not on the current tree. The read-only
  `?room=` view now reads (never writes) its board's index, so moderation
  and layout apply to visitors, and its root lists the index's home-page
  groups. The admin view's index panel and log name a restricted category
  without an index category record (or a private board's sealed one) as the
  board shows it. The moderation log collapses runs of records by one
  signer that say the same (a burst, folds) and pages at 100 rows.
- **Example data.** The sample board: a moderator key's burst of 1030
  concurrent records (six past its bound), folded by the owner's next
  write, and "Megathread" closed with all of its 1,112 replies (most
  pruned) on a page; a poll closed on a page (also on the example forum
  board, with a 70-record burst); in the Staff room, Carol's hidden reply
  and her report. `?private-moderation=1`: two private boards with sealed
  moderation, one seen by an admin and one by a member. riverctl's fixture
  board can widen its index (`HeadlessBoard::widen`).
- **River files touched:** `ui/src/components/app/document_title.rs`
  (`unread_candidate_messages` is `pub(crate)`), `ui/src/room_data.rs`
  (one guarded early return in `Rooms::notification_mode`),
  `ui/src/example_data.rs` (the big thread, the leftovers' records, the
  `private-moderation` fixture, a poll count in a test).

Still open after the leftovers: a storage bound on width (see above);
compaction by copy-forward; the `?room=` view's archives (it reads the
index, not the archives); River's tab title counting reports; a private
board's category layout on the sample board (only the example-data
fixture has one); a per-signer bound on archivists' batches.

## Phase 7 decisions

Phase 7 (images) adds two crates, `freetalk/file-core` and
`freetalk/file-contract`, a new contract WASM
(`ui/public/contracts/freetalk_file_contract.wasm`, first generation, its
legacy list `freetalk/file_contracts.toml` empty, built by
`scripts/freetalk-sync-wasm.sh` in its own cargo invocation), and two board
index record kinds (a new index generation, `I7`; the archive contract
carries index records, so it moves too, `A2`). Nothing under `common/`,
`contracts/` or `delegates/` changed; River's room contract and chat
delegate WASM are byte-identical (checked by co-building with the WASM
commit's toolchain).

- **The file contract authorizes by hash, not by signature.** Its
  parameters are `FileParamsV1 { protocol, file }`, `file` being the BLAKE3
  hash of the genesis's canonical CBOR. The genesis (`mime`, `size`,
  `chunk_size`, `chunk_count`, `content_hash`, one hash per chunk, and the
  room secret's version when sealed) must hash to the parameter, and each
  chunk to its entry, with its exact length. So nobody can put other bytes
  under a key, and the contract needs no keys (AGENTS.md's authorization
  rule, met by content addressing). A genesis or chunk with the wrong hash
  is an `Err` (wrong by itself, like a bad signature); a chunk that arrives
  without its genesis is skipped, and a delta always carries the genesis to
  a peer that lacks it. Merge is a set union under one genesis: the merge
  laws hold by construction (proptest over partitions, orders and
  groupings, plus summary/delta sync). The summary is `{ genesis: bool,
  chunks: BTreeSet }`. Golden vectors pin a genesis, its id and a sealed id.
- **The plan's genesis had a name; this one has none.** A name would make
  two uploads of one image different files. The post's reference carries
  the alt text instead, and the reader sniffs the format.
- **Identical uploads collapse.** The genesis is a deterministic function of
  the bytes (64 KiB chunks always), so two uploads of one image derive one
  key; the example's duplicate post shows it.
- **Caps.** 4 MiB per file (`MAX_FILE_BYTES`), 64 KiB chunks (4 to 256 KiB
  accepted), 1 MiB per delta; only PNG, JPEG, WebP and GIF (no SVG: it can
  script and fetch). The uploader scales images to at most 2048 px and,
  when still over the cap, smaller and lossy (PNG becomes WebP, keeping
  transparency).
- **Private boards: the room's River secret, not an epoch key.** As the
  leftovers did for member-readable text: every member of the room reads
  it, and River's secret versions and invitations already carry old
  versions forward. `file_key = derive_key("freetalk file key v1",
  secret)`; the content hash is `keyed_hash(file_key, bytes)`, so a private
  board's file id says nothing about its plaintext (not even that two
  boards hold the same image); chunks are AES-256-GCM under
  `derive_key("freetalk file chunk v1", file_key || content_hash)` with the
  chunk index as nonce (the key is unique per content, so nonces never
  repeat under a key), deterministic, so identical uploads to one room
  under one secret version still collapse. The genesis then names no MIME
  type, only the secret's version. Restricted categories use their own
  room's secret. Size and chunk count still show.
- **Retention: re-PUT on a miss, no renewal timer.** Freenet nodes evict
  contracts only when their store (about 1 GB) is full, never by age. A
  client that holds a whole, verified copy (the uploader, or any reader who
  fetched it) PUTs it again when a GET misses; an uploader's files are read
  again every 5 minutes while its page is open. Files are never subscribed
  (they never change, only fill). `riverctl freetalk sync` does not re-PUT
  files (it holds none); not done.
- **Index records, appended last** (golden vectors in `phase7_test.rs`; the
  earlier ones unchanged): `FilePolicy { public_uploads }`, owner only
  (anyone else's held and ignored), and `FileDeny { file, denied, reason }`,
  which needs `RetireImages` for the whole board (files are not filed in a
  category, so a category-scoped grant is not enough). Both supersede
  records on their subject in their causal past, concurrent ones resolve by
  the highest id; `Kind::Files` caps non-owner records at 1024. A
  proptest checks order independence. On private boards a denial's reason is
  sealed to the moderators' epoch.
- **Which images show, honestly.** The plan said "the power at the post's
  index position", but a room post has no index position (phase 3's
  approvals met the same). So a post's images show when its author holds
  `AttachImages` for the post's category **now** (the category its thread
  is filed in, subcategories covered), or the owner switched public uploads
  on; the owner always may. Revoking the power hides that member's earlier
  images too, and granting it again shows them; the files are unaffected.
  Without an index (none fetched yet) only the owner's and River's
  deputies' images show. A denied file (its id, or its thumbnail's) is never
  fetched, whoever posted it.
- **References are Markdown, no River change.** `![alt](freetalk-file:<id>)`,
  optionally `?thumb=<id>`, in the post's text. River's renderer still shows
  image syntax as text and never fetches anything; FreeTalk's card takes
  well-formed references out of the text and shows the images under it,
  drawn from bytes this client holds and verified (an object URL, or a
  canvas where the page's CSP refuses `blob:` images). Thread rows count a
  post's images; nothing is fetched for lists. Malformed references stay
  text.
- **Placeholders.** Denied ("removed by the board's moderators", with the
  reason), not allowed ("can't attach images here"), loading (with parts),
  partially available ("1 of 2 parts": everything the network or this
  device has is here), blocked (not a supported image, a wrong hash, or a
  private board's key this device lacks).
- **Upload.** The composer offers Add image, paste and drop where this client
  may attach images. Each image waits in the queue for alt text (an input
  labelled for screen readers; empty alt shows "Image without a
  description"), rotation and crop (quarter turns, four edge sliders), then
  Upload re-encodes it through a canvas (EXIF, XMP, ICC text and comments
  gone) and makes a 320 px WebP thumbnail, a file of its own. GIFs keep
  their frames: no canvas, but their comment, plain-text and application
  extensions are stripped (the loop count kept), and they cannot be cropped
  or rotated. **HEIC**: there is no maintained browser-side decoder worth
  shipping (libheif's WASM builds are megabytes, heic2any is unmaintained),
  so HEIC is taken only where the browser decodes it itself (Safari) and is
  re-encoded as JPEG; elsewhere the queue says to export a JPEG. The
  reference goes into the post at once; the queue shows the parts the
  network has confirmed and offers Retry; uploads leave the queue when the
  composer closes and keep syncing.
- **Moderation.** The lightbox offers Deny to `RetireImages` holders; the
  admin view's Images section has the owner's public-uploads switch, deny by
  id and Allow again; the role editor grants attach and retire images.
- **Example data.** The sample board's News (and the example data's
  Announcements): one image per format, a duplicate upload sharing one key,
  a denied file, a post by a member without the power, a partially
  available file (one of two chunks) and a file of exactly 4 MiB shown
  through its thumbnail; Carol (sample) or the deputy (example data) holds
  `AttachImages`, the moderator `RetireImages` and the denial, and an
  admin's `FilePolicy` is ignored. In the example data you may attach images
  in Development only. `?private-moderation=1`: an image sealed to the
  private board's secret. Example files are held on the device, never
  synced.
- **River files touched:** `ui/Cargo.toml` (the dependency),
  `ui/src/main.rs` (`mod files;`), `ui/src/components.rs` (the volatile
  binding audit lists the upload queue's and the deny field's inputs),
  `ui/src/example_data.rs` (the example posts and records); the root
  `Cargo.toml` (two workspace members) and `Cargo.lock` (the new crates).

Still open after phase 7: riverctl re-PUTting files; padding sealed files'
sizes; a per-signer bound on denials beyond the kind's cap; images in
search results and notifications (they show the reference's alt text only
through the post's text).

## Open questions

- **Freenet retention and size limits** for the index, segments and files.
  Retention answered (2026-12-01): a node deletes contracts only when its
  contract storage (about 1 GB) is exhausted; there is no time-based
  expiry, so nothing needs renewing on a timer. The concern is eviction
  under storage pressure: keep segments and files small, and have a reader
  or archivist that holds a copy PUT it again when a GET misses. Image
  size: 4 MiB per file (phase 7); segment caps as in phase 6.
- **Category rooms in River:**
  - Can a room invite a member's existing board key (an owner- or member-signed
    `AuthorizedMember` for a key the invitee already holds), and can the
    client join such a room without an invite link? This decides whether
    identities stay the same across category rooms. Answered in phase 5:
    yes, with the owner's member record and secret blob, no River change.
  - How do many rooms per board fit River's delegate storage and
    subscriptions?
  - How is the board handed over, given that every derived owner key comes
    from the board owner's secret?
- **Index width spam (from phase 0).** A key with standing can write many
  concurrent records and fill the index up to its 4096-record bound; revoking
  it does not remove them. Answered in part by the leftovers (a per-signer
  bound in the causal past, and only a signer's first 1024 records apply);
  a storage bound on width is not possible under set-union merge (see
  "Leftovers decisions").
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
