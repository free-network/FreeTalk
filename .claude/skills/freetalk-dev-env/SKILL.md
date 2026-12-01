---
name: freetalk-dev-env
description: Building, testing and running FreeTalk on this NixOS machine without the known traps (hanging sccache, missing styles.css, Playwright browsers, desktop app libraries, disk space). Use before running cargo, dx, Playwright or the desktop app in this repo, or when a build hangs or fails to link.
---

# FreeTalk dev environment (NixOS)

## Always

- **Run inside the flake**: `nix develop -c …`. It pins dioxus-cli and wasm-bindgen-cli to
  the versions in `Cargo.lock` (dx refuses mismatches), Node, cargo-make, deploy-tool, and
  the desktop app's libraries (xkbcommon, wayland, vulkan, X11, fontconfig) with
  `LIBRARY_PATH`/`LD_LIBRARY_PATH` set. After River bumps `wasm-bindgen`, bump
  `wasm-bindgen-cli_0_2_<n>` in `flake.nix` too.
- **Disable sccache**: prefix every cargo command with `RUSTC_WRAPPER=`. The machine-wide
  sccache uses an S3 backend that hangs: rustc clients sit at 0% CPU forever and the server
  waits in `futex_do_wait`. To unstick other projects: `pkill -9 -f 'sccache rustc'; pkill -9 -f 'sccache gcc'; pkill -9 -x sccache; sccache --start-server`.
- **Never wait with `pgrep -f '<pattern>'` loops** whose own command line contains the
  pattern; they match themselves and never end. Use `run_in_background` and wait for the
  notification instead.
- **WASM byte-identity checks use the system toolchain, not the flake's.** The flake's rustc
  (1.100.x) does not reproduce the committed `room_contract.wasm`/`chat_delegate.wasm` even
  on an untouched tree. The system `cargo` (rustc 1.97.0-nightly 2026-04-16, the one the
  WASM commit names) does. To prove a change leaves River's WASM alone, co-build with the
  system cargo (`scripts/sync-wasm.sh`, then `git diff --stat ui/public/contracts/ cli/contracts/`
  must be empty, restoring with `git checkout HEAD -- ui/public/contracts/ cli/contracts/`).
- **Watch disk**: `df -h /`. Root filled up once mid-session; stop heavy builds under 20 GB.

## Web UI

```bash
(cd ui && npm ci && npm run build:css)    # ui/assets/styles.css is a gitignored build product
nix develop -c dx serve --package river-ui                         # dev, connects to the local node
nix develop -c dx serve --package river-ui --features example-data,no-sync   # sample data, offline
```

- `cargo make build-tailwind` sometimes hangs at 0% CPU; `npm run build:css` directly works.
- Debug builds have **🧪 Inject sample board** (board dropdown / front page) while disconnected
  from Freenet: a local-only board with every kind of data, never synced (`ui/src/sample_board.rs`,
  `ui/src/local_only.rs`).
- If `cargo` says a crate version does not exist (e.g. dioxus-router after a bump), the
  sparse index cache is stale: `cargo update -p <crate> --precise <ver>` refreshes it.

## Tests

```bash
nix develop -c env RUSTC_WRAPPER= cargo make test                 # common, contracts, delegate
nix develop -c env RUSTC_WRAPPER= cargo test -p river-ui --bins   # needs styles.css
nix develop -c env RUSTC_WRAPPER= cargo check -p river-ui --target wasm32-unknown-unknown
(cd apps && nix develop .. -c env RUSTC_WRAPPER= cargo test --locked --lib)   # desktop app
```

Known, pre-existing: `cargo test -p riverctl --tests` fails to link (`duplicate symbol
__frnt_set_id`: freenet-test-network pulls freenet-stdlib 0.1.40 beside 0.12.2); also on
River main. Use `--lib`.

## Playwright

```bash
nix develop -c env RUSTC_WRAPPER= cargo make build-ui-example-no-sync
git checkout HEAD -- ui/public/contracts/ cli/contracts/ ui/Dioxus.toml   # if the build touched them
(cd target/dx/river-ui/release/web/public && python3 -m http.server 8391 &)
cd ui/tests && PLAYWRIGHT_BASE_URL=http://127.0.0.1:8391 \
  PLAYWRIGHT_BROWSERS_PATH=/nix/store/3av8irm8x5vvrqhkbp5l22dpc5m8fsg9-playwright-browsers \
  npx playwright test --project=chromium --project=firefox --project=mobile-chrome
pkill -f 'http.server 8391'
```

- `cargo make test-ui-playwright-setup` cannot install browsers on NixOS; use the Nix store
  browsers above (find a current one with `ls -d /nix/store/*playwright-browsers*`).
- WebKit / mobile-safari cannot start here ("Could not create EGL display"); skip them.
- Specs on the sample board (e.g. `board-index.spec.ts`'s second test) skip on the release
  build, which has no inject button. To run them, build debug:
  `nix develop -c env RUSTC_WRAPPER= dx build --package river-ui --features example-data,no-sync`
  and serve `target/dx/river-ui/debug/web/public` on its own port.
- Port 8082 is shared with other worktrees; use your own port.
- Specs for River's three-pane layout that FreeTalk does not have are `test.skip` with a
  `// FreeTalk:` reason; shared navigation lives in the spec helpers (`waitForApp`,
  `selectRoom` → `#/board/<id>/events`, `openRoomList` → `#/rooms`).

## Smoke test against a local node

`ui/tests/board-index-node.spec.ts` runs the board index against a real node; it skips
unless `FREETALK_NODE_APP_URL` is set. Never use the user's node on 7509: start your own.

```bash
S=/tmp/claude-1000/ft-node; mkdir -p $S/{data,config,logs}
freenet local --ws-api-port 7711 --ws-api-address 127.0.0.1 --data-dir $S/data \
  --config-dir $S/config --log-dir $S/logs --disable-auto-update &        # run_in_background
nix develop -c env RUSTC_WRAPPER= cargo build --release -p web-container-tool
nix develop -c env RUSTC_WRAPPER= cargo build --release --target wasm32-unknown-unknown -p web-container-contract
WCT=target/release/web-container-tool; WCC=target/wasm32-unknown-unknown/release/web_container_contract.wasm
# Two web-container keys = two origins = two identities (the delegate is per origin).
for n in 1 2; do
  $WCT generate --output $S/keys$n.toml
  echo x > $S/x && tar -cJf $S/x.tar.xz -C $S x
  $WCT sign --input $S/x.tar.xz --output $S/m$n --parameters $S/p$n --key-file $S/keys$n.toml --version 1
  fdev get-contract-id --code $WCC --parameters $S/p$n > $S/id$n
done
# Release build only: a debug river-ui_bg.wasm (~230 MiB) is over the gateway's 128 MiB file limit.
cp ui/Dioxus.toml $S/Dioxus.toml.orig
perl -pi -e "s|^#base_path\s*=\s*\".*\"|base_path = \"v1/contract/web/$(cat $S/id1)\"|" ui/Dioxus.toml
nix develop -c env RUSTC_WRAPPER= dx build --release --package river-ui
cp $S/Dioxus.toml.orig ui/Dioxus.toml; git checkout HEAD -- ui/public/contracts/ cli/contracts/
(cd target/dx/river-ui/release/web/public && tar -cJf $S/webapp.tar.xz *)
for n in 1 2; do   # the second origin loads its assets from the first's base_path; that works
  $WCT sign --input $S/webapp.tar.xz --output $S/m$n --parameters $S/p$n --key-file $S/keys$n.toml --version $(( $(date +%s) / 60 ))
  fdev --port 7711 execute put --code $WCC --parameters $S/p$n contract --webapp-archive $S/webapp.tar.xz --webapp-metadata $S/m$n
done   # republishing within the same minute is refused ("version must be higher"): wait a minute
cd ui/tests && FREETALK_NODE_APP_URL=http://127.0.0.1:7711/v1/contract/web/$(cat $S/id1)/ \
  FREETALK_NODE_APP_URL_2=http://127.0.0.1:7711/v1/contract/web/$(cat $S/id2)/ \
  PLAYWRIGHT_BROWSERS_PATH=<nix store playwright-browsers> npx playwright test board-index-node.spec.ts --project=chromium
```

- The gateway serves the app in a sandboxed iframe (`page.frameLocator("iframe")`, the
  frame whose URL has `__sandbox`). A plain static server pointed at the node does not
  work: delegate calls need the gateway's auth token ("missing message origin").
- Boards persist in the node's delegate per origin: a fresh browser context restores
  them and opens the last one, so the front page can vanish under a click.
- `freenet local` 0.2.168 answers a GET of an unknown contract with the error
  `missing contract: <id>`, not `NotFound`, and a GET with `subscribe: true` does not
  subscribe (explicit `Subscribe` does). River's rooms use the subscribing GET, so on
  this node a second client gets no live room updates; the board index subscribes
  explicitly.
- `ui/tests/headless-node.spec.ts` runs `riverctl freetalk sync` against the same node:
  publish a third origin (`n=3`, `FREETALK_NODE_APP_URL_3`), build riverctl
  (`cargo build -p riverctl --bin riverctl`) and set `FREETALK_RIVERCTL=target/debug/riverctl`,
  `FREETALK_RIVERCTL_DIR=$S/riverctl` (a scratch config dir). riverctl warns that it cannot
  verify its room-contract generation on a scratch node (no pointer record); that is expected.
- Stop the node afterwards (`kill` its PID) and delete `$S`.

## Desktop app

```bash
nix develop -c sh -c 'cd apps && RUSTC_WRAPPER= cargo run -p river-desktop'
nix build .#desktop && ./result/bin/river
cargo run -p river-desktop -- --snap /tmp/claude-1000/scene.png --scene not-installed   # headless render
```

It needs a Freenet node (default `127.0.0.1:7509`, or `--node host:port`) and offers to
install one. Config lives in `Freenet/FreeTalk` (`~/.config/freetalk`), separate from River.
