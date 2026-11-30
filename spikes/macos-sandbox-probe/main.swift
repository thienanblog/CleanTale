// CleanTale macOS sandbox probe (phase 0 spike, throwaway).
// Answers: which cache folders can a Mac App Store (sandboxed) build list and
// trash, before and after the user grants ~/Library through an open panel?
//
// Modes (pass after `open -W -n CleanTaleProbe.app --args`):
//   baseline            probe without any grant
//   grant <~/path>      show an open panel at <path>, save an app-scoped
//                       security-scoped bookmark, then probe
//   bookmark            resolve the saved bookmarks (as after a relaunch), then probe
//
// Probing never touches existing files. Per folder it lists entries, then
// creates an empty canary file, moves it to the Trash and deletes it from there.
// The report is written to the container's Documents folder.

import AppKit
import Foundation

struct ProbeResult: Codable {
    var path: String
    var exists = false
    var listCount: Int?
    var listError: String?
    var canaryCreate: String?
    var canaryTrash: String?
    var canaryCleanup: String?
}

struct Report: Codable {
    var mode: String
    var grants: [String]
    var grantErrors: [String]
    var results: [ProbeResult]
}

let fm = FileManager.default
let realHome = String(cString: getpwuid(getuid())!.pointee.pw_dir)
let bookmarksKey = "bookmarks"

func confstrValue(_ name: Int32) -> String {
    let len = confstr(name, nil, 0)
    guard len > 0 else { return "" }
    var buf = [CChar](repeating: 0, count: len)
    confstr(name, &buf, len)
    return String(cString: buf)
}

func expand(_ raw: String) -> String {
    if raw.hasPrefix("~/") { return realHome + "/" + raw.dropFirst(2) }
    if raw == "$DARWIN_USER_TEMP_DIR" { return confstrValue(_CS_DARWIN_USER_TEMP_DIR) }
    if raw == "$DARWIN_USER_CACHE_DIR" { return confstrValue(_CS_DARWIN_USER_CACHE_DIR) }
    return raw
}

func loadCandidates() -> [String] {
    guard let url = Bundle.main.url(forResource: "candidates", withExtension: "txt"),
          let text = try? String(contentsOf: url, encoding: .utf8) else { return [] }
    return text.split(separator: "\n").map(String.init)
        .map { $0.trimmingCharacters(in: .whitespaces) }
        .filter { !$0.isEmpty && !$0.hasPrefix("#") }
        .map(expand)
}

func errText(_ error: Error) -> String {
    let ns = error as NSError
    return "\(ns.domain) \(ns.code): \(ns.localizedDescription)"
}

func probe(_ path: String) -> ProbeResult {
    var r = ProbeResult(path: path)
    var isDir: ObjCBool = false
    r.exists = fm.fileExists(atPath: path, isDirectory: &isDir)
    do {
        r.listCount = try fm.contentsOfDirectory(atPath: path).count
    } catch {
        r.listError = errText(error)
    }
    guard r.exists, isDir.boolValue else { return r }

    let canary = URL(fileURLWithPath: path).appendingPathComponent(".cleantale-probe-\(getpid())")
    do {
        try Data().write(to: canary, options: .withoutOverwriting)
    } catch {
        r.canaryCreate = "failed: \(errText(error))"
        return r
    }
    r.canaryCreate = "ok"
    var trashed: NSURL?
    var leftover: URL? = canary
    do {
        try fm.trashItem(at: canary, resultingItemURL: &trashed)
        r.canaryTrash = "ok -> \(trashed?.path ?? "?")"
        leftover = trashed as URL?
    } catch {
        r.canaryTrash = "failed: \(errText(error))"
    }
    guard let target = leftover else {
        r.canaryCleanup = "failed: trashed item location unknown"
        return r
    }
    do {
        try fm.removeItem(at: target)
        r.canaryCleanup = "removed \(target.path)"
    } catch {
        r.canaryCleanup = "failed: \(errText(error)) at \(target.path)"
    }
    return r
}

func savedBookmarks() -> [Data] {
    UserDefaults.standard.array(forKey: bookmarksKey) as? [Data] ?? []
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        let args = Array(CommandLine.arguments.dropFirst())
        let mode = args.first ?? "baseline"
        var report = Report(mode: args.joined(separator: " "), grants: [], grantErrors: [], results: [])
        var scoped: [URL] = []

        if mode == "grant" {
            NSApp.activate(ignoringOtherApps: true)
            // The panel opens on the target's parent with hidden files shown, so
            // the user selects the target itself. A wrong selection is retried.
            let target = URL(fileURLWithPath: expand(args.count > 1 ? args[1] : "~/Library")).standardizedFileURL
            var chosen: URL?
            for _ in 0..<3 where chosen == nil {
                let panel = NSOpenPanel()
                panel.canChooseDirectories = true
                panel.canChooseFiles = false
                panel.allowsMultipleSelection = false
                panel.showsHiddenFiles = true
                panel.directoryURL = target.deletingLastPathComponent()
                panel.message = "Select the \"\(target.lastPathComponent)\" folder, then press Grant"
                panel.prompt = "Grant"
                guard panel.runModal() == .OK, let url = panel.url else { break }
                // The sandbox grants every folder the user confirms, even one we
                // reject, so each confirmed folder is recorded as a grant.
                report.grants.append(url.path)
                // Accept the target or any folder that contains it (for example
                // the home folder, which is easier to pick than hidden ~/Library).
                let picked = url.standardizedFileURL.path
                if target.path == picked || target.path.hasPrefix(picked + "/") {
                    chosen = url
                } else {
                    report.grantErrors.append("wrong selection (still granted for this run): \(url.path)")
                }
            }
            if let url = chosen {
                do {
                    let data = try url.bookmarkData(options: .withSecurityScope,
                                                    includingResourceValuesForKeys: nil, relativeTo: nil)
                    UserDefaults.standard.set([data], forKey: bookmarksKey)
                } catch {
                    report.grantErrors.append("bookmark create: \(errText(error))")
                }
            } else {
                report.grantErrors.append("panel cancelled")
            }
        } else if mode == "bookmark" {
            for data in savedBookmarks() {
                var stale = false
                do {
                    let url = try URL(resolvingBookmarkData: data, options: .withSecurityScope,
                                      relativeTo: nil, bookmarkDataIsStale: &stale)
                    if url.startAccessingSecurityScopedResource() {
                        scoped.append(url)
                        report.grants.append(url.path + (stale ? " (stale, re-created)" : ""))
                        if stale, let fresh = try? url.bookmarkData(options: .withSecurityScope,
                                                                    includingResourceValuesForKeys: nil, relativeTo: nil) {
                            UserDefaults.standard.set([fresh], forKey: bookmarksKey)
                        }
                    } else {
                        report.grantErrors.append("startAccessing failed: \(url.path)")
                    }
                } catch {
                    report.grantErrors.append("bookmark resolve: \(errText(error))")
                }
            }
        }

        report.results = loadCandidates().map(probe)
        scoped.forEach { $0.stopAccessingSecurityScopedResource() }

        let docs = fm.urls(for: .documentDirectory, in: .userDomainMask)[0]
        let suffix = (args.isEmpty ? [mode] : args).joined(separator: "_").replacingOccurrences(of: "/", with: "_")
        let name = "report-\(suffix).json"
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try? fm.createDirectory(at: docs, withIntermediateDirectories: true)
        try? encoder.encode(report).write(to: docs.appendingPathComponent(name))
        NSApp.terminate(nil)
    }
}

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.setActivationPolicy(.regular)
app.run()
