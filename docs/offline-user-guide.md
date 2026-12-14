# Bundled user documentation

Cloak's website remains the authoring source for end-user documentation. Each
desktop app carries a versioned, searchable snapshot at `reference/user-guide/`.
The app opens that snapshot without a daemon, model, account, connection or cache
warm-up. It never replaces the snapshot by fetching the current website.

The initial page is the inference matrix at `/docs/cloak/inference`. The snapshot
covers the full Cloak documentation catalog and the eight public walkthroughs,
including their local screenshots and demo clips. Privacy Pools instructions
include labelled alternative configurations as a readable reference; the guide
does not implement a transaction interface or a live configurator.

## User entry points

- macOS: **Help → Cloak User Guide**, or **Settings → Status & Proofs → User Guide**.
- Windows and Linux: **Settings → Status & Proofs → User Guide → Open Guide**.

Search and chapter navigation stay local. An external link asks before opening
the system browser. The guide identifies the documentation version and snapshot
date. Website publication, app packaging and native release verification remain
separate steps; an updated Markdown file is not proof that an installer contains it.

## Refresh the snapshot

Author the documentation in `regents-ai/regents` first. The canonical sources are
`platform/priv/public/docs/cloak/`, `platform/lib/regents_web/docs/pages.ex`, and
the Cloak guide resources/renderers. Never hand-edit the generated app snapshot.

The capture tool reads ordinary documentation from an explicitly selected local
Regents checkout. Walkthroughs use the website's existing Markdown exports. Their
capture URLs, timestamps and content hashes are recorded separately: a published
walkthrough is not represented as content from an unverified source commit.
Publish any walkthrough changes before refreshing them for a release.

```sh
# Run from the Cloak repository. Only this explicit refresh uses the network.
python3 scripts/capture_user_guide.py --regents-dir ../regents --refresh

# Install the pinned Markdown renderer for maintainers; it is not shipped in Cloak.
npm ci --prefix scripts/user-guide --ignore-scripts
node scripts/build_user_guide.mjs --regents-dir ../regents
node scripts/stage_user_guide.mjs --check --regents-dir ../regents
```

`reference/user-guide-source.json` preserves captured inputs. Running capture in
offline mode reuses those inputs; it does not silently retrieve a newer website.
Review the generated diff, the source revision and any remaining stale heading
fragments. The capture tool fails on unrecognized source syntax or a mismatch
between the canonical catalog and documentation files.

The builder renders tables and disclosure sections, rewrites known chapter links
to local routes, and includes referenced first-party media. Raw HTML cannot add
scripts, frames or remote resources. Search data is bundled in `content.js`; no
fetch, service worker, analytics or CDN is needed. The page's content policy
disallows network connections and remote subresources.

## Packaging and release checks

Node is a build-time requirement for the shared staging check. The stage tool uses
only Node's standard library. It verifies all files against the manifest before
copying them, refuses unexpected files/symlinks, and verifies the staged copy.
It makes no network requests and never installs dependencies.

`app/build.sh` stages the snapshot at `Cloak.app/Contents/Resources/UserGuide`
before signing. The Windows/Linux `dev` and `build` scripts stage the same snapshot
at `windows/public/user-guide`; Vite carries it into the Tauri frontend. Both
packages therefore consume the same manifest and file hashes.

Before releasing, compare the snapshot with the exact website checkout intended
for that app version, run the normal release/documentation gates, and inspect the
actual packaged manifest. Verify on macOS, Windows and Linux:

1. Open the guide in a fresh app profile with networking disabled.
2. Search for MLX, follow a chapter and heading link, then go back.
3. Open a screenshot and a demo clip without enabling the network.
4. Cancel an external-link confirmation and confirm the local page stays open.
5. Close and reopen the guide; test keyboard focus and a narrow window.

Browser-only checks and a successful frontend build do not establish native
WebKit/WebView2/WebKitGTK parity, signed installer contents, or release availability.
