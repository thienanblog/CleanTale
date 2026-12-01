// Typed wrappers for the Rust commands in src-tauri/src/lib.rs. Shapes mirror the serde output of
// cleantale-core (camelCase fields). The UI only sends group ids, never paths.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Tier = "safe" | "review";
export type Mode = "trash" | "delete";

export interface Text {
  en: string;
  vi: string;
}

export interface Rule {
  id: string;
  platform: "macos" | "windows";
  root: "user-caches" | "user-logs";
  grouping: "per-child" | "whole";
  min_age_hours: number;
  tier: Tier;
  review_above_bytes: number | null;
  /** Part of the quick scan ("app caches only"). */
  quick: boolean;
  title: Text;
  /** Short sidebar label; falls back to `title`. */
  nav: Text | null;
  why: Text;
  deny: string[];
}

export interface Group {
  id: string;
  ruleId: string;
  child: string | null;
  path: string;
  tier: Tier;
  preselected: boolean;
  ownerRunning: boolean;
  bytes: number;
  files: number;
  items: number;
  keptRecent: number;
  skippedLinks: number;
  errors: number;
  /** Newest modification time of any file in the group, seconds since the Unix epoch. */
  newestModified: number | null;
}

export interface ScanReport {
  /** Pass it to `api.clean` so a selection from an older scan is refused. */
  scanId: number;
  groups: Group[];
  totalBytes: number;
  durationMs: number;
  unavailableRules: string[];
}

export interface CleanReport {
  mode: Mode;
  freedBytes: number;
  removedItems: number;
  removedFiles: number;
  cleanedGroups: string[];
  rejected: { groupId: string; reason: string }[];
  failures: { path: string; reason: string }[];
}

export interface HistoryEntry {
  at: number;
  mode: Mode;
  freedBytes: number;
  removedItems: number;
  removedFiles: number;
  failedItems: number;
  groups: string[];
}

export interface AccessStatus {
  sandboxed: boolean;
  ready: boolean;
}

export type GrantOutcome = "granted" | "cancelled" | "wrongFolder";

/** "quick": app caches only; "full": every location; "custom": the locations passed by id. */
export type ScanMode = "quick" | "full" | "custom";

/** A scannable location (one catalog rule). Ids only; paths never cross to the webview. */
export interface Location {
  id: string;
  title: Text;
  why: Text;
  quick: boolean;
  /** Readable now (false before the user grants access). */
  available: boolean;
}

/** Payload of the `scan-progress` event. */
export interface ScanProgress {
  /** Increases with every scan; drop events whose generation is older than the latest seen. */
  generation: number;
  done: number;
  total: number;
  ruleId: string;
  /** Folder name of the group just measured; null for a whole-location group. */
  child: string | null;
  bytesFound: number;
}

/** Saved summary of the last completed scan. Display only: cleaning always needs a new scan. */
export interface ScanSummary {
  version: number;
  /** Seconds since the Unix epoch. */
  at: number;
  mode: ScanMode;
  ruleIds: string[];
  totalBytes: number;
  groupCount: number;
  durationMs: number;
  unavailableRules: string[];
  /** Largest first, at most 1000. */
  groups: {
    id: string;
    ruleId: string;
    child: string | null;
    tier: Tier;
    bytes: number;
    files: number;
    newestModified: number | null;
  }[];
}

export interface BreakdownEntry {
  /** Name inside the group folder (never a full path). */
  name: string;
  isDir: boolean;
  /** Cleanable bytes and files (older than the rule's age). */
  bytes: number;
  files: number;
  keptRecent: number;
  /** Seconds since the Unix epoch. */
  newestModified: number | null;
}

export interface Breakdown {
  groupId: string;
  /** Largest first. */
  entries: BreakdownEntry[];
  /** Everything after the limit, added up. */
  rest: { count: number; bytes: number; files: number };
  /** Symlinks, special files and mount points anywhere in the group (never entered). */
  skipped: number;
  errors: number;
}

export interface DiskSpace {
  totalBytes: number;
  /** Excludes purgeable space on macOS, so it can be lower than Finder's figure. */
  availableBytes: number;
}

/** `api.scan` rejects with this after `api.cancelScan()`. */
export const SCAN_CANCELLED = "scan-cancelled";
/** `api.scan` rejects with this while another scan is running. */
export const SCAN_BUSY = "scan-busy";

export function isScanCancelled(error: unknown): boolean {
  return error === SCAN_CANCELLED;
}

/** A folder the space analyzer can walk: the home folder, or the last other folder picked. */
export interface AnalyzeTarget {
  id: "home" | "other";
  /** Folder name for display (never a full path). */
  name: string;
  /** Readable now; otherwise ask with `analyzeGrant` first. */
  available: boolean;
}

export interface AnalysisResult {
  /** Pass it back with every list, reveal and trash call. */
  treeId: number;
  target: "home" | "other";
  rootName: string;
  totalBytes: number;
  files: number;
  /** Symlinks, special files and mount points that were not entered. */
  skipped: number;
  /** Entries that could not be read (protected by macOS or no permission). */
  errors: number;
  durationMs: number;
}

/** Payload of the `analyze-progress` event. */
export interface AnalyzeProgress {
  generation: number;
  files: number;
  folders: number;
  bytes: number;
  /** Name of the folder just read. */
  current: string;
}

/** Why an entry cannot be moved to the Trash from the analyzer. */
export type Protection =
  | "root"
  | "library"
  | "standardFolder"
  | "mediaLibrary"
  | "secrets"
  | "unreadable"
  | "incomplete"
  | "unavailable";

export interface AnalyzeEntry {
  id: number;
  name: string;
  kind: "dir" | "file";
  bytes: number;
  files: number;
  /** Seconds since the Unix epoch. */
  newestModified: number | null;
  unreadable: boolean;
  hasChildren: boolean;
  /** Set when the entry cannot be moved to the Trash from here. */
  protection: Protection | null;
}

export interface AnalyzeListing {
  node: AnalyzeEntry;
  /** From the analyzed folder down to this one. */
  trail: { id: number; name: string }[];
  /** Largest first. */
  entries: AnalyzeEntry[];
  /** Entries after the limit, added up. */
  rest: { count: number; bytes: number; files: number };
  /** Small files and folders under 1 MB directly in this folder, added up (no entries of their own). */
  small: { count: number; bytes: number; files: number };
  /** The folder was too large to list fully; part of it is only added up in `small`. */
  folded: boolean;
}

export interface AnalyzeTrashReport {
  movedItems: number;
  movedFiles: number;
  freedBytes: number;
  movedNames: string[];
  rejected: { id: number; reason: string }[];
  failures: { id: number; reason: string }[];
}

/** Saved summary of the last finished analysis. Display only. */
export interface AnalysisSummary {
  version: number;
  at: number;
  target: "home" | "other";
  rootName: string;
  totalBytes: number;
  files: number;
  durationMs: number;
  entries: { name: string; kind: "dir" | "file"; bytes: number; files: number }[];
}

/** `api.analyzeStart` rejects with this after `api.analyzeCancel()`. */
export const ANALYZE_CANCELLED = "analyze-cancelled";
/** List, reveal and trash reject with this when the tree id is not the current analysis. */
export const ANALYZE_STALE = "analyze-stale";

/** Payload of the `duplicates-progress` event. */
export interface DuplicatesProgress {
  generation: number;
  /** "listing" while folders are read, "comparing" while files of the same size are read. */
  phase: "listing" | "comparing";
  /** While comparing: 1 for the quick head-and-tail pass, 2 for the whole-file pass. */
  pass: number;
  folders: number;
  /** Files of at least 1 MB seen so far. */
  files: number;
  /** Bytes to read while comparing, and bytes read so far. */
  totalBytes: number;
  doneBytes: number;
  /** Name of the folder or file just read. */
  current: string;
}

export interface DuplicateFile {
  id: number;
  name: string;
  /** Index into `DuplicatesView.folders`. */
  folder: number;
  /** Seconds since the Unix epoch (0 = unknown). */
  modified: number;
  created: number;
}

export interface DuplicateGroup {
  id: number;
  /** Size of one copy, in bytes. */
  size: number;
  files: DuplicateFile[];
}

/** Groups of files with exactly the same content, largest waste first. */
export interface DuplicatesView {
  rootName: string;
  /** Folders relative to the searched folder ("" is the folder itself), joined with "/". */
  folders: string[];
  groups: DuplicateGroup[];
  /** Smaller groups left out of `groups`. */
  hiddenGroups: number;
  groupCount: number;
  /** Bytes the extra copies take (every copy but one per group). */
  extraBytes: number;
  scannedFiles: number;
  skippedFolders: number;
  /** Files only in iCloud, skipped so nothing is downloaded. */
  cloudFiles: number;
  errors: number;
  /** The chosen folder is protected (Library, a library or a secrets folder); nothing was searched. */
  rootProtected: boolean;
  /** Moving to the Trash works on this platform (not yet on Windows). */
  canTrash: boolean;
  durationMs: number;
}

export interface DuplicatesResult extends DuplicatesView {
  /** Pass it back with every view, reveal and trash call. */
  searchId: number;
  target: "home" | "other";
}

export interface DuplicatesTrashReport {
  movedFiles: number;
  freedBytes: number;
  movedNames: string[];
  rejected: { id: number; reason: string }[];
  failures: { id: number; reason: string }[];
}

/** `api.duplicatesStart` rejects with this after `api.duplicatesCancel()`. */
export const DUPLICATES_CANCELLED = "duplicates-cancelled";
/** View, reveal and trash reject with this when the search id is not the current search. */
export const DUPLICATES_STALE = "duplicates-stale";
/** `api.duplicatesStart` rejects with this when the folder is gone or cannot be read. */
export const DUPLICATES_UNREADABLE = "duplicates-unreadable";

export const api = {
  accessStatus: () => invoke<AccessStatus>("access_status"),
  requestAccess: (message: string, prompt: string) => invoke<GrantOutcome>("request_access", { message, prompt }),
  appNames: (names: string[]) => invoke<Record<string, string>>("app_names", { names }),
  rules: () => invoke<Rule[]>("rules"),
  locations: () => invoke<Location[]>("locations"),
  /**
   * Scans every location by default. Starting a scan drops the previous one: nothing can be
   * cleaned until it finishes. Rejects with SCAN_CANCELLED after cancelScan().
   */
  scan: (mode: ScanMode = "full", locations?: string[]) => invoke<ScanReport>("scan", { mode, locations }),
  /** Returns false when no scan was running. */
  cancelScan: () => invoke<boolean>("cancel_scan"),
  /** Saved summary of the last completed scan, or null. Its group ids cannot be cleaned. */
  lastScan: () => invoke<ScanSummary | null>("last_scan"),
  /** Top direct entries of a group from the current scan (default 20, at most 200). */
  groupBreakdown: (groupId: string, limit?: number) => invoke<Breakdown>("group_breakdown", { groupId, limit }),
  diskSpace: () => invoke<DiskSpace>("disk_space"),
  /**
   * Listens for scan progress (throttled, `done` only increases). A scan with nothing to measure
   * sends no event; the `scan` promise is what ends a scan. Call the returned function to stop.
   */
  onScanProgress: (handler: (progress: ScanProgress) => void): Promise<UnlistenFn> =>
    listen<ScanProgress>("scan-progress", (event) => handler(event.payload)),
  /**
   * Always moves to the Trash; the backend does not accept a mode from the UI. Pass the
   * `scanId` of the report the selection was made on: a selection from an older scan is refused.
   */
  clean: (groupIds: string[], scanId?: number) => invoke<CleanReport>("clean", { groupIds, scanId }),
  history: () => invoke<HistoryEntry[]>("history"),

  analyzeTargets: () => invoke<AnalyzeTarget[]>("analyze_targets"),
  /** Folder picker for "home" (must be the home folder) or "other" (any folder). */
  analyzeGrant: (target: AnalyzeTarget["id"], message: string, prompt: string) =>
    invoke<GrantOutcome>("analyze_grant", { target, message, prompt }),
  /** One walk at a time; drops the previous tree. Rejects with ANALYZE_CANCELLED after a cancel. */
  analyzeStart: (target: AnalyzeTarget["id"]) => invoke<AnalysisResult>("analyze_start", { target }),
  analyzePause: () => invoke<boolean>("analyze_pause"),
  analyzeResume: () => invoke<boolean>("analyze_resume"),
  analyzeCancel: () => invoke<boolean>("analyze_cancel"),
  /** One folder of the current tree; the analyzed folder itself when nodeId is omitted. */
  analyzeList: (treeId: number, nodeId?: number, limit?: number) =>
    invoke<AnalyzeListing>("analyze_list", { treeId, nodeId, limit }),
  analyzeReveal: (treeId: number, nodeId: number) => invoke<void>("analyze_reveal", { treeId, nodeId }),
  /** Always the Trash. Protected entries and anything changed since the walk are refused. */
  analyzeTrash: (treeId: number, nodeIds: number[]) => invoke<AnalyzeTrashReport>("analyze_trash", { treeId, nodeIds }),
  analyzeLast: () => invoke<AnalysisSummary | null>("analyze_last"),
  onAnalyzeProgress: (handler: (progress: AnalyzeProgress) => void): Promise<UnlistenFn> =>
    listen<AnalyzeProgress>("analyze-progress", (event) => handler(event.payload)),

  /** Searches "home" or "other" (the analyzer's folders). One search at a time; drops the previous one. */
  duplicatesStart: (target: AnalyzeTarget["id"]) => invoke<DuplicatesResult>("duplicates_start", { target }),
  duplicatesCancel: () => invoke<boolean>("duplicates_cancel"),
  duplicatesView: (searchId: number) => invoke<DuplicatesView>("duplicates_view", { searchId }),
  duplicatesReveal: (searchId: number, fileId: number) => invoke<void>("duplicates_reveal", { searchId, fileId }),
  /** Always the Trash. The backend keeps at least one checked copy per group and refuses changed files. */
  duplicatesTrash: (searchId: number, fileIds: number[]) =>
    invoke<DuplicatesTrashReport>("duplicates_trash", { searchId, fileIds }),
  onDuplicatesProgress: (handler: (progress: DuplicatesProgress) => void): Promise<UnlistenFn> =>
    listen<DuplicatesProgress>("duplicates-progress", (event) => handler(event.payload)),
};

const UNITS = ["B", "KB", "MB", "GB", "TB"];

/** 1536 -> "1,5 KB" (decimal units, like Finder). */
export function formatBytes(bytes: number, lang: "vi" | "en" = "vi"): string {
  const locale = lang === "vi" ? "vi-VN" : "en-US";
  let value = bytes;
  let unit = 0;
  while (value >= 1000 && unit < UNITS.length - 1) {
    value /= 1000;
    unit += 1;
  }
  const digits = unit === 0 || value >= 100 ? 0 : 1;
  return `${value.toLocaleString(locale, { maximumFractionDigits: digits })} ${UNITS[unit]}`;
}
