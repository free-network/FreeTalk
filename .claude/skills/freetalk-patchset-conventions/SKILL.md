---
name: freetalk-patchset-conventions
description: How FreeTalk maps onto River and how to change FreeTalk so the patchset stays rebasable and River's safety rules hold. Use before adding or changing any FreeTalk feature, UI text, state field, content type, or River file in this repo.
---

# FreeTalk patchset conventions

FreeTalk = River + a forum layer. Every change must (a) rebase cleanly onto future River,
(b) keep River's hard rules (AGENTS.md: WASM re-keying, signed-record compatibility,
authorized state, deterministic summaries, signal safety).

## How FreeTalk maps onto River

| FreeTalk | River | Where |
|---|---|---|
| Board | Room (identifiers stay `room`) | everywhere |
| Post title | optional `title` on `TextContentV1`/`ReplyContentV1`/`EditPayload`, `serde(default, skip_serializing_if = "String::is_empty")`, appended last | `common/src/room_state/content.rs` |
| Post in a category / reply | `ReplyContentV1` whose target is the category / post | `ui/src/components/forum.rs` |
| Category | `CONTENT_TYPE_CATEGORY = 5` (4 is River's join event); edits via `ACTION_TYPE_EDIT_CATEGORY = 5` | `content.rs`, `message.rs` |
| Admin | The room owner's deputies (`member_info.deputies_of(owner)`, `RoomData::apply_deputy_change`); the owner's client mirrors them into the board index's admins | no new state field |
| Board index (control plane) | A FreeTalk contract per board, key from (owner, committed `freetalk_index_contract.wasm`); categories live there too, so pruned ones survive | `freetalk/index-core`, `ui/src/board_index/` |
| Forum caps | `Configuration::forum()` (raises `max_recent_messages`/`max_members`; pruning is load-bearing for River's retention horizon, never remove it) | `configuration.rs` |
| Title limit | `Configuration::max_title_size: Option<usize>` (appended last, byte-neutral); contract drops over-long/multi-line titles; readers check edited titles | `configuration.rs`, `message.rs`, `forum.rs` |
| Archives (phase 6) | FreeTalk archive contracts per (board owner, category, segment), key from the committed `freetalk_archive_contract.wasm`; batches by the owner or index-granted archivists | `freetalk/archive-core`, `ui/src/archive/` |
| Images (phase 7) | FreeTalk file contracts, key = hash of the file's genesis (content-addressed, no signatures), from the committed `freetalk_file_contract.wasm`; posts reference them by `![alt](freetalk-file:<id>)` in their text; the index's `AttachImages`, `FilePolicy`, `FileDeny` decide what shows | `freetalk/file-core`, `ui/src/files/` |
| Headless jobs | `riverctl freetalk sync <board>`: the archivist and the category room sync without a UI, owner's or admin's key | `cli/src/freetalk/`, shared logic in `freetalk/client` |
| Web app | contract `Dr6q4B1…` (`published-contract/contract-id.txt`) | links, grants |
| Pointer records | FreeTalk's own author key `river:v1:vk:3Ah7Cwj…` | `pointer-records.toml`, `cli/src/pointer.rs` |
| Identity tokens | export `FREETALK IDENTITY` armour, import any `-----` armour | `common/src/room_state/identity.rs` |
| Desktop identity | `Freenet/FreeTalk` config dir, `org.freenet.FreeTalk`, own Windows install names | `apps/desktop` |

Old pre-port FreeTalk boards cannot migrate (different signed schema); don't try.

## Rules for changes

1. **New behaviour in new files.** Put FreeTalk code in `ui/src/components/forum/*`,
   `ui/src/components/forum.rs`, `members/board_roster.rs` (a child module reusing River's
   private helpers), new top-level `ui/src/*.rs`. New files never conflict.
2. **Touch River files minimally.** One-word visibility changes (`pub(crate)`), a `mod`
   line, a guarded early return. To change a River component's behaviour, prefer a
   **Dioxus context** (see `ReadOnlyHistory`, `PublicBoardView` in `forum.rs`) over new
   props: River's pin tests anchor on exact signatures such as `pub fn Conversation() -> Element`.
3. **User-visible text goes through `scripts/freetalk-rebrand.py`** when it is in a River
   file (ui and apps). Never hand-edit River strings; add a file-scoped rule, run the script,
   regenerate the rebrand commit. FreeTalk-owned files say "board"/"FreeTalk" directly.
   Keep identifiers, storage keys, testids, URLs to upstream and River-interop formats.
4. **State changes** follow AGENTS.md: new fields appended last with
   `serde(default, skip_serializing_if)` plus a byte-identity test; skip-on-arrival /
   drop-where-held, never `Err`, for records that are validly signed but not admitted
   (`merge-laws.md`). Any change under `common/`, `contracts/`, `delegates/`, root
   `Cargo.toml`/`Cargo.lock` changes the WASM: it lands in the regenerated WASM commit
   (`freetalk-rebase` skill), and you rebuild and `cmp` to confirm when you think it doesn't.
5. **UI rules**: `try_read()` + `signal_guard::anchor()`/`schedule_nudge()` on fallible
   reads; global signal writes from handlers inside `crate::util::defer`; `oninput` on every
   editable `value:`; list handlers from `use_callback`; every interactive element gets a
   `data-testid`. Source-scan pins (`components.rs` volatile audit, `signal_guard.rs`
   site counts) need the new sites added.
6. **Avatars** use River's salted per-viewer hue (`avatar_salt.rs`): never derive the avatar
   colour from a key. The reply thread line falls back to the member-id hue only for the
   line, by user request.
7. **Every new datatype gets example data.** A new content type, action type, state field,
   index record kind, contract or any other new kind of data lands together with examples of
   it in the sample board (`ui/src/sample_board.rs`, injected via 🧪 Inject sample board) and in
   `cargo make dev-example` / `build-ui-example-no-sync` data where the UI shows it. Cover
   its variants and edge cases (edited, deleted, revoked, ignored, empty, maximum size), so every state is
   visible in the UI without a network and Playwright specs can target it. A datatype
   without example data is not done.
8. **Generated commits stay last** (rebrand, then WASM). Commit new work below them
   (`freetalk-rebase` skill, "Moving late commits").
9. **Small commits**, Conventional Commit subjects, files added by name (never `git add -A`).

## Where things are

- Routes: `ui/src/components/forum/routes.rs` (`#/`, `#/rooms`, `#/board/<id>`,
  `/category/<id>`, `/post/<id>`, `/members`, `/events`, `/admin`); hash history keeps the
  query string (`forum/history.rs`); `#river-processed=` is not a route.
- Board data per render: `forum::current_board()` → `BoardView` (`post_block_reason()`,
  `categories_in`, `posts_in`, `replies_to`, `category_path`), from
  `board_view(room, index)`: room categories ∪ board index categories, index wins.
- Board index: `ui/src/board_index/` (`protocol.rs` keys and dispatch, `sync.rs` GET/subscribe
  and push, `writer.rs` what the owner/admin client mirrors, `example.rs` sample data);
  admin view's read-only panel `forum/index_panel.rs`. Contract WASM and its legacy list
  `freetalk/index_contracts.toml` belong to the generated WASM commit (`freetalk-rebase`).
- Sending: `forum::{send_post, send_category, edit_post, edit_category, delete_message, toggle_reaction}` through River's outbox (`outbox_commit::submit_now`, `SealInput::Raw` for private boards).
- Moderation (phase 2): index records `IndexBody::Moderate` judged by
  `freetalk/index-core/src/moderation.rs` (power for the post's category at
  the record's position); applied in `forum/moderation.rs`, actions in
  `forum/moderate.rs`, roles in `forum/roles.rs`, the log and trash in
  `forum/audit.rs`. Example: `fixtures::add_example_moderation`.
- Writing to the index: always `IndexState::write`/`sign_next` (they fold
  past 64 heads and page a large close), never `IndexRecord::sign` on
  `heads()` directly. On private boards every UI write goes through
  `category_admin::write`, which seals words with `forum/sealed.rs`
  (reasons to the moderators' epoch, titles/notices/warnings/categories to
  the room); readers open them there too. Example:
  `forum/private_example.rs` (`?private-moderation=1`).
- Public `?room=` links: `forum/public_board.rs` (read-only forum; River's viewer stays mounted hidden and does the fetching).
- Featured boards on the front page: `FEATURED_BOARDS` in `forum/front_page.rs`.
- Restricted categories (phase 5): their own private River rooms, owner key
  derived from the board owner's (`freetalk_index_core::category_room`),
  located by the owner's `IndexBody::CategoryRoom`; `ui/src/category_rooms/`
  (registry, `reconcile` sync job, `runner` timer and `make_restricted`,
  `example`), read by `forum::board_view_merged`, routed by
  `BoardView::room_for`; admin view `forum/restricted_admin.rs`; moves are
  reposts (`forum/repost.rs`, content type 1006).
- Client logic shared by the UI and riverctl: `freetalk/client`
  (`freetalk-client`: FreeTalk's room record codecs, the archivist's
  `RoomReader` and job, the phase 5 sync plan and its pure `deltas`, the
  index/archive keys and legacy walk, a `fixtures` board). Put code there,
  not in `ui/`, when riverctl needs it too; the UI re-exports it.
- Headless jobs: `cli/src/freetalk/` (`riverctl freetalk sync`; `node.rs`
  its own WebSocket for FreeTalk's contracts, `sync.rs` one pass over
  `Net`/`Rooms` traits, tested in-memory in `tests.rs`).
- Archives (phase 6): `freetalk/archive-core` (state rules, the archivist's
  planner under the `client` feature), `ui/src/archive/` (protocol, sync,
  `runner` archivist, `augment` reading into copies of the rooms, `example`);
  views in `forum/archive_view.rs`; archivist grants are index records
  (`IndexBody::ArchivistGrant`/`ArchivistRevoke`). Contract WASM and its legacy
  list `freetalk/archive_contracts.toml` belong to the generated WASM commit.
- Images (phase 7): `freetalk/file-core` (genesis, chunks, merge; the
  `client` feature builds, seals, assembles, sniffs, strips GIFs, parses
  references and holds the example files), `ui/src/files/` (`sync` GET /
  re-PUT on a miss / UPDATE, `upload` the queue, `view` post images,
  placeholders, lightbox, upload panel, admin Images section, `js` the
  canvas side, `example`); the rules are `files::board_images`, computed
  into `BoardView::images`. Contract WASM and its legacy list
  `freetalk/file_contracts.toml` belong to the generated WASM commit.
