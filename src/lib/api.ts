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
