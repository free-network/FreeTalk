# FreeTalk

FreeTalk is a forum for Freenet. It runs on River: each forum ("board") is an
ordinary River room, and the forum is just another view of the room's state.
This tree is River with the FreeTalk patchset on top.

## Development

```sh
nix develop                          # toolchain, dx, wasm-bindgen, deploy-tool
cd ui && npm ci && npm run build:css # once; or `cargo make watch-tailwind` beside dx
dx serve --package river-ui          # add --features example-data,no-sync to run offline
```

The UI embeds the committed contract and delegate WASM
(`ui/public/contracts/`), so there is no separate delegate build step.
River's `cargo make` tasks and `AGENTS.md` rules all still apply.

Desktop app (`apps/`, NixOS): `nix develop -c sh -c 'cd apps && cargo run -p river-desktop'`, or `nix build .#desktop && ./result/bin/river`.

FreeTalk used `cargo.sh`/`setup-deps.sh` to patch freenet-stdlib in `/tmp`.
They are not ported: this tree uses freenet-stdlib 0.12.2 from crates.io, and
River works around the `ErrorEvent.filename` bug in
`ui/src/components/app/freenet_api/connection_manager.rs`.

## Deploying

`deploy-tool deploy` (from
[freenet-shared](https://github.com/free-network/freenet-shared)) reads
`deploy.toml`, builds `river-ui` with `dx` and publishes it to FreeTalk's web
contract. Its keys live in `~/.config/freetalk/`; run
`deploy-tool initial-web-deploy` once on a new machine.
This is separate from River's own `cargo make publish-river`.

Run it from the repo root, inside `nix develop` (the flake pins a
deploy-tool that builds into its own target dir):

```sh
(cd ui && npm ci && npm run build:css)    # deploy-tool does not build Tailwind
deploy-tool deploy
```

deploy-tool runs `dx build --package river-ui --release --base-path
/v1/contract/web/<id>/` with `CARGO_TARGET_DIR` set to
`$TMPDIR/deploy-tool-target/river-ui` and publishes exactly
`dx/river-ui/release/web/public` from there. Older deploy-tool builds
(before freenet-shared f9a1657) published the first `public/` found anywhere
under the system temp dir instead, which could be another project's: use the
flake's deploy-tool, not an older `~/.cargo/bin/deploy-tool`. The `dx build`
works from the repo root in this tree (dx finds `ui/Dioxus.toml` through
`--package`); it fails without `ui/assets/styles.css`.

## Running the archivist headless

A board's background jobs normally run in the owner's or an admin's open app:
the archivist (copies threads into the board's archive contracts before River
prunes them) and the restricted categories' room sync (invites, removals,
copied bans, deputies). For a board whose owner is rarely online, `riverctl`
runs the same jobs without a UI:

```sh
riverctl freetalk sync <BOARD> --once        # one pass, then exit
riverctl freetalk sync <BOARD>               # a pass every --interval seconds (120)
riverctl freetalk sync <BOARD> --format json # one JSON report per pass
```

`<BOARD>` is the board id (the base58 owner key). riverctl needs the owner's
or an admin's identity for the board: export it in the app (FREETALK
IDENTITY token) and `riverctl identity import --file token.txt`.

- **Owner's key:** archives under the owner's key, keeps the index's archivist
  grants in step with the admins, and does the whole category room sync,
  including invites, the secret rotation after a removal, and deputies.
- **Admin's key:** archives under its grant and only bans in category rooms
  (as the room's deputy); invites and deputies wait for the owner, and the
  report says how many.
- Both keys also run the app's **index writer** first: on the owner's key the
  index's admins follow River's deputies (a new deputy gets its archivist
  grant in the same pass); the room's categories are mirrored and the
  moderators' key epoch rotates.
- `--no-archive`, `--no-category-rooms`, `--no-index` skip a job;
  `--archive-now` archives every thread, not only those River is about to
  prune.

It is safe beside the app and beside another riverctl: every write is a
signed record the contracts merge, and a pass that finds nothing to do writes
nothing. In loop mode it keeps what it read, so an archive the network lost
(Freenet evicts contracts only when a node's storage is full) is PUT again
from its copy. Use your own node (`--node-url`).

As a systemd user service (`~/.config/systemd/user/freetalk-sync.service`):

```ini
[Unit]
Description=FreeTalk headless archivist for one board
After=network-online.target

[Service]
ExecStart=%h/.cargo/bin/riverctl --no-version-check freetalk sync <BOARD> --interval 300
Restart=on-failure
RestartSec=60

[Install]
WantedBy=default.target
```

`systemctl --user enable --now freetalk-sync` (and `loginctl enable-linger`
to keep it running while you are logged out). For a timer instead, use
`--once` with `Type=oneshot` and a `.timer` unit.

## How it maps onto River

| FreeTalk | River |
|---|---|
| Board | Room |
| Post | Titled text message |
| Reply | Reply message targeting the post or reply it answers |
| Category | Message of content type 5 (`CONTENT_TYPE_CATEGORY`); posts and subcategories name it as their parent |
| Admin | One of the room owner's deputies (`member_info.deputies_of(owner)`) |

Posting goes through River's outbox, so signing, private-room sealing and
pending messages behave as in the chat view. The code is in
`ui/src/components/forum.rs` and `ui/src/components/forum/`.

Routes are hash routes (`ui/src/components/forum/routes.rs`):

| Route | View |
|---|---|
| `#/` | Home |
| `#/rooms` | River's room list |
| `#/board/<id>` | A board's posts (`<id>` is the base58 owner key) |
| `#/board/<id>/category/<id>` | A category |
| `#/board/<id>/post/<id>` | A post and its replies |
| `#/board/<id>/members` | Members |
| `#/board/<id>/events` | Latest events: the board's message history as River shows it, read-only |
| `#/board/<id>/admin` | Board administration |

More routes, for what this device holds:

| Route | View |
|---|---|
| `#/search`, `#/board/<id>/search` | Search posts, replies and categories on this device, with filters |
| `#/drafts` | Saved composer drafts, to resume or discard |
| `#/notifications` | What is new for you, per-board notification modes and followed categories |

## Local storage

FreeTalk keeps a few records on your device (`ui/src/components/forum/store.rs`).
Each key is `freetalk:<name>:v<n>` and holds one JSON value of at most 512 KiB;
each record bounds itself well below that.

- **Synced builds** store them in River's chat delegate, through its generic
  key-value requests (no delegate change), under the same key names. The
  gateway's sandboxed iframe has no `localStorage`, so this is what makes
  them survive a reload there. They are read once the delegate is registered,
  merged with anything written before that, and written back debounced
  (400 ms). `freetalk:store:v1` marks a delegate that has been loaded; a
  delegate without it (a new generation after a WASM change) gets the keys
  the two newest legacy delegates hold.
- **`localStorage`** is the fallback where there is no delegate: `no-sync`
  and example builds, or a synced build whose delegate did not answer within
  20 s. The console says when the fallback fires. Values found there are
  moved into the delegate once it answers.
- With neither, they last for the page's lifetime.

| Key | Holds | Bound | Code |
|---|---|---|---|
| `freetalk:drafts:v1` | Composer drafts, one per board and target (board root, category, post or reply answered): title, text, time | 50 drafts, 32 KiB of title and of text each | `forum/drafts.rs` |
| `freetalk:read:v1` | Read marks per board: a floor (read up to here) and per-thread read times | 32 boards, 300 threads each | `forum/unread.rs` |
| `freetalk:notify:v1` | Followed categories per board | 256 in all | `forum/notify.rs` |

Not stored: the feedback layer's action outcomes (`forum/feedback.rs`) live in
memory, like River's outbox. The per-board notification mode is River's
(`rooms_meta` in the chat delegate, synced across your devices).

Example data seeds each record (`forum/local_examples.rs`) for the example
board and the sample board; seeding never overwrites what is stored.

## Patchset workflow

- Branch `freetalk` sits on top of River `main`. To update, fetch River and
  run `git rebase main`.
- Keep commits small and self-contained, with Conventional Commit subjects,
  so they rebase cleanly. Prefer new files over edits to River's files.
- Never `git add -A`, `.` or `-u`: they pick up rebuilt WASM, which re-keys
  the contract and delegate. Add files by name (`.claude/rules/wasm-safety.md`).

## Desktop app

The desktop app (`apps/`) has an install identity of its own, so it can sit
beside River desktop: app id `org.freenet.FreeTalk` (Wayland app_id, desktop
entry, notifications, macOS bundle identifier, LaunchAgent), config and data
folder `Freenet/FreeTalk` (logs, settings, grant, single-instance lock), and on
Windows `%LOCALAPPDATA%\Programs\FreeTalk`, `FreeTalk.lnk`, the `FreeTalk`
Uninstall and start-at-login entries and `FREETALK_NO_INSTALL_OFFER`. The crate
and binary names (`river-desktop`, `river`, `river.exe`) stay River's.

**It has no update channel yet.** `MANIFEST_URL` in
`apps/desktop/src/update/mod.rs` points at `freetalk.invalid`, so every update
check fails and the updater is inert. Before releasing the desktop app, set up
FreeTalk's own channel (manifest host, update key, `update-authority.toml`),
point `MANIFEST_URL` at it, and redo `apps/desktop/packaging/install.sh`, which
still installs River's releases. River's channel must never be used: its
releases would replace FreeTalk with River.

## Agent skills

Workflows learned while porting, in `.claude/skills/`:
`freetalk-rebase` (update onto the latest River and regenerate the generated commits),
`freetalk-publish` (deploy-tool, pushing `trunk`), `freetalk-dev-env` (sccache, nix,
Playwright on NixOS, desktop app) and `freetalk-patchset-conventions` (how FreeTalk maps
onto River and how to change it without breaking rebasability).
