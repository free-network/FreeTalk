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

## Desktop app

```bash
nix develop -c sh -c 'cd apps && RUSTC_WRAPPER= cargo run -p river-desktop'
nix build .#desktop && ./result/bin/river
cargo run -p river-desktop -- --snap /tmp/claude-1000/scene.png --scene not-installed   # headless render
```

It needs a Freenet node (default `127.0.0.1:7509`, or `--node host:port`) and offers to
install one. Config lives in `Freenet/FreeTalk` (`~/.config/freetalk`), separate from River.
