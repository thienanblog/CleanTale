// Scan and clean state shared by the sidebar and the clean screens. The UI only sends ids.
import { useEffect, useRef, useState } from "react";
import {
  api,
  isScanCancelled,
  type CleanReport,
  type DiskSpace,
  type Location,
  type Rule,
  type ScanMode,
  type ScanProgress,
  type ScanReport,
  type ScanSummary,
} from "@/lib/api";

export type Phase = "idle" | "scanning" | "cleaning";

/** What a scan covers: a mode, plus the location ids for "custom". */
export interface Scope {
  mode: ScanMode;
  ids: string[];
}

export interface Scanner {
  scan: ScanReport | null;
  scannedAt: Date | null;
  /** Rule ids the current scan covered (a quick scan leaves some out). */
  scannedRules: Set<string>;
  scanMode: ScanMode | null;
  /** The scope of the result on screen, for "Scan again". */
  shownScope: Scope | null;
  names: Record<string, string>;
  phase: Phase;
  /** A scan is refreshing the shown result (after cleaning); the dashboard stays visible. */
  refreshing: boolean;
  progress: ScanProgress | null;
  selected: Set<string>;
  result: CleanReport | null;
  /** The mode and locations the next scan uses (remembered between launches). */
  mode: ScanMode;
  setMode: (mode: ScanMode) => void;
  customIds: Set<string>;
  toggleCustom: (id: string, on: boolean) => void;
  locations: Location[];
  /** Reads location availability again (after the folder grant). */
  refreshLocations: () => void;
  /** Saved summary of the last completed scan; display only. */
  lastSummary: ScanSummary | null;
  viewSaved: boolean;
  setViewSaved: (on: boolean) => void;
  disk: DiskSpace | null;
  refreshDisk: () => void;
  runScan: (options?: { keepResult?: boolean; scope?: Scope }) => Promise<void>;
  cancelScan: () => void;
  runClean: () => Promise<boolean>;
  setSelected: (update: (prev: Set<string>) => Set<string>) => void;
}

const MODE_KEY = "cleantale.scanMode";
const LOCATIONS_KEY = "cleantale.scanLocations";

function load<T>(key: string, parse: (raw: string) => T | null): T | null {
  try {
    const raw = localStorage.getItem(key);
    return raw === null ? null : parse(raw);
  } catch {
    return null;
  }
}

function store(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Keep the choice for this session only.
  }
}

/** Rule ids a scope covers, the same way the engine resolves it. */
export function scopeRules(scope: Scope, rules: Rule[]): string[] {
  if (scope.mode === "quick") return rules.filter((r) => r.quick).map((r) => r.id);
  if (scope.mode === "full") return rules.map((r) => r.id);
  return scope.ids;
}

export function useScanner(
  rules: Rule[],
  onError: (message: string | null) => void,
  onHistoryChanged: () => void,
): Scanner {
  const [scan, setScan] = useState<ScanReport | null>(null);
  const [scannedAt, setScannedAt] = useState<Date | null>(null);
  const [scannedScope, setScannedScope] = useState<Scope | null>(null);
  const [names, setNames] = useState<Record<string, string>>({});
  const [phase, setPhase] = useState<Phase>("idle");
  const [refreshing, setRefreshing] = useState(false);
  const [progress, setProgress] = useState<ScanProgress | null>(null);
  const [selected, setSelectedState] = useState<Set<string>>(new Set());
  const [result, setResult] = useState<CleanReport | null>(null);
  const [mode, setModeState] = useState<ScanMode>(
    () => load(MODE_KEY, (v) => (v === "quick" || v === "full" || v === "custom" ? v : null)) ?? "full",
  );
  const [customIds, setCustomIds] = useState<Set<string> | null>(() =>
    load(LOCATIONS_KEY, (v) => {
      const ids = JSON.parse(v);
      return Array.isArray(ids) ? new Set(ids.filter((x): x is string => typeof x === "string")) : null;
    }),
  );
  const [locations, setLocations] = useState<Location[]>([]);
  const [lastSummary, setLastSummary] = useState<ScanSummary | null>(null);
  const [viewSaved, setViewSaved] = useState(false);
  const [disk, setDisk] = useState<DiskSpace | null>(null);

  // Each scan gets a ticket; a cancelled or superseded scan's result is ignored.
  const ticket = useRef(0);
  // The backend runs one scan at a time (a second one is refused as busy), so a new scan waits
  // for a cancelled one to settle.
  const inflight = useRef<Promise<unknown> | null>(null);
  // Progress events of older scans are dropped by generation.
  const latestGeneration = useRef(0);
  const minGeneration = useRef(0);

  const refreshDisk = () => api.diskSpace().then(setDisk).catch(() => setDisk(null));
  const refreshSummary = () => api.lastScan().then(setLastSummary).catch(() => {});
  const refreshLocations = () =>
    api
      .locations()
      .then((list) => {
        setLocations(list);
        // First launch: every location is ticked for "choose locations".
        setCustomIds((prev) => prev ?? new Set(list.map((l) => l.id)));
      })
      .catch(() => {});

  // App names for the saved result, looked up only when it is shown (the lookup runs on the
  // main thread on macOS); names already known are kept.
  function showSaved(on: boolean) {
    setViewSaved(on);
    if (!on || !lastSummary) return;
    const missing = lastSummary.groups.map((g) => g.child).filter((c): c is string => !!c && !(c in names));
    if (missing.length > 0)
      api
        .appNames(missing)
        .then((n) => setNames((prev) => ({ ...n, ...prev })))
        .catch(() => {});
  }

  useEffect(() => {
    refreshLocations();
    refreshSummary();
    refreshDisk();
    let alive = true;
    let off: (() => void) | undefined;
    api
      .onScanProgress((p) => {
        latestGeneration.current = Math.max(latestGeneration.current, p.generation);
        if (p.generation >= minGeneration.current) setProgress(p);
      })
      .then((unlisten) => (alive ? (off = unlisten) : unlisten()))
      .catch(() => {});
    return () => {
      alive = false;
      off?.();
    };
  }, []);

  async function runScan(options: { keepResult?: boolean; scope?: Scope } = {}) {
    const keepResult = options.keepResult ?? false;
    const picked = locations.length > 0 ? locations.filter((l) => l.available && customIds?.has(l.id)).map((l) => l.id) : [...(customIds ?? [])];
    const requested: Scope = options.scope ?? (keepResult && scannedScope ? scannedScope : { mode, ids: picked });
    // Saved ids can outlive a catalog change; the engine refuses unknown ids and an empty list.
    // Drop unknown ids, and fall back to a full scan when none is left.
    const known = new Set(rules.map((r) => r.id));
    const ids = requested.ids.filter((id) => known.size === 0 || known.has(id));
    const scope: Scope = requested.mode === "custom" && ids.length === 0 ? { mode: "full", ids: [] } : { ...requested, ids };
    const mine = ++ticket.current;
    setPhase("scanning");
    setRefreshing(keepResult);
    setProgress(null);
    setViewSaved(false);
    if (!keepResult) {
      setResult(null);
      onError(null);
    }
    try {
      while (inflight.current) await inflight.current.catch(() => {});
      if (mine !== ticket.current) return;
      // Everything an older scan emitted arrived before its promise settled.
      minGeneration.current = latestGeneration.current + 1;
      const request = api.scan(scope.mode, scope.mode === "custom" ? scope.ids : undefined);
      inflight.current = request;
      const clear = () => {
        if (inflight.current === request) inflight.current = null;
      };
      request.then(clear, clear);
      const report = await request;
      if (mine !== ticket.current) return;
      setScan(report);
      setScannedAt(new Date());
      setScannedScope(scope);
      setSelectedState(new Set(report.groups.filter((g) => g.preselected).map((g) => g.id)));
      refreshSummary();
      const folderNames = report.groups.map((g) => g.child).filter((c): c is string => !!c);
      api
        .appNames(folderNames)
        .then((n) => mine === ticket.current && setNames((prev) => ({ ...prev, ...n })))
        .catch(() => mine === ticket.current && setNames({}));
    } catch (e) {
      if (mine === ticket.current && !isScanCancelled(e)) onError(String(e));
    } finally {
      if (mine === ticket.current) {
        setPhase("idle");
        setRefreshing(false);
        setProgress(null);
      }
    }
  }

  /** Stops the running scan. The backend drops it, so the earlier result goes too. */
  function cancelScan() {
    ticket.current++;
    api.cancelScan().catch(() => {});
    setScan(null);
    setScannedAt(null);
    setScannedScope(null);
    setSelectedState(new Set());
    setProgress(null);
    setPhase("idle");
    setRefreshing(false);
  }

  async function runClean(): Promise<boolean> {
    if (!scan) return false;
    setPhase("cleaning");
    onError(null);
    let ok = false;
    try {
      // The scan id ties the selection to the report it was made on; an older one is refused.
      setResult(await api.clean([...selected], scan.scanId));
      onHistoryChanged();
      refreshDisk();
      ok = true;
    } catch (e) {
      onError(String(e));
    }
    // The backend forgets a scan once it is used; scan again so the list matches the disk.
    void runScan({ keepResult: true });
    return ok;
  }

  return {
    scan,
    scannedAt,
    scannedRules: new Set(scannedScope ? scopeRules(scannedScope, rules) : []),
    scanMode: scannedScope?.mode ?? null,
    shownScope: scannedScope,
    names,
    phase,
    refreshing,
    progress,
    selected,
    result,
    mode,
    setMode: (m) => {
      store(MODE_KEY, m);
      setModeState(m);
    },
    customIds: customIds ?? new Set(),
    toggleCustom: (id, on) => {
      const next = new Set(customIds ?? []);
      if (on) next.add(id);
      else next.delete(id);
      store(LOCATIONS_KEY, JSON.stringify([...next]));
      setCustomIds(next);
    },
    locations,
    refreshLocations,
    lastSummary,
    viewSaved,
    setViewSaved: showSaved,
    disk,
    refreshDisk,
    runScan,
    cancelScan,
    runClean,
    setSelected: (update) => setSelectedState((prev) => update(prev)),
  };
}
