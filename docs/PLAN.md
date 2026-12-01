# CleanTale — product and delivery plan

Status: draft after the first interview (2026-11-30). Free app, open source under the MIT license.

## Decisions

| Topic | Decision |
|---|---|
| Stack | Tauri 2, React, TypeScript, Vite, Tailwind, Radix primitives with our own components and design tokens (shadcn/ui dropped 2026-12-01: its default theme made the app one color). Font: Be Vietnam Pro, bundled. Core logic in Rust. |
| Audience | Everyday users, not only developers. |
| Platforms | macOS first, Windows after. |
| Distribution | Mac App Store and Microsoft Store only. No direct-download build. Updates come from the stores, so the Tauri updater is not used. |
| v1 scope | Safe cache and junk cleanup only. No Docker, Xcode or node_modules (moved out of v1). |
| Duplicate finder | Pulled forward on 2026-12-01 (was v1.1); ships before the Mac App Store submission. Exact content match only (size, then BLAKE3 of head and tail, then full BLAKE3). Interview answers: one folder per search, the same home / other folder grants as Space analysis (no new entitlement); files of 1 MB or more; skips `~/Library` (iCloud Drive and containers live there), Photos/Music libraries, secret-looking folders, and below the searched folder hidden entries (dot names and Finder's hidden flag), folders named like packages (any extension of letters, so document packages apps register are covered) and developer folders (`node_modules`…); files with a resource fork are skipped; iCloud-only files are skipped and reads never download; hard links count once. Keep rule: oldest by default (creation time, then change time), newest or a preferred folder; the extra copies are preselected for review, and one copy per group always stays (AGENTS.md invariant 9). Own sidebar entry "Duplicates" under Space analysis. |
| Delete | Move to Trash / Recycle Bin by default. Permanent delete only when chosen per run. |
| Rules | Generic locations only (per-user caches, logs, temp where reachable), no app-specific rules. TOML catalog (`crates/cleantale-core/rules.toml`) for locations and the deny list, maintained by us; compiled into the app build (no remote rule download). |
| Bundle id | `com.cleantale.desktop` (permanent once the App Store Connect record exists; `.app` suffix avoided because Tauri warns it clashes with the bundle extension). |
| Telemetry | None. Feedback through GitHub Issues; the stores also need a support page and privacy policy URL. |
| Source | Open source, MIT license (`LICENSE`). The repository goes public once the owner confirms. |
| Background cleaning | Not in v1. Reminders only. |
| Languages | Vietnamese and English. Follows the system language (English unless the system prefers Vietnamese); Settings can pin Vietnamese or English or go back to System. Sidebar entries use a short `nav` label from `rules.toml` (16 characters at most) with the full title on hover. |
| Minimum OS | macOS 13+, Windows 10 22H2+. |
| Signing | Existing Apple Developer team. Microsoft Store signs MSIX packages itself. |
| Name | CleanTale (check name availability on both stores). |
| Logo | Leaf with a sparkle on a teal-green rounded tile, generated with Codex image generation; all icon sizes come from `src-tauri/icons/` via `pnpm tauri icon`. |
| Settings | Tabs: General (language, appearance light/dark/system), Access, Rules, About. On macOS also "Settings…" (⌘,) in the app menu. Stored locally only. |
| Window title | The app name appears once. macOS: overlay title bar without title text (traffic lights over the sidebar), logo and name in the sidebar. Windows: native title bar with the name (taskbar, Alt+Tab, Snap), logo only in the sidebar. |
| Scan modes | Quick (rules marked `quick` in `rules.toml`: app caches), full (every rule), or locations the user picks. The webview names locations by rule id only. |
| Scan progress and cancel | The scan emits `scan-progress` (groups done/total, current group, bytes found, a scan generation) and can be cancelled. Starting a scan drops the previous in-memory report; a cancelled scan keeps no report, so nothing can be cleaned until a scan finishes. One scan at a time. Each stored scan gets a `scanId`; `clean` takes it and refuses a selection made on an older scan. A group folder's identity is read before its walk and checked after it, and a per-child folder on another volume than its root is never a group. |
| Saved last scan | A summary of the last completed scan (time, mode, totals, per-group name, bytes, files, tier; no paths) is saved as `last-scan.json` in the app data folder and shown at launch. Display only: it is a separate type that cannot become a scan report, and `clean` only accepts the in-memory report of a fresh scan. It is not rewritten after a clean, so the UI labels it with its time. |
| Group breakdown | Read-only list of a group's largest direct sub-folders and files from the current scan (names only, cleanable bytes, files, newest change). The group folder is checked again like `clean` does; links and other volumes are counted, never entered. |
| Disk space | Total and available bytes of the volume holding the home folder, for the sidebar meter. "Available" excludes purgeable space on macOS, so it can be lower than Finder's figure. |
| Local install | After every task `scripts/install-local.sh` installs a sandboxed, ad-hoc signed release build into `~/Applications`. Developer-identity signing and notarization only for store releases. |

## Positioning

Competitors are free and built in: macOS Storage settings, Windows Storage Sense, plus CCleaner and BleachBit.
CleanTale wins on two things:

1. **Trust**: every rule says what it deletes and why it is safe; preview before cleaning; Trash by default; a history of every run; no data collection; open source.
2. **Clarity**: built-in tools hide per-app caches; CleanTale shows each app's cache with its name, icon and size, so people see where space went and choose. Rules are generic (OS cache and log locations), not tied to named third-party apps, which keeps Apple review risk low. Store metadata never names other apps.

Out of scope for good: RAM cleaning, registry cleaning, "speed up" claims. They do nothing useful, can break Windows, and get apps rejected by Apple.

BleachBit is GPL: do not copy its CleanerML rules into this MIT project. Write rules from our own research.

## Main risk: the Mac App Store sandbox

Phase 0 is done: see [the spike report](research/2026-11-30-macos-sandbox-spike.md). In short, one `~/Library` grant
(kept as a bookmark) reaches `~/Library/Caches` and `~/Library/Logs`; protected app data, other containers and system
temp stay out. macOS v1 cleans those generic locations only. The notes below are the original assumptions.

A Mac App Store app must run in App Sandbox. Consequences to verify in phase 0:

- The app only reaches folders the user grants through an open panel. Plan: onboarding asks once for `~/Library`, the app stores a security-scoped bookmark (Tauri has no built-in support; needs native code via `objc2` or a plugin).
- Other sandboxed apps' data under `~/Library/Containers` and `~/Library/Group Containers` is likely unreachable even with that grant. CapCut and Safari may live there.
- System temp folders (`/private/var/folders/...`) belong to other apps and are likely unreachable. The sandboxed app's own `$TMPDIR` points into its container.
- Moving to Trash must work through `NSFileManager trashItem` on granted paths.
- Apple review: describe the app as "review and remove app caches you choose", never "speed up your Mac".

Gate after phase 0: the macOS rule set contains only paths the sandboxed build can actually read and trash. Rules the sandbox cannot reach are dropped on macOS (they may still exist on Windows). There is no direct-download fallback. If too few valuable rules remain, revisit the macOS scope with the owner before phase 1.

Windows: Microsoft Store MSIX with `runFullTrust`. Phase 0 for Windows checks that deleting files in other apps' `%LOCALAPPDATA%` is not redirected by MSIX file system virtualization, and how to produce an MSIX from the Tauri build.

## Safety model (core engine)

- A rule = id, app, OS, path patterns under an allowed root, minimum file age, "app must not be running" process names, safety tier (safe / review), explanation text (vi, en).
- Allowed roots only: on macOS `~/Library/Caches` and `~/Library/Logs` (sandbox temp is the app's own container); on Windows per-user AppData caches and logs plus `%TEMP%`. Hard deny list: Documents, Desktop, Downloads, Pictures/Photos, Movies, Music, iCloud Drive, keychains, browser profiles except cache folders, any app data that is not cache.
- Canonicalize every path, never follow symlinks or junctions, refuse anything that resolves outside its rule root.
- Skip files modified in the last 24 hours (logs: 7 days). Skip a cache folder whose name is the bundle id of a running app (`NSWorkspace` running applications). Folders not named by bundle id rely on the age limit only.
- Scan is a dry run; cleaning only acts on the reviewed list, re-checked right before removal.
- Every run is logged (what, size, where it went) and shown in History.

## Phases and sessions

| # | Work | Model, effort | Output |
|---|---|---|---|
| 0 | macOS sandbox spike: minimal sandboxed Tauri app, `~/Library` bookmark grant, list which candidate rule paths are readable and trashable, trash via NSFileManager. Research and verify cache paths for the first rule set (macOS). | Opus, high | Done: feasibility report; macOS v1 = generic `~/Library/Caches` and `~/Library/Logs`. |
| 1 | Core: project scaffold, rule schema and loader, parallel scanner, safety guards, trash and history, Tauri commands with typed TS bindings, unit and safety tests (symlink escape, deny list, running app, age), first macOS rule set. | Fable, high (deletes user files; the engine design sets the safety of everything after it). Ran on Opus because the session was not switched. | Done: engine, 18 safety tests, minimal UI. Codex adversarial review focused on wrong-file deletion. |
| 2 | Done. UI: the four mockup screens (scan results by tier, review and confirm, history, settings), onboarding with the folder grant, i18n vi/en, empty and error states. | Opus, medium | Shippable macOS UI. |
| 2b | UI layout A. Done: sidebar with features on top and Settings at the bottom (one entry per rule, so new rules add views), scan hero, donut by group, ranked list with Safe/Review filter, detail card, sticky selection bar, own Radix components instead of shadcn/ui. Then, engine (PR #4) and UI: scan type (Quick = app caches, Full = all, Choose locations among catalog rules; never free folders, remembered between launches), progress ring with real cancel, the saved last scan viewable read-only with "Scan again to clean", a rule view that a scan did not cover offers to scan it, largest entries inside a group, disk space meter in the sidebar. Pause/resume is dropped while a full scan takes seconds. | Opus, medium (UI); Opus, high (engine) | A UI that grows with more rules and scan modes. |
| 2c | Space analysis (owner decision 2026-12-01, replaces "large-file explorer, only if users ask"): a read-only tree of the home folder or another folder the user grants (open panel, app-scoped bookmark; no new entitlement), donut and drill-down list, pause, resume and cancel, saved last result (display only), "Show in Finder", and moving chosen entries to the Trash behind AGENTS.md invariant 8. Other apps' containers are never opened (they trigger an extra consent prompt). Measured on the developer Mac (not sandboxed): about 720 GB, 7 million files, 1 to 2 minutes, 70 to 125 MB peak memory and a 13 MB tree kept afterwards (first version: 440 MB peak). Memory rules: 80-byte nodes, folders under 1 MB added up into their parent as each worker finishes, sub-folders of the analyzed folder walked in batches, at most 2 million nodes per walk (past it, folders and large files are only added up and their folder is not moved whole). | Opus, high | Answers "what fills my disk", not only caches. |
| 3 | Mac App Store release: entitlements, signing, App Store Connect listing, screenshots, review notes. | Opus, medium | v1.0 on the Mac App Store. |
| 4 | Windows: generic locations (`%TEMP%`, per-user crash dumps and caches, thumbnail cache; admin-only locations out of v1), verified under MSIX with `runFullTrust`; Microsoft Store listing. | Opus, high | v1.0 on the Microsoft Store. |
| 5 | Done, pulled forward before phase 3 (owner decision 2026-12-01). Duplicate finder: a granted folder, size then BLAKE3 hash, keep rule (oldest, newest, preferred folder), always keep one copy, skip iCloud and Photos library. Measured on the developer Mac (not sandboxed, home folder): about 18 thousand files of 1 MB or more, 14 seconds, 25 MB peak memory. | Opus, high | Ships with v1.0. |

Docker and developer-cache cleanup is out of scope: the sandbox blocks running the `docker` CLI on macOS, and deleting Docker files directly corrupts Docker.

## Verified in phase 2 (sandboxed, ad-hoc signed build)

- Onboarding grant through the open panel, bookmark restored after relaunch.
- Scan of the real `~/Library/Caches` (about 20 GB, 101 groups) and app display names from bundle ids.
- Trashing whole old folders from a disposable test cache folder; the recent file stayed; history written in the container.
- A sandboxed WKWebView needs `com.apple.security.network.client`, or the window stays empty (`src-tauri/Entitlements.plist`).

## Open items to verify (not facts yet)

- Make `scanId` required in `clean` once the new UI always sends it (optional for now so the current UI keeps building).
- A volume mounted directly under a cache root is skipped by a device check; no automated test covers it, because tests cannot mount a volume.
- Disk space on Windows (`GetDiskFreeSpaceExW`) comes with phase 4; the command returns an error there until then.
- Check in the sandboxed build that `disk_space` reads the volume through the granted cache folder (it falls back to the home and the app data folder).

- Where the public support page and privacy policy live (both stores require URLs).

- Duplicate finder: APFS clones share their blocks, so moving a clone frees little or nothing; the UI says
  "up to". Detecting clones (`ATTR_CMNEXT_CLONEID`) would make the freed figure exact.
- Duplicate finder in the sandboxed build: that iCloud-only (dataless) files are really skipped without a
  download, and that moving to the Trash works on an external or network volume picked as the other folder.
- Duplicate finder: the system's Trash move works on a path, so a file replaced in the instant between the
  last identity check and the move could still be moved (the analyzer has the same gap). Closing it needs an
  identity-bound move. The Library check by identity (for the `/System/Volumes/Data` spelling) has no
  automated test, because tests cannot create that alias.

- Generic Windows locations reachable from an MSIX `runFullTrust` app (phase 4 spike).
- Extend the deny list as real apps that keep non-regenerable data in `~/Library/Caches` are found (seeded in phase 1: Apple system caches, updater staging, names with secret/credential/token/password/keychain).
- Whether Microsoft Store individual developer registration is still free.
- Space analysis in the sandboxed build: which folders inside the granted home stay unreadable, whether
  reading inside a Photos library or Desktop/Documents/Downloads shows any extra macOS prompt, and the
  real scan time and memory there.
