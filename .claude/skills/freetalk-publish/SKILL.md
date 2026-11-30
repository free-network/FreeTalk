---
name: freetalk-publish
description: Publish the FreeTalk web UI to Freenet with deploy-tool and push the patchset to free-network/FreeTalk. Use when asked to publish, deploy, release or push FreeTalk, or to check what version is live.
---

# Publishing FreeTalk

FreeTalk's web app is contract `Dr6q4B1SQYXSzMNdf8Z9pjqZayagAVQuBwNeDcCYF243`, published by
**deploy-tool** (github.com/free-network/freenet-shared) from `deploy.toml`. Its signing keys
are in `~/.config/freetalk/`. River's `cargo make publish-river` and River's contract
`raAqMh…` are NOT used.

## Before publishing

1. Branch `freetalk`, clean tree, generated commits last (`freetalk-rebase` skill).
2. Green: `cargo make test`, `cargo test -p river-ui --bins`, the Playwright suite
   (`freetalk-dev-env` skill), `python3 scripts/freetalk-rebrand.py --check`,
   `cargo make check-pointer-freshness`.
3. `(cd ui && npm ci && npm run build:css)`: deploy-tool does not build Tailwind, and
   `dx build` fails without `ui/assets/styles.css`.

## Publish

```bash
cd ~/freetalk-new-patchset
nix develop -c env RUSTC_WRAPPER= deploy-tool deploy 2>&1 | tee /tmp/claude-1000/deploy.log
git status --short | grep -v '^??'        # must be empty: the build must not touch committed WASM
```

- Use deploy-tool from freenet-shared **f9a1657 or newer** (the flake pins it; `~/.cargo/bin`
  was reinstalled from it). Older builds published "the first `public/` dir under the system
  temp dir", which can be another project's output. The fixed one builds into
  `$TMPDIR/deploy-tool-target/river-ui` and publishes exactly `dx/river-ui/release/web/public`.
- deploy-tool bumps its own version counter (`--version N` in its output); River's
  `published-contract/contract-version.txt` is not involved.
- Success ends with `Contract published successfully, response_key: Dr6q4B1…`.

Check it is served:

```bash
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:7509/v1/contract/web/Dr6q4B1SQYXSzMNdf8Z9pjqZayagAVQuBwNeDcCYF243/
```

(200, the gateway shell; the app loads in its iframe.)

## Push to GitHub

`free-network/FreeTalk` default branch `trunk` holds the patchset; the pre-port FreeTalk is
on `old-version`. The patchset is rebased, so pushes are force-pushes. Always use a lease:

```bash
OLD=$(git ls-remote git@github.com:free-network/FreeTalk.git refs/heads/trunk | cut -f1)
git push --force-with-lease=trunk:$OLD git@github.com:free-network/FreeTalk.git freetalk:refs/heads/trunk
```

In that repo, River's scheduled workflows (`update-manifest-expiry`, `share-link-vectors`,
`stable-ui-build`) are disabled in the GitHub settings (`gh workflow disable … -R
free-network/FreeTalk`); `freetalk.yml` is FreeTalk's CI (runs on `trunk`).

## Desktop app

There is no FreeTalk desktop release channel yet (`MANIFEST_URL` is a `.invalid` host).
Before releasing desktop builds you need an update-signing key, a manifest host,
`update-authority.toml`, Apple/Windows code-signing identities (fixed forever once shipped),
a release workflow, and a manifest re-sign cron. See FREETALK.md "Desktop app".
