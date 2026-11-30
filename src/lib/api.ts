// Typed wrappers for the Rust commands in src-tauri/src/lib.rs. Shapes mirror the serde output of
// cleantale-core (camelCase fields). The UI only sends group ids, never paths.
import { invoke } from "@tauri-apps/api/core";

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
}

export interface ScanReport {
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

export const api = {
  accessStatus: () => invoke<AccessStatus>("access_status"),
  requestAccess: (message: string, prompt: string) => invoke<GrantOutcome>("request_access", { message, prompt }),
  appNames: (names: string[]) => invoke<Record<string, string>>("app_names", { names }),
  rules: () => invoke<Rule[]>("rules"),
  scan: () => invoke<ScanReport>("scan"),
  /** Always moves to the Trash; the backend does not accept a mode from the UI. */
  clean: (groupIds: string[]) => invoke<CleanReport>("clean", { groupIds }),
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
