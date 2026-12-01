# AGENTS.md

Guide for people and coding agents working on CleanTale. Read it before changing code. It is the
source of truth for architecture, safety rules, workflow and privacy. `CLAUDE.md` only points here.

## What CleanTale is

A free, open-source (MIT) desktop app for macOS and Windows that finds app caches and logs that are
safe to remove and moves them to the Trash / Recycle Bin. Its space analysis shows what fills a folder
the user grants (home or another), where chosen files can also go to the Trash, and its duplicate
finder lists files with exactly the same content in such a folder so extra copies can go to the Trash. Everyday users are the audience, not only
developers. It ships only through the Mac App Store and the Microsoft Store, so there is no
self-updater. Product decisions and phases live in [docs/PLAN.md](docs/PLAN.md).

Out of scope for good: "speed up" claims, RAM or registry cleaning, rules aimed at a named
third-party app, permanent deletion from the UI, network calls, telemetry.

## Repository layout

| Path | What it holds |
|---|---|
| `crates/cleantale-core/` | Scan and clean engine (pure Rust, no Tauri). All safety logic lives here. |
| `crates/cleantale-core/rules.toml` | Built-in rule catalog and deny list, compiled into the app. |
| `crates/cleantale-core/tests/engine.rs` | End-to-end safety tests on temp folders. |
| `crates/cleantale-core/tests/duplicates.rs` | Safety tests of the duplicate finder (invariant 9). |
| `crates/cleantale-core/examples/scan.rs` | Read-only scan of the current machine (never removes). |
| `src-tauri/` | Tauri 2 shell: commands (`src/lib.rs`), macOS glue (`src/macos.rs`), entitlements, config. |
| `src/` | React + TypeScript + Tailwind + Radix primitives. `index.css` (design tokens), `components/ui/` (own components), `lib/api.ts` (typed commands), `lib/scanner.ts` (scan state), `i18n.tsx` (vi/en), `screens/`. |
| `docs/PLAN.md` | Decisions, phases, open items. Update it in the same PR when a decision changes. |
| `docs/research/` | Dated spike and research reports (`YYYY-MM-DD-topic.md`). |
| `spikes/` | Throwaway experiments. Never imported by the app. |
| `scripts/` | Repository tooling: the privacy check and `install-local.sh` (installs the app into `~/Applications`). |
| `public/` | Static files served to the webview, such as `logo.png` (the app icon shown in the UI). |

## Architecture

```
React UI ──invoke(group ids only)──▶ Tauri commands (src-tauri/src/lib.rs)
                                         │  holds the last ScanReport in state
                                         ▼
                           cleantale-core
  catalog (rules.toml) ─▶ roots (real home, canonical) ─▶ scan ─▶ walk (plan per group)
                                                          clean ─▶ re-plan + verify ─▶ remover (Trash)
  granted folder ─▶ analyze (tree) / duplicates (size ▶ BLAKE3 groups) ─▶ verify ─▶ remover (Trash)
                                                          history (JSON lines in the app data folder)
```

- **catalog.rs**: rules and deny patterns. A rule names a root kind (`user-caches`, `user-logs`), never a
  free path. Grouping is `per-child` (one group per sub-folder, usually one per app) or `whole`.
- **roots.rs**: resolves root kinds to canonical folders. Uses the real home from the password
  database, because in a sandboxed build `$HOME` points into the app container. Refuses any root that
  is not already canonical (a symlinked `~/Library` is refused, not followed).
- **walk.rs**: plans removal inside one group. Never follows symlinks, never crosses into another
  volume, keeps files newer than the rule's age, collapses a fully old sub-folder into one item, and
  records each item's identity (device, inode, type, mtime).
- **scan.rs**: builds groups, sizes them, marks large groups for review and groups whose owner app is
  running. Scanning never changes the disk.
- **clean.rs**: takes group ids from the last scan, rebuilds each group path from catalog and roots,
  checks identity, growth, deny list and running apps, plans again, then verifies every item right
  before removal. It, `analyze::trash` and `duplicates::trash` are the only places that remove files.
- **analyze.rs**: the space analyzer. Walks one folder the user granted (home or another folder)
  read-only into a compact tree (80-byte nodes, folders under 1 MB added up into their parent, a node
  budget; keep peak memory low, measured with `examples/analyze.rs`; no symlinks, no other volumes,
  other apps' containers not opened), and
  moves chosen tree entries to the Trash under its own guards (see invariant 8).
- **duplicates.rs**: the duplicate finder. Walks one granted folder read-only (no symlinks, no other
  volumes, never `~/Library`, also under another path spelling; the analyzer's guards on the whole
  path; below the folder also no hidden entries, package-like folders or developer folders; no files
  with a resource fork; iCloud-only files skipped and downloads turned off), keeps a
  record per file of at least 1 MB, then hashes only files sharing a size (BLAKE3 of head and tail,
  then the whole file). Hard links count once. Moves chosen copies to the Trash under invariant 9.
- **remover.rs**: Trash (macOS uses `NSFileManager`, which works in the sandbox) or delete (tests only).
- **src-tauri/src/macos.rs**: the `~/Library` grant and the analyzer's home / other-folder grants
  (open panel plus app-scoped security-scoped bookmarks restored at launch), running apps, app display
  names, "Show in Finder". AppKit calls run on the main thread.
- **src-tauri/src/analysis.rs**: analyzer commands. The webview sends a target ("home"/"other"),
  the tree id and node ids; every path is resolved from the tree on the Rust side.
- **src-tauri/src/duplicates.rs**: duplicate finder commands. Same targets and grants as the analyzer;
  the webview sends the search id and file ids only.

### Safety invariants (do not break; each one has tests)

1. The webview sends ids only (group ids, analyzer node ids, duplicate file ids). Paths always come from the catalog and the
   roots, or from the analyzer tree built on the Rust side.
2. The webview cannot request permanent deletion. `clean`, `analyze::trash` and `duplicates::trash`
   always use the Trash.
3. Nothing outside a rule root is ever removed; the group folder and the root themselves are kept.
4. Symlinks, mount points and special files are never touched anywhere. Cache folders directly under
   `~/Library/Caches` that are hidden, backup-like, Apple's own, updater staging or named after
   secrets are skipped by the deny list; inside an allowed group, every old regular file is eligible.
5. Files changed within the rule's age are kept. A cache folder whose name matches a running app
   (its bundle id, a segment of the bundle id, or its display name) is skipped.
6. Anything that changed between planning and removal is refused, not removed.
7. A group that was replaced or grew past what the user reviewed is refused until a new scan.
8. The analyzer only moves entries of the tree from the current run, after the user confirms the list.
   It refuses the analyzed folder itself, anything inside `~/Library` (also through a link), the home
   folder and its standard folders themselves (Desktop, Documents, Downloads…), photo and music
   libraries and secret-looking folders (anywhere in the path, also above the analyzed folder), anything
   holding one of those, unreadable folders and folders with unread parts, and any entry whose identity
   (or any parent's, up to the root) changed since the walk. A folder is walked again right before the
   move and must match what was reviewed. Without a known home folder, or on a platform without stable
   file identities (Windows for now), nothing moves. A saved analysis is display only.
9. The duplicate finder only moves files of its current search, and every group always keeps a copy.
   Removals (its own and the analyzer's) run one at a time. A request that names every remaining
   copy of a group is refused for that group. Before anything in
   a group moves, one copy that was not chosen must still be the same file (device, inode, size,
   exact modification time, same real parent folder, not a link, not iCloud-only) with the same full
   BLAKE3 hash; without it nothing in the group moves (also when copies vanished since the search).
   Each chosen file must pass the same checks, read through a descriptor opened without following
   links, outside protected places (Library, media libraries and secrets anywhere in the path; hidden
   entries, package-like and developer folders below the searched folder, files with a resource
   fork). Before each move the kept copy is read again and the chosen file's identity is checked
   once more. Hard links of one file are one copy. Nothing moves without a known
   home folder or on a platform without stable file identities (Windows for now).

A change that touches `walk.rs`, `clean.rs`, `analyze.rs`, `duplicates.rs`, `roots.rs`, `remover.rs` or the deny list needs a test that
proves the invariant still holds, and it counts as high risk in review.

### Platform notes

- macOS builds run in App Sandbox (`src-tauri/Entitlements.plist`): app-sandbox,
  user-selected read-write, app-scoped bookmarks, and `network.client` (WKWebView shows an empty
  window without it; the app itself makes no network calls).
- What a sandboxed build can reach after one `~/Library` grant is measured in
  [the sandbox spike](docs/research/2026-11-30-macos-sandbox-spike.md). Protected app data,
  other apps' containers and system temp are out of reach by design.
- Bundle id `com.cleantale.desktop` is permanent once the App Store Connect record exists.
- Windows support (phase 4) must keep the same invariants; verify paths under MSIX first.

## Commands

```sh
pnpm install
pnpm tauri dev                                         # run the app (not sandboxed)
cargo test -p cleantale-core                           # engine and safety tests
cargo clippy --workspace --all-targets                 # must be warning-free
pnpm build                                             # type-check and build the UI
cargo run -p cleantale-core --example scan --release   # read-only scan of this machine
cargo run -p cleantale-core --example duplicates --release  # read-only duplicate search (counts only)
scripts/check-privacy.sh                               # privacy check (also runs as pre-commit hook)
git config core.hooksPath .githooks                    # enable the hooks once per clone
```

Install the app for daily use (release build, App Sandbox, ad-hoc signed, not notarized) into
`~/Applications/CleanTale.app`, replacing the earlier copy:

```sh
scripts/install-local.sh
```

Sandboxed test build (ad-hoc signed, same entitlements as the store build):

```sh
pnpm tauri build --debug --bundles app --config '{"bundle":{"macOS":{"signingIdentity":"-"}}}'
```

## Development guidelines

- Code, comments, commit messages and repository docs are in English. UI text lives in
  `src/i18n.tsx` and every string exists in both Vietnamese and English.
- UI copy says what the app does: "move to Trash", "app caches". Never "speed up", "boost", "virus".
- Build the UI from our own components in `src/components/ui/` (Radix primitives underneath) and the design
  tokens in `src/index.css` (`bg-surface`, `text-ink-3`, `chart-1`…); never raw colors in screens. No shadcn/ui
  and no new UI library without a reason in the PR. Charts are plain SVG (`components/Donut.tsx`).
- Rules: add or change them in `rules.toml` with a `why` text in both languages and a test in
  `catalog.rs` or `tests/engine.rs`. Prefer adding to the deny list over widening a rule.
  Do not copy rules from GPL projects such as BleachBit.
- New Tauri commands take ids or plain values, never file paths from the webview.
- Keep `docs/PLAN.md` current: a PR that changes a decision, a phase or an open item updates it.
- Spikes go under `spikes/<name>/` with a dated report in `docs/research/`.

### Testing rules

- Never test cleaning on real user data. Use temp folders in tests, or a disposable folder such as
  `~/Library/Caches/com.cleantale.fixture` whose files you created and aged yourself; deselect every
  other group before cleaning, and remove the fixture (and its Trash entries) afterwards.
- Scanning a real machine is fine (it is read-only); its output stays local (see privacy rules).

## Privacy rules (personal data must never reach the repository)

This repository is public. Anything committed, pushed, or written in an issue or PR is public and
stays in git history. Removing it later needs a history rewrite.

Never commit, paste into a PR, issue or commit message, or upload:

- Screenshots or screen recordings of a real machine's scan, file lists, Finder, Trash or desktop.
  Use mockups, or a scan of a clean test user account with only fixture data.
- Output of a real scan or real folder listings (cache folder names reveal installed apps and private
  projects). Summarize as counts and sizes only ("about 20 GB in 100 groups").
- Real home paths or user names (`/Users/<name>`, `C:\Users\<name>`, `/home/<name>`). Write `~/...`,
  `%LOCALAPPDATA%\...` or `<user>`.
- Email addresses, phone numbers, real names other than the copyright line in `LICENSE`, machine
  names, serial numbers, IP addresses.
- Secrets of any kind: API keys, signing certificates, provisioning profiles, App Store Connect or
  Partner Center keys, `.env` files, keychain exports. Signing material stays in the developer's
  keychain or CI secrets, never in the repo.
- Logs, crash reports or `history.jsonl` copied from a real machine.

Also:

- Commit with the GitHub `noreply` email (`git config user.email <id>+<user>@users.noreply.github.com`).
- Test fixtures use invented names (`com.example.app`, `com.cleantale.fixture`), never names taken from
  a real cache folder.
- Research reports describe findings generically; keep raw measurements local.
- Before each commit the hooks run `scripts/check-privacy.sh` on staged changes and on the commit
  message. It blocks home paths,
  email addresses (except `noreply` and example domains), private keys and tokens, and images added
  outside `src-tauri/icons/`, `public/` and `docs/assets/`. Fix the content instead of bypassing the hook.
  If a match is a deliberate, harmless example, change it to a placeholder rather than adding an
  exception.
- If personal data was pushed anyway: stop, tell the maintainer, and remove it with a history rewrite;
  deleting it in a new commit is not enough.

## Workflow

1. Branch from `main` (`git switch -c <short-topic>`).
2. Make the change with tests; run tests, clippy, `pnpm build` and the privacy check.
3. Open a PR with a summary, what was checked and what was not.
4. Review: `/code-review high` for every change; changes to the cleaning engine are high risk and also
   get an adversarial second review focused on wrong-file deletion.
5. Merge into `main` and delete the branch.
6. From the updated `main`, run `scripts/install-local.sh` so `~/Applications/CleanTale.app` always
   matches `main` and can be used right away. Every task ends with this step, including UI-only and
   docs changes that touch the app. Signing with the developer identity and notarization happen only
   when publishing to the Mac App Store.

The user-facing app has no telemetry and no network access. Keep it that way.
