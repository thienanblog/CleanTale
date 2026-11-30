# Phase 0: macOS App Sandbox spike

Date: 2026-11-30. macOS 27.2.1, Apple silicon. Probe: `spikes/macos-sandbox-probe` (Swift, ad-hoc signed with
`app-sandbox`, `files.user-selected.read-write`, `files.bookmarks.app-scope`). The sandbox is enforced by the OS, so the
results apply to a Tauri build with the same entitlements.

Method: for each candidate folder the probe lists entries, creates an empty canary file, moves it to the Trash with
`NSFileManager trashItem` and deletes it from there. No existing file was touched; no canary was left behind (checked).

## Results

| Folder (size on the test Mac) | No grant | `~/Library` granted | After relaunch (bookmark) |
|---|---|---|---|
| `~/Library/Caches` (22 GB, all apps) | blocked | list + trash OK | list + trash OK |
| `~/Library/Caches/Google/Chrome` (4.5 GB), `Microsoft Edge`, `com.tdesktop.Telegram`, `com.vng.zalo` | blocked | OK | OK |
| `~/Library/Logs` (509 MB) | blocked | OK | OK |
| `~/Library/Caches/com.apple.Safari` | blocked | blocked | blocked |
| `Application Support/ZaloData/{Cache,Code Cache,GPUCache,logs}`, `Telegram Desktop/tdata/user_data` | blocked | OK | OK |
| `Application Support/discord/*`, `Application Support/Google/Chrome/Default/*` | blocked | blocked | blocked |
| `Containers/com.lemon.lvoverseas/.../CapCut/User Data/Cache` (8 GB) | blocked | blocked | blocked |
| `Containers/*/Data/Library/Caches`, `Group Containers/*` (CapCut, Safari, Teams) | blocked | blocked | blocked |
| `~/.Trash` | cannot list; trashing into it works | same | same |
| User temp (`DARWIN_USER_TEMP_DIR`, `..._CACHE_DIR`) | redirected to the probe's own container | same | same |

## Findings

1. **One grant of `~/Library` is enough and survives relaunch.** An app-scoped security-scoped bookmark resolved after
   relaunch with the same access. Trash via `NSFileManager trashItem` works on granted paths.
2. **The generic per-user cache folder is the main prize.** `~/Library/Caches` (22 GB here, Chrome alone 4.5 GB) and
   `~/Library/Logs` are fully reachable with that one grant, without targeting any specific app.
3. **macOS protects some apps' data.** Folders carrying `com.apple.macl` (Discord, Chrome under Application Support) stay
   blocked even after the grant. Safari caches are TCC-protected. Other apps' `Containers/*/Data/Library` and
   `Group Containers` are blocked.
4. **Other apps' containers need an extra consent prompt** ("would like to access data from other apps"). The CapCut
   cache was reachable in one run only, where the user had granted the whole home folder and allowed that prompt; with a
   `~/Library`-only grant it stayed blocked. Whether `~/Library` plus consent reaches it was not measured. The consent is
   tied to the app's signing identity, and either way it adds friction and review risk.
5. **System and other apps' temp folders are unreachable.** In the sandbox, `DARWIN_USER_TEMP_DIR` points into the app's
   own container. A "system temp" category does not exist on the Mac App Store build.
6. **The folder picker is error-prone.** In the first run the user granted `~/Library/CloudStorage` (a pre-selected row),
   in the second the home folder. The app must validate the selection and accept the target or any parent of it
   (home or `~/Library`), and retry otherwise.

## Decision for macOS v1 (owner, 2026-11-30)

Target generic locations only, no app-specific rules (lower Apple review risk, no extra consent prompts):

- `~/Library/Caches/<bundle-or-name>`: one row per folder, labeled with the owning app's name and icon when the folder name
  resolves to an installed app (`NSWorkspace urlForApplication(withBundleIdentifier:)`), otherwise the folder name.
- `~/Library/Logs` and `~/Library/Logs/DiagnosticReports`.
- Safety on top: skip caches of running apps, skip files modified in the last 24 hours, never follow symlinks, a reviewed
  deny list for apps known to keep non-regenerable data in `Caches` (maintained in the open rule catalog).

Dropped on macOS: CapCut, Discord, Chrome Application Support caches, Safari, Teams, system temp, emptying the Trash.
