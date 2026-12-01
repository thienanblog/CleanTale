// Space analysis: pick the home folder or another folder, walk it (read-only, with pause and
// cancel), then drill into folders with a donut and a ranked list. Chosen entries can be moved to
// the Trash; the engine refuses protected entries and anything changed since the walk.
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { AlertTriangle, ChevronRight, File, Folder, FolderOpen, HardDrive, Home, Pause, Play, RotateCw, Search, Trash2 } from "lucide-react";
import { cn } from "cn";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from "@/components/ui/dialog";
import { Panel, Tag } from "@/components/ui/tag";
import { Donut, ScanRing, type Slice } from "@/components/Donut";
import { Screen } from "@/components/Screen";
import { useI18n, type Strings } from "@/i18n";
import {
  ANALYZE_CANCELLED,
  ANALYZE_STALE,
  api,
  formatBytes,
  type AnalysisResult,
  type AnalysisSummary,
  type AnalyzeEntry,
  type AnalyzeListing,
  type AnalyzeProgress,
  type AnalyzeTarget,
  type AnalyzeTrashReport,
  type Protection,
} from "@/lib/api";

const PALETTE = ["--chart-1", "--chart-2", "--chart-3", "--chart-4", "--chart-5", "--chart-6"].map((v) => `var(${v})`);
const OTHER_COLOR = "var(--chart-other)";
const OTHER_ID = -1;
const LIST_LIMIT = 100;

type Phase = "start" | "running" | "done";

/** A chosen entry, with the folders above it so a nested choice is not counted twice, and the
 * analysis it came from: node ids are only meaningful within one tree. */
interface Chosen {
  entry: AnalyzeEntry;
  ancestors: number[];
  treeId: number;
}

/** A listing with the analysis it belongs to. */
type Shown = AnalyzeListing & { treeId: number };

function protectionText(t: Strings, p: Protection) {
  switch (p) {
    case "root":
      return t.protRoot;
    case "library":
      return t.protLibrary;
    case "standardFolder":
      return t.protStandardFolder;
    case "mediaLibrary":
      return t.protMediaLibrary;
    case "secrets":
      return t.protSecrets;
    case "unreadable":
      return t.protUnreadable;
    case "incomplete":
      return t.protIncomplete;
    case "unavailable":
      return t.protUnavailable;
  }
}

function daysSince(secs: number) {
  const then = new Date(secs * 1000);
  const now = new Date();
  const day = (d: Date) => Date.UTC(d.getFullYear(), d.getMonth(), d.getDate());
  return Math.max(0, Math.round((day(now) - day(then)) / 86_400_000));
}

export function AnalyzeScreen({ onTrashed }: { onTrashed: () => void }) {
  const { t, lang } = useI18n();
  const size = (b: number) => formatBytes(b, lang);

  const [phase, setPhase] = useState<Phase>("start");
  const [targets, setTargets] = useState<AnalyzeTarget[]>([]);
  const [summary, setSummary] = useState<AnalysisSummary | null>(null);
  const [progress, setProgress] = useState<AnalyzeProgress | null>(null);
  const [paused, setPaused] = useState(false);
  const [result, setResult] = useState<AnalysisResult | null>(null);
  const [listing, setListing] = useState<Shown | null>(null);
  const [chosen, setChosen] = useState<Map<number, Chosen>>(new Map());
  const [hovered, setHovered] = useState<number | null>(null);
  const [focusId, setFocusId] = useState<number | null>(null);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [trashing, setTrashing] = useState(false);
  const [report, setReport] = useState<AnalyzeTrashReport | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const runTicket = useRef(0);
  // The analysis on screen and the latest folder request: late answers of older ones are dropped.
  const currentTree = useRef<number | null>(null);
  const loadTicket = useRef(0);
  // The backend runs one walk at a time; a new one waits for a cancelled one to settle.
  const inflight = useRef<Promise<unknown> | null>(null);
  // Progress events of older walks are dropped by generation.
  const latestGeneration = useRef(0);
  const minGeneration = useRef(0);

  const refreshTargets = () => api.analyzeTargets().then(setTargets).catch(() => {});
  useEffect(() => {
    refreshTargets();
    api.analyzeLast().then(setSummary).catch(() => {});
    let alive = true;
    let off: (() => void) | undefined;
    api
      .onAnalyzeProgress((p) => {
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

  async function load(treeId: number, nodeId?: number) {
    const mine = ++loadTicket.current;
    try {
      const data = await api.analyzeList(treeId, nodeId, LIST_LIMIT);
      if (mine !== loadTicket.current || treeId !== currentTree.current) return;
      setListing({ ...data, treeId });
      setFocusId(null);
      setHovered(null);
    } catch (e) {
      if (mine !== loadTicket.current || treeId !== currentTree.current) return;
      if (String(e) === ANALYZE_STALE) {
        setMessage(t.staleTree);
        setPhase("start");
      } else setMessage(`${t.errorPrefix} ${String(e)}`);
    }
  }

  async function start(target: AnalyzeTarget["id"]) {
    const mine = ++runTicket.current;
    setMessage(null);
    setReport(null);
    setProgress(null);
    setPaused(false);
    setChosen(new Map());
    setListing(null);
    currentTree.current = null;
    loadTicket.current++;
    setPhase("running");
    try {
      while (inflight.current) await inflight.current.catch(() => {});
      if (mine !== runTicket.current) return;
      // Everything an older walk emitted arrived before its promise settled.
      minGeneration.current = latestGeneration.current + 1;
      const request = api.analyzeStart(target);
      inflight.current = request;
      const clear = () => {
        if (inflight.current === request) inflight.current = null;
      };
      request.then(clear, clear);
      const r = await request;
      if (mine !== runTicket.current) return;
      currentTree.current = r.treeId;
      setResult(r);
      setPhase("done");
      api.analyzeLast().then(setSummary).catch(() => {});
      await load(r.treeId);
    } catch (e) {
      if (mine !== runTicket.current) return;
      setPhase("start");
      if (String(e) !== ANALYZE_CANCELLED) setMessage(`${t.errorPrefix} ${String(e)}`);
    }
  }

  async function grantAndStart(target: AnalyzeTarget["id"]) {
    setMessage(null);
    try {
      const outcome = await api.analyzeGrant(
        target,
        target === "home" ? t.grantHomeMessage : t.grantOtherMessage,
        target === "home" ? t.panelPrompt : t.analyzeButton,
      );
      if (outcome === "wrongFolder") setMessage(t.wrongHome);
      if (outcome !== "granted") return;
      await refreshTargets();
      await start(target);
    } catch (e) {
      setMessage(`${t.errorPrefix} ${String(e)}`);
    }
  }

  function cancel() {
    runTicket.current++;
    api.analyzeCancel().catch(() => {});
    setPhase("start");
    setProgress(null);
  }

  function togglePause() {
    if (paused) api.analyzeResume().then(() => setPaused(false)).catch(() => {});
    else api.analyzePause().then(() => setPaused(true)).catch(() => {});
  }

  // Donut slices for the folder on screen: the six largest entries, then the rest together.
  const slices: Slice[] = useMemo(() => {
    if (!listing) return [];
    const top = listing.entries
      .slice(0, PALETTE.length)
      .map((e, i) => ({ id: String(e.id), label: e.name, bytes: e.bytes, color: PALETTE[i] }));
    const restBytes =
      listing.entries.slice(PALETTE.length).reduce((s, e) => s + e.bytes, 0) + listing.rest.bytes + listing.small.bytes;
    const moreCount = listing.entries.length - Math.min(listing.entries.length, PALETTE.length) + listing.rest.count;
    const label = [moreCount > 0 ? t.moreEntries(moreCount) : null, listing.small.count > 0 ? t.smallFiles(listing.small.count) : null]
      .filter(Boolean)
      .join(" · ");
    if (restBytes > 0) top.push({ id: String(OTHER_ID), label, bytes: restBytes, color: OTHER_COLOR });
    return top.filter((s) => s.bytes > 0);
  }, [listing, t]);

  // Chosen entries without the ones inside another chosen folder.
  const effective = [...chosen.values()].filter(
    (c) => c.treeId === result?.treeId && !c.ancestors.some((a) => chosen.has(a)),
  );
  const chosenBytes = effective.reduce((s, c) => s + c.entry.bytes, 0);

  function toggle(entry: AnalyzeEntry, on: boolean) {
    setChosen((prev) => {
      const next = new Map(prev);
      if (on && listing) next.set(entry.id, { entry, ancestors: listing.trail.map((c) => c.id), treeId: listing.treeId });
      else next.delete(entry.id);
      return next;
    });
  }

  async function confirmTrash() {
    // The ids and the tree id sent together always come from the same analysis.
    const treeId = result?.treeId;
    if (treeId === undefined || treeId !== currentTree.current) return;
    const ids = effective.filter((c) => c.treeId === treeId).map((c) => c.entry.id);
    if (ids.length === 0) return;
    setTrashing(true);
    try {
      const r = await api.analyzeTrash(treeId, ids);
      setReport(r);
      setChosen(new Map());
      onTrashed();
      await load(treeId, listing?.node.id);
    } catch (e) {
      setMessage(String(e) === ANALYZE_STALE ? t.staleTree : `${t.errorPrefix} ${String(e)}`);
    } finally {
      setTrashing(false);
      setConfirmOpen(false);
    }
  }

  // Start: the two targets and the saved last analysis.
  if (phase === "start") {
    const home = targets.find((x) => x.id === "home");
    const other = targets.find((x) => x.id === "other");
    return (
      <Screen title={t.navSpace} subtitle={t.spaceIntro}>
        <div className="mx-auto flex max-w-3xl flex-col gap-5">
          {message && <p className="rounded-md bg-warn-soft p-3 text-[13px] text-warn">{message}</p>}
          <div className="grid gap-4 min-[760px]:grid-cols-2">
            <TargetCard
              icon={<Home />}
              title={t.targetHome}
              desc={home ? `${t.targetHomeDesc} (${home.name})` : t.targetHomeDesc}
              action={
                home?.available ? (
                  <Button onClick={() => start("home")}>
                    <Search aria-hidden />
                    {t.analyzeButton}
                  </Button>
                ) : (
                  <Button onClick={() => grantAndStart("home")}>{t.grantHome}</Button>
                )
              }
            />
            <TargetCard
              icon={<HardDrive />}
              title={other ? `${t.targetOther}: ${other.name}` : t.targetOther}
              desc={t.targetOtherDesc}
              action={
                <div className="flex flex-wrap gap-2">
                  {other?.available && (
                    <Button onClick={() => start("other")}>
                      <Search aria-hidden />
                      {t.analyzeButton}
                    </Button>
                  )}
                  <Button variant="secondary" onClick={() => grantAndStart("other")}>
                    <FolderOpen aria-hidden />
                    {t.pickFolder}
                  </Button>
                </div>
              }
            />
          </div>
          {summary && (
            <Panel className="flex flex-col gap-3 p-5">
              <div>
                <p className="text-[13.5px] font-semibold">
                  {t.lastAnalysis(t.ago(daysSince(summary.at)), summary.rootName, size(summary.totalBytes))}
                </p>
                <p className="text-xs text-ink-3">{t.lastAnalysisBody}</p>
              </div>
              <ul className="flex flex-col">
                {summary.entries.slice(0, 8).map((e, i) => (
                  <li key={`${e.name}-${i}`} className="grid grid-cols-[16px_minmax(0,1fr)_minmax(60px,160px)_72px] items-center gap-3 py-1.5 text-[13px]">
                    {e.kind === "dir" ? <Folder className="size-4 text-ink-3" aria-hidden /> : <File className="size-4 text-ink-3" aria-hidden />}
                    <span className="truncate">{e.name}</span>
                    <span className="h-1.5 overflow-hidden rounded-full bg-track">
                      <span
                        className="block h-full rounded-full"
                        style={{ width: `${Math.max(3, (e.bytes / (summary.entries[0]?.bytes || 1)) * 100)}%`, background: i < PALETTE.length ? PALETTE[i] : OTHER_COLOR }}
                      />
                    </span>
                    <span className="text-right font-semibold tabular-nums">{size(e.bytes)}</span>
                  </li>
                ))}
              </ul>
            </Panel>
          )}
        </div>
      </Screen>
    );
  }

  // Running: counters, pause and cancel.
  if (phase === "running") {
    return (
      <Screen title={t.navSpace} subtitle={paused ? t.paused : t.analyzing}>
        <div className="flex min-h-full flex-col items-center justify-center gap-5 py-6 text-center">
          <ScanRing fraction={paused ? 0.001 : null}>
            <span className="text-3xl font-bold tabular-nums">{size(progress?.bytes ?? 0)}</span>
            <span className="text-sm font-semibold text-ink-2">{t.analyzeCounts(progress?.files ?? 0)}</span>
          </ScanRing>
          <div className="flex max-w-md flex-col gap-1">
            {progress?.current && <p className="truncate font-mono text-xs text-ink-3">{progress.current}</p>}
            <p className="text-[13px] text-ink-3">{paused ? t.paused : t.analyzingBody}</p>
          </div>
          <div className="flex gap-2">
            <Button variant="secondary" onClick={togglePause}>
              {paused ? <Play aria-hidden /> : <Pause aria-hidden />}
              {paused ? t.resume : t.pause}
            </Button>
            <Button variant="danger" onClick={cancel}>
              {t.cancelScan}
            </Button>
          </div>
        </div>
      </Screen>
    );
  }

  // Done: breadcrumb, donut, ranked entries, detail card, trash.
  const total = listing?.node.bytes ?? 0;
  const pct = (b: number) => (total > 0 ? (b / total) * 100 < 1 && b > 0 ? "<1%" : `${Math.round((b / total) * 100)}%` : "0%");
  const hoveredSlice = slices.find((s) => s.id === String(hovered));
  const focus = listing?.entries.find((e) => e.id === focusId) ?? listing?.entries[0] ?? null;
  const topBytes = listing?.entries[0]?.bytes || 1;

  return (
    <Screen
      title={t.navSpace}
      subtitle={result ? t.analyzedMeta(result.rootName, result.files, (result.durationMs / 1000).toFixed(0)) : undefined}
      actions={
        <>
          <Button variant="ghost" onClick={() => setPhase("start")}>
            {t.otherFolder}
          </Button>
          {result && (
            <Button variant="secondary" onClick={() => start(result.target)}>
              <RotateCw aria-hidden />
              {t.analyzeAgain}
            </Button>
          )}
        </>
      }
      footer={
        <footer className="flex shrink-0 items-center gap-4 border-t bg-surface px-7 py-3.5">
          <div className="min-w-0 flex-1">
            <p className="text-sm font-bold tabular-nums">
              {effective.length > 0 ? t.spaceSelected(effective.length, size(chosenBytes)) : t.spaceSelectedNone}
            </p>
            <p className="truncate text-xs text-ink-3">{t.spaceFooterNote}</p>
          </div>
          <Button size="lg" onClick={() => setConfirmOpen(true)} disabled={effective.length === 0 || trashing}>
            <Trash2 aria-hidden />
            {t.reviewAndTrash}
          </Button>
        </footer>
      }
    >
      <div className="flex flex-col gap-4">
        {message && <p className="rounded-md bg-warn-soft p-3 text-[13px] text-warn">{message}</p>}
        {report && (
          <p className="rounded-lg bg-ok-soft p-3 text-[13px] text-ok">
            {t.trashResult(report.movedItems, size(report.freedBytes))}
            {report.rejected.length > 0 && ` ${t.trashRejected(report.rejected.length)}`}
            {report.failures.length > 0 && ` ${t.trashFailed(report.failures.length)}`}
          </p>
        )}
        {result && result.errors > 0 && <p className="text-[13px] text-ink-3">{t.unreadableCount(result.errors)}</p>}
        {listing?.folded && <p className="text-[13px] text-ink-3">{t.foldedNote}</p>}

        {listing && (
          <nav className="flex flex-wrap items-center gap-1 text-[13px]" aria-label={t.inThisFolder}>
            {listing.trail.map((c, i) => (
              <span key={c.id} className="flex items-center gap-1">
                {i > 0 && <ChevronRight className="size-3.5 text-ink-3" aria-hidden />}
                <button
                  onClick={() => result && load(result.treeId, c.id)}
                  className={cn("rounded px-1.5 py-0.5 hover:bg-surface-2", i === listing.trail.length - 1 ? "font-semibold" : "text-ink-2")}
                  aria-current={i === listing.trail.length - 1 ? "page" : undefined}
                >
                  {c.name}
                </button>
              </span>
            ))}
          </nav>
        )}

        {listing && (
          <div className="grid items-start gap-5 min-[1060px]:grid-cols-[290px_minmax(0,1fr)]">
            <div className="grid gap-5 min-[760px]:max-[1059px]:grid-cols-2">
              <Panel className="flex flex-col gap-4 p-5">
                <h2 className="text-[13px] font-semibold">{t.inThisFolder}</h2>
                <Donut
                  slices={slices}
                  hovered={hovered === null ? null : String(hovered)}
                  onHover={(id) => setHovered(id === null ? null : Number(id))}
                  onPick={(id) => Number(id) !== OTHER_ID && setFocusId(Number(id))}
                  label={t.spaceChartLabel}
                  center={
                    hoveredSlice
                      ? { top: hoveredSlice.label, big: size(hoveredSlice.bytes), sub: pct(hoveredSlice.bytes) }
                      : { top: listing.node.name, big: size(total), sub: t.files(listing.node.files) }
                  }
                />
              </Panel>
              {focus && result && (
                <EntryDetail
                  entry={focus}
                  pct={pct(focus.bytes)}
                  onOpen={focus.kind === "dir" && focus.hasChildren ? () => load(result.treeId, focus.id) : undefined}
                  onReveal={() => api.analyzeReveal(result.treeId, focus.id).catch((e) => setMessage(String(e) === ANALYZE_STALE ? t.staleTree : String(e)))}
                />
              )}
            </div>

            <Panel className="p-2">
              <ul className="flex flex-col">
                {listing.entries.map((e, i) => {
                  const color = i < PALETTE.length ? PALETTE[i] : OTHER_COLOR;
                  const isHover = hovered === e.id || (hovered === OTHER_ID && i >= PALETTE.length);
                  const canOpen = e.kind === "dir" && e.hasChildren && !e.unreadable;
                  return (
                    <li
                      key={e.id}
                      onMouseEnter={() => setHovered(i < PALETTE.length ? e.id : OTHER_ID)}
                      onMouseLeave={() => setHovered(null)}
                      className={cn(
                        "grid grid-cols-[18px_16px_minmax(0,1fr)_minmax(60px,140px)_76px] items-center gap-3 rounded-md px-3 py-2",
                        focus?.id === e.id ? "bg-accent-soft" : isHover && "bg-surface-2",
                      )}
                    >
                      <Checkbox
                        checked={chosen.has(e.id)}
                        disabled={e.protection !== null || trashing || listing.treeId !== result?.treeId}
                        onCheckedChange={(v) => toggle(e, v === true)}
                        aria-label={e.name}
                      />
                      {e.kind === "dir" ? <Folder className="size-4 text-ink-3" aria-hidden /> : <File className="size-4 text-ink-3" aria-hidden />}
                      <span className="flex min-w-0 items-center gap-2">
                        <button
                          onClick={() => setFocusId(e.id)}
                          onDoubleClick={() => canOpen && result && load(result.treeId, e.id)}
                          className="min-w-0 text-left"
                          title={e.name}
                        >
                          <span className="block truncate text-[13.5px] font-semibold">{e.name}</span>
                          <span className="block truncate text-xs text-ink-3">
                            {e.kind === "dir" ? t.files(e.files) : t.kindFile}
                            {e.newestModified !== null ? ` · ${t.lastChanged(t.ago(daysSince(e.newestModified)))}` : ""}
                          </span>
                        </button>
                        {e.unreadable ? <Tag>{t.tagUnreadable}</Tag> : e.protection && <Tag tone="warn">{t.tagProtected}</Tag>}
                        {canOpen && result && (
                          <button
                            onClick={() => load(result.treeId, e.id)}
                            className="ml-auto shrink-0 rounded p-1 text-ink-3 hover:bg-surface-2 hover:text-ink"
                            aria-label={`${t.openFolder} ${e.name}`}
                            title={t.openFolder}
                          >
                            <ChevronRight className="size-4" aria-hidden />
                          </button>
                        )}
                      </span>
                      <span className="h-1.5 overflow-hidden rounded-full bg-track">
                        <span className="block h-full rounded-full" style={{ width: `${Math.max(3, (e.bytes / topBytes) * 100)}%`, background: color }} />
                      </span>
                      <span className="text-right text-[13px] font-semibold tabular-nums">{size(e.bytes)}</span>
                    </li>
                  );
                })}
                {(listing.rest.count > 0 || listing.small.count > 0) && (
                  <li className="flex justify-between gap-3 px-3 py-2 text-xs text-ink-3">
                    <span>
                      {[listing.rest.count > 0 ? t.moreEntries(listing.rest.count) : null, listing.small.count > 0 ? t.smallFiles(listing.small.count) : null]
                        .filter(Boolean)
                        .join(" · ")}
                    </span>
                    <span className="tabular-nums">{size(listing.rest.bytes + listing.small.bytes)}</span>
                  </li>
                )}
                {listing.entries.length === 0 && listing.small.count === 0 && (
                  <li className="px-3 py-6 text-center text-[13px] text-ink-3">{t.emptyFilter}</li>
                )}
              </ul>
            </Panel>
          </div>
        )}
      </div>

      <Dialog open={confirmOpen} onOpenChange={(open) => !trashing && setConfirmOpen(open)}>
        <DialogContent>
          <DialogTitle>{t.trashTitle(effective.length, size(chosenBytes))}</DialogTitle>
          <DialogDescription className="flex items-start gap-2 rounded-md bg-warn-soft p-3 text-warn">
            <AlertTriangle className="mt-0.5 size-4 shrink-0" aria-hidden />
            <span>{t.trashWarn}</span>
          </DialogDescription>
          <ul className="max-h-72 divide-y overflow-y-auto rounded-lg border">
            {effective.map(({ entry }) => (
              <li key={entry.id} className="flex items-center justify-between gap-3 px-3 py-2">
                <span className="flex min-w-0 items-center gap-2">
                  {entry.kind === "dir" ? <Folder className="size-4 shrink-0 text-ink-3" aria-hidden /> : <File className="size-4 shrink-0 text-ink-3" aria-hidden />}
                  <span className="truncate font-medium">{entry.name}</span>
                </span>
                <span className="font-semibold tabular-nums">{size(entry.bytes)}</span>
              </li>
            ))}
          </ul>
          <DialogFooter>
            <Button variant="secondary" onClick={() => setConfirmOpen(false)} disabled={trashing}>
              {t.cancel}
            </Button>
            <Button onClick={confirmTrash} disabled={trashing}>
              <Trash2 aria-hidden />
              {trashing ? t.trashing : t.trashConfirm(size(chosenBytes))}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Screen>
  );
}

export function TargetCard(props: { icon: ReactNode; title: string; desc: string; action: ReactNode }) {
  return (
    <Panel className="flex flex-col gap-3 p-5">
      <span className="flex size-10 items-center justify-center rounded-lg bg-accent-soft text-accent-ink [&>svg]:size-5">{props.icon}</span>
      <div>
        <h2 className="text-[15px] font-bold">{props.title}</h2>
        <p className="text-[13px] leading-relaxed text-ink-3">{props.desc}</p>
      </div>
      <div className="mt-auto">{props.action}</div>
    </Panel>
  );
}

function EntryDetail(props: { entry: AnalyzeEntry; pct: string; onOpen?: () => void; onReveal: () => void }) {
  const { t, lang } = useI18n();
  const e = props.entry;
  return (
    <Panel className="flex flex-col gap-3 p-5">
      <div className="flex items-center gap-2">
        {e.kind === "dir" ? <Folder className="size-4 shrink-0 text-ink-3" aria-hidden /> : <File className="size-4 shrink-0 text-ink-3" aria-hidden />}
        <h2 className="min-w-0 flex-1 truncate text-sm font-bold" title={e.name}>
          {e.name}
        </h2>
      </div>
      <p className="flex items-baseline gap-2">
        <span className="text-2xl font-bold tabular-nums">{formatBytes(e.bytes, lang)}</span>
        <span className="text-xs text-ink-3">{t.ofTotal(props.pct)}</span>
      </p>
      <div className="flex flex-wrap gap-1.5">
        <Tag>{e.kind === "dir" ? t.kindFolder : t.kindFile}</Tag>
        {e.kind === "dir" && <Tag>{t.files(e.files)}</Tag>}
        {e.newestModified !== null && <Tag>{t.lastChanged(t.ago(daysSince(e.newestModified)))}</Tag>}
      </div>
      {e.protection && (
        <p className="rounded-md bg-surface-2 p-3 text-xs leading-relaxed text-ink-2">
          <span className="mb-0.5 block font-semibold text-ink">{t.tagProtected}</span>
          {protectionText(t, e.protection)}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        {props.onOpen && (
          <Button size="sm" variant="secondary" onClick={props.onOpen}>
            <FolderOpen aria-hidden />
            {t.openFolder}
          </Button>
        )}
        <Button size="sm" variant="ghost" onClick={props.onReveal}>
          {t.reveal}
        </Button>
      </div>
    </Panel>
  );
}
