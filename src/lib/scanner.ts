// Scan and clean state shared by the sidebar and the clean screens. The UI only sends group ids.
import { useRef, useState } from "react";
import { api, type CleanReport, type ScanReport } from "@/lib/api";

export type Phase = "idle" | "scanning" | "cleaning";

export interface Scanner {
  scan: ScanReport | null;
  scannedAt: Date | null;
  names: Record<string, string>;
  phase: Phase;
  /** A scan is refreshing the shown result (after cleaning); the dashboard stays visible. */
  refreshing: boolean;
  selected: Set<string>;
  result: CleanReport | null;
  runScan: (keepResult?: boolean) => Promise<void>;
  cancelScan: () => void;
  runClean: () => Promise<boolean>;
  setSelected: (update: (prev: Set<string>) => Set<string>) => void;
}

export function useScanner(onError: (message: string | null) => void, onHistoryChanged: () => void): Scanner {
  const [scan, setScan] = useState<ScanReport | null>(null);
  const [scannedAt, setScannedAt] = useState<Date | null>(null);
  const [names, setNames] = useState<Record<string, string>>({});
  const [phase, setPhase] = useState<Phase>("idle");
  const [selected, setSelectedState] = useState<Set<string>>(new Set());
  const [result, setResult] = useState<CleanReport | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  // Each scan gets a ticket; a cancelled or superseded scan's result is ignored.
  const ticket = useRef(0);
  // The backend scan still running, if any. The backend keeps whichever scan finishes last, so a new
  // scan waits for a cancelled one to settle; otherwise `clean` could check a report the user never saw.
  const inflight = useRef<Promise<unknown> | null>(null);

  /** `keepResult`: a refresh after cleaning, which keeps the dashboard and the result banner on screen. */
  async function runScan(keepResult = false) {
    const mine = ++ticket.current;
    setPhase("scanning");
    setRefreshing(keepResult);
    if (!keepResult) {
      setResult(null);
      onError(null);
    }
    try {
      while (inflight.current) await inflight.current.catch(() => {});
      if (mine !== ticket.current) return;
      const request = api.scan();
      inflight.current = request;
      request.then(
        () => inflight.current === request && (inflight.current = null),
        () => inflight.current === request && (inflight.current = null),
      );
      const report = await request;
      if (mine !== ticket.current) return;
      setScan(report);
      setScannedAt(new Date());
      setSelectedState(new Set(report.groups.filter((g) => g.preselected).map((g) => g.id)));
      const folderNames = report.groups.map((g) => g.child).filter((c): c is string => !!c);
      api
        .appNames(folderNames)
        .then((n) => mine === ticket.current && setNames(n))
        .catch(() => mine === ticket.current && setNames({}));
    } catch (e) {
      if (mine === ticket.current) onError(String(e));
    } finally {
      if (mine === ticket.current) {
        setPhase("idle");
        setRefreshing(false);
      }
    }
  }

  /**
   * The engine has no cancel yet, so the running scan finishes in the background and its result is
   * dropped. The earlier result is dropped too: the backend now holds the newer scan, and the list
   * the user reviews must match what `clean` checks against.
   */
  function cancelScan() {
    ticket.current++;
    setScan(null);
    setScannedAt(null);
    setSelectedState(new Set());
    setPhase("idle");
    setRefreshing(false);
  }

  async function runClean(): Promise<boolean> {
    setPhase("cleaning");
    onError(null);
    let ok = false;
    try {
      setResult(await api.clean([...selected]));
      onHistoryChanged();
      ok = true;
    } catch (e) {
      onError(String(e));
    }
    // The backend forgets a scan once it is used; scan again so the list matches the disk.
    void runScan(true);
    return ok;
  }

  return {
    scan,
    scannedAt,
    names,
    phase,
    refreshing,
    selected,
    result,
    runScan,
    cancelScan,
    runClean,
    setSelected: (update) => setSelectedState((prev) => update(prev)),
  };
}
