// Duplicate finder: pick the home folder or another granted folder (the same grants as Space
// analysis), search it read-only (with cancel), then review groups of identical files. A keep rule
// (oldest, newest, preferred folder) preselects the extra copies; the engine keeps at least one
// checked copy per group and refuses anything changed since the search.
import { useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Copy, File, FolderOpen, HardDrive, Home, RotateCw, Search, Star, Trash2 } from "lucide-react";
import { cn } from "cn";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from "@/components/ui/dialog";
import { Segmented } from "@/components/ui/segmented";
import { Panel, Tag } from "@/components/ui/tag";
import { ScanRing } from "@/components/Donut";
import { Screen } from "@/components/Screen";
import { useI18n } from "@/i18n";
import {
  DUPLICATES_CANCELLED,
  DUPLICATES_STALE,
  DUPLICATES_UNREADABLE,
  api,
  formatBytes,
  type AnalyzeTarget,
  type DuplicateFile,
  type DuplicateGroup,
  type DuplicatesProgress,
  type DuplicatesResult,
  type DuplicatesTrashReport,
  type DuplicatesView,
} from "@/lib/api";
import { TargetCard } from "@/screens/AnalyzeScreen";

type Phase = "start" | "running" | "done";
type KeepRule = "oldest" | "newest" | "folder";

const PAGE = 100;
const DIALOG_ROWS = 200;

function daysSince(secs: number) {
  const then = new Date(secs * 1000);
  const now = new Date();
  const day = (d: Date) => Date.UTC(d.getFullYear(), d.getMonth(), d.getDate());
  return Math.max(0, Math.round((day(now) - day(then)) / 86_400_000));
}

/** Folder of a file as shown: the searched folder's name, then the relative path. */
function folderLabel(view: DuplicatesView, folder: number) {
  const rel = view.folders[folder] ?? "";
  return rel ? `${view.rootName}/${rel}` : view.rootName;
}

/** The file is in the preferred folder or below it; for the searched folder itself, directly in it. */
function inFolder(view: DuplicatesView, file: DuplicateFile, preferred: string) {
  const rel = view.folders[file.folder] ?? "";
  return rel === preferred || (preferred !== "" && rel.startsWith(`${preferred}/`));
}

/** The oldest copy: earliest creation time (when known), then modification time, then path. */
function byOldest(view: DuplicatesView) {
  const created = (f: DuplicateFile) => (f.created > 0 ? f.created : f.modified);
  return (a: DuplicateFile, b: DuplicateFile) =>
    created(a) - created(b) ||
    a.modified - b.modified ||
    folderLabel(view, a.folder).localeCompare(folderLabel(view, b.folder)) ||
    a.name.localeCompare(b.name);
}

/** The copy the rule keeps in one group. */
function keeperOf(view: DuplicatesView, group: DuplicateGroup, rule: KeepRule, preferred: string | null): number {
  const oldest = byOldest(view);
  let pool = [...group.files];
  if (rule === "folder" && preferred !== null) {
    const there = pool.filter((f) => inFolder(view, f, preferred));
    if (there.length > 0) pool = there;
  }
  if (rule === "newest") pool.sort((a, b) => b.modified - a.modified || -oldest(a, b));
  else pool.sort(oldest);
  return pool[0].id;
}

/** Every copy but the kept one, per the rule. */
function preselect(view: DuplicatesView, rule: KeepRule, preferred: string | null) {
  const chosen = new Set<number>();
  for (const g of view.groups) {
    const keep = keeperOf(view, g, rule, preferred);
    for (const f of g.files) if (f.id !== keep) chosen.add(f.id);
  }
  return chosen;
}

export function DuplicatesScreen({ onTrashed }: { onTrashed: () => void }) {
  const { t, lang } = useI18n();
  const size = (b: number) => formatBytes(b, lang);

  const [phase, setPhase] = useState<Phase>("start");
  const [targets, setTargets] = useState<AnalyzeTarget[]>([]);
  const [progress, setProgress] = useState<DuplicatesProgress | null>(null);
  const [result, setResult] = useState<DuplicatesResult | null>(null);
  const [view, setView] = useState<DuplicatesView | null>(null);
  const [rule, setRule] = useState<KeepRule>("oldest");
  const [preferred, setPreferred] = useState<string | null>(null);
  // The chosen file ids, with the search they belong to: ids mean nothing in another search.
  const [chosen, setChosen] = useState<{ searchId: number; ids: Set<number> } | null>(null);
  const [shown, setShown] = useState(PAGE);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [trashing, setTrashing] = useState(false);
  const [report, setReport] = useState<DuplicatesTrashReport | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const runTicket = useRef(0);
  const currentSearch = useRef<number | null>(null);
  // The backend runs one search at a time; a new one waits for a cancelled one to settle.
  const inflight = useRef<Promise<unknown> | null>(null);
  const latestGeneration = useRef(0);
  const minGeneration = useRef(0);

  const refreshTargets = () => api.analyzeTargets().then(setTargets).catch(() => {});
  useEffect(() => {
    refreshTargets();
    let alive = true;
    let off: (() => void) | undefined;
    api
      .onDuplicatesProgress((p) => {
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

  function show(searchId: number, v: DuplicatesView, keep: KeepRule, folder: string | null) {
    setView(v);
    setChosen({ searchId, ids: preselect(v, keep, folder) });
  }

  async function start(target: AnalyzeTarget["id"]) {
    const mine = ++runTicket.current;
    setMessage(null);
    setReport(null);
    setProgress(null);
    setChosen(null);
    setView(null);
    setPreferred(null);
    setRule("oldest");
    setShown(PAGE);
    currentSearch.current = null;
    setPhase("running");
    try {
      while (inflight.current) await inflight.current.catch(() => {});
      if (mine !== runTicket.current) return;
      minGeneration.current = latestGeneration.current + 1;
      const request = api.duplicatesStart(target);
      inflight.current = request;
      const clear = () => {
        if (inflight.current === request) inflight.current = null;
      };
      request.then(clear, clear);
      const r = await request;
      if (mine !== runTicket.current) return;
      currentSearch.current = r.searchId;
      setResult(r);
      show(r.searchId, r, "oldest", null);
      setPhase("done");
    } catch (e) {
      if (mine !== runTicket.current) return;
      setPhase("start");
      if (String(e) === DUPLICATES_UNREADABLE) setMessage(t.dupUnreadable);
      else if (String(e) !== DUPLICATES_CANCELLED) setMessage(`${t.errorPrefix} ${String(e)}`);
    }
  }

  async function grantAndStart(target: AnalyzeTarget["id"]) {
    setMessage(null);
    try {
      const outcome = await api.analyzeGrant(
        target,
        target === "home" ? t.grantHomeMessage : t.grantOtherMessage,
        target === "home" ? t.panelPrompt : t.dupSearch,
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
    api.duplicatesCancel().catch(() => {});
    setPhase("start");
    setProgress(null);
  }

  function applyRule(next: KeepRule, folder: string | null) {
    setRule(next);
    setPreferred(folder);
    if (view && result) setChosen({ searchId: result.searchId, ids: preselect(view, next, folder) });
  }

  const ids = chosen && chosen.searchId === result?.searchId ? chosen.ids : new Set<number>();
  const fileById = useMemo(() => {
    const m = new Map<number, { file: DuplicateFile; group: DuplicateGroup }>();
    for (const g of view?.groups ?? []) for (const f of g.files) m.set(f.id, { file: f, group: g });
    return m;
  }, [view]);
  const selected = [...ids].map((id) => fileById.get(id)).filter((x) => x !== undefined);
  const selectedBytes = selected.reduce((s, x) => s + x.group.size, 0);

  function toggle(group: DuplicateGroup, file: DuplicateFile, on: boolean) {
    if (!result) return;
    const next = new Set(ids);
    if (on) {
      // Never let a whole group be chosen: one copy always stays.
      const left = group.files.filter((f) => f.id !== file.id && !next.has(f.id)).length;
      if (left === 0) return;
      next.add(file.id);
    } else next.delete(file.id);
    setChosen({ searchId: result.searchId, ids: next });
  }

  async function confirmTrash() {
    const searchId = result?.searchId;
    if (searchId === undefined || searchId !== currentSearch.current) return;
    const fileIds = selected.map((x) => x.file.id);
    if (fileIds.length === 0) return;
    setTrashing(true);
    try {
      const r = await api.duplicatesTrash(searchId, fileIds);
      setReport(r);
      onTrashed();
      const v = await api.duplicatesView(searchId);
      if (searchId === currentSearch.current) show(searchId, v, rule, preferred);
    } catch (e) {
      if (String(e) === DUPLICATES_STALE) {
        setMessage(t.dupStale);
        setPhase("start");
      } else setMessage(`${t.errorPrefix} ${String(e)}`);
    } finally {
      setTrashing(false);
      setConfirmOpen(false);
    }
  }

  function reveal(fileId: number) {
    if (!result) return;
    api.duplicatesReveal(result.searchId, fileId).catch((e) => setMessage(String(e) === DUPLICATES_STALE ? t.dupStale : String(e)));
  }

  if (phase === "start") {
    const home = targets.find((x) => x.id === "home");
    const other = targets.find((x) => x.id === "other");
    return (
      <Screen title={t.navDuplicates} subtitle={t.dupIntro}>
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
                    {t.dupSearch}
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
                      {t.dupSearch}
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
          <p className="text-[13px] leading-relaxed text-ink-3">{t.dupSkips}</p>
        </div>
      </Screen>
    );
  }

  if (phase === "running") {
    const comparing = progress?.phase === "comparing";
    // Only the whole-file pass gets a determinate ring; the quick head-and-tail pass before it would
    // otherwise fill the ring and start it again.
    const fraction = comparing && progress.pass === 2 && progress.totalBytes > 0 ? Math.min(1, progress.doneBytes / progress.totalBytes) : null;
    return (
      <Screen title={t.navDuplicates} subtitle={t.dupSearching}>
        <div className="flex min-h-full flex-col items-center justify-center gap-5 py-6 text-center">
          <ScanRing fraction={fraction}>
            <span className="text-3xl font-bold tabular-nums">
              {fraction !== null ? `${Math.round(fraction * 100)}%` : (progress?.files ?? 0).toLocaleString(lang === "vi" ? "vi-VN" : "en-US")}
            </span>
            <span className="max-w-[180px] text-sm font-semibold text-ink-2">
              {comparing ? t.dupComparing : t.dupListing(progress?.files ?? 0)}
            </span>
          </ScanRing>
          <div className="flex max-w-md flex-col gap-1">
            {progress?.current && <p className="truncate font-mono text-xs text-ink-3">{progress.current}</p>}
            <p className="text-[13px] text-ink-3">{t.dupBody}</p>
          </div>
          <Button variant="danger" onClick={cancel}>
            {t.cancelScan}
          </Button>
        </div>
      </Screen>
    );
  }

  const groups = view?.groups ?? [];
  return (
    <Screen
      title={t.navDuplicates}
      subtitle={result ? t.dupMeta(result.rootName, result.scannedFiles, (result.durationMs / 1000).toFixed(0)) : undefined}
      actions={
        <>
          <Button variant="ghost" onClick={() => setPhase("start")}>
            {t.otherFolder}
          </Button>
          {result && (
            <Button variant="secondary" onClick={() => start(result.target)}>
              <RotateCw aria-hidden />
              {t.dupSearchAgain}
            </Button>
          )}
        </>
      }
      footer={
        groups.length > 0 && (
          <footer className="flex shrink-0 items-center gap-4 border-t bg-surface px-7 py-3.5">
            <div className="min-w-0 flex-1">
              <p className="text-sm font-bold tabular-nums">
                {selected.length > 0 ? t.dupSelected(selected.length, size(selectedBytes)) : t.dupSelectedNone}
              </p>
              <p className="truncate text-xs text-ink-3">{t.dupFooterNote}</p>
            </div>
            <Button size="lg" onClick={() => setConfirmOpen(true)} disabled={selected.length === 0 || trashing || !view?.canTrash}>
              <Trash2 aria-hidden />
              {t.reviewAndTrash}
            </Button>
          </footer>
        )
      }
    >
      <div className="flex flex-col gap-4">
        {message && <p className="rounded-md bg-warn-soft p-3 text-[13px] text-warn">{message}</p>}
        {report && (
          <p className="rounded-lg bg-ok-soft p-3 text-[13px] text-ok">
            {t.dupTrashResult(report.movedFiles, size(report.freedBytes))}
            {report.rejected.length > 0 && ` ${t.dupTrashRejected(report.rejected.length)}`}
            {report.failures.length > 0 && ` ${t.trashFailed(report.failures.length)}`}
          </p>
        )}
        {view?.rootProtected && <p className="rounded-md bg-warn-soft p-3 text-[13px] text-warn">{t.dupRootProtected}</p>}
        {view && view.cloudFiles > 0 && <p className="text-[13px] text-ink-3">{t.dupCloud(view.cloudFiles)}</p>}
        {view && view.errors > 0 && <p className="text-[13px] text-ink-3">{t.dupErrors(view.errors)}</p>}
        {view && !view.canTrash && groups.length > 0 && <p className="rounded-md bg-warn-soft p-3 text-[13px] text-warn">{t.dupNoTrash}</p>}

        {view && groups.length === 0 && !view.rootProtected && (
          <Panel className="flex flex-col items-center gap-2 p-10 text-center">
            <Copy className="size-6 text-ink-3" aria-hidden />
            <p className="text-[14px] font-semibold">{t.dupNone}</p>
            <p className="max-w-md text-[13px] text-ink-3">{t.dupSkips}</p>
          </Panel>
        )}

        {view && groups.length > 0 && (
          <>
            <Panel className="flex flex-wrap items-center gap-x-5 gap-y-3 p-4">
              <div className="min-w-0 flex-1">
                <p className="text-[15px] font-bold">{t.dupSummary(view.groupCount, size(view.extraBytes))}</p>
                <p className="text-xs text-ink-3">
                  {rule === "folder" ? (preferred !== null ? t.keepFolderSet(folderLabel(view, view.folders.indexOf(preferred))) : t.keepFolderNone) : t.lastCopyHint}
                </p>
              </div>
              <div className="flex items-center gap-2">
                <span className="text-xs font-semibold text-ink-3">{t.keepLabel}</span>
                <Segmented
                  value={rule}
                  onChange={(v) => applyRule(v, preferred)}
                  label={t.keepLabel}
                  options={[
                    { value: "oldest", label: t.keepOldest },
                    { value: "newest", label: t.keepNewest },
                    { value: "folder", label: t.keepFolder },
                  ]}
                />
              </div>
            </Panel>

            <ul className="flex flex-col gap-3">
              {groups.slice(0, shown).map((g) => {
                const unchosen = g.files.filter((f) => !ids.has(f.id)).length;
                return (
                  <li key={g.id}>
                    <Panel className="p-2">
                      <p className="flex items-center justify-between gap-3 px-3 pt-1.5 pb-1 text-xs text-ink-3">
                        <span className="truncate font-semibold text-ink-2">{t.copies(g.files.length, size(g.size))}</span>
                        <span className="tabular-nums">{size(g.size * (g.files.length - 1))}</span>
                      </p>
                      <ul className="flex flex-col">
                        {g.files.map((f) => {
                          const on = ids.has(f.id);
                          const folder = folderLabel(view, f.folder);
                          const lastOne = !on && unchosen === 1;
                          return (
                            <li
                              key={f.id}
                              className={cn(
                                "group grid grid-cols-[18px_16px_minmax(0,1fr)_auto] items-center gap-3 rounded-md px-3 py-2 hover:bg-surface-2",
                                on && "bg-accent-soft/50",
                              )}
                            >
                              <Checkbox
                                checked={on}
                                disabled={trashing || lastOne}
                                onCheckedChange={(v) => toggle(g, f, v === true)}
                                aria-label={`${f.name} (${folder})`}
                                title={lastOne ? t.lastCopyHint : undefined}
                              />
                              <File className="size-4 text-ink-3" aria-hidden />
                              <span className="min-w-0">
                                <span className="flex items-center gap-2">
                                  <span className="truncate text-[13.5px] font-semibold" title={f.name}>
                                    {f.name}
                                  </span>
                                  {!on && <Tag tone="ok">{t.tagKeep}</Tag>}
                                </span>
                                <span className="block truncate text-xs text-ink-3" title={folder}>
                                  {folder}
                                  {f.modified > 0 ? ` · ${t.modifiedAgo(t.ago(daysSince(f.modified)))}` : ""}
                                </span>
                              </span>
                              <span className="flex items-center gap-1 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100">
                                <Button size="sm" variant="ghost" onClick={() => applyRule("folder", view.folders[f.folder] ?? "")} title={t.preferFolder}>
                                  <Star aria-hidden />
                                  <span className="max-[900px]:sr-only">{t.preferFolder}</span>
                                </Button>
                                <Button size="sm" variant="ghost" onClick={() => reveal(f.id)}>
                                  {t.reveal}
                                </Button>
                              </span>
                            </li>
                          );
                        })}
                      </ul>
                    </Panel>
                  </li>
                );
              })}
            </ul>
            {groups.length > shown && (
              <Button variant="secondary" className="self-center" onClick={() => setShown((n) => n + PAGE)}>
                {t.dupShowMore(Math.min(PAGE, groups.length - shown))}
              </Button>
            )}
            {view.hiddenGroups > 0 && <p className="text-center text-xs text-ink-3">{t.dupHidden(view.hiddenGroups)}</p>}
          </>
        )}
      </div>

      <Dialog open={confirmOpen} onOpenChange={(open) => !trashing && setConfirmOpen(open)}>
        <DialogContent>
          <DialogTitle>{t.dupTrashTitle(selected.length, size(selectedBytes))}</DialogTitle>
          <DialogDescription className="flex items-start gap-2 rounded-md bg-warn-soft p-3 text-warn">
            <AlertTriangle className="mt-0.5 size-4 shrink-0" aria-hidden />
            <span>{t.dupTrashWarn}</span>
          </DialogDescription>
          <ul className="max-h-72 divide-y overflow-y-auto rounded-lg border">
            {view &&
              selected.slice(0, DIALOG_ROWS).map(({ file, group }) => (
                <li key={file.id} className="flex items-center justify-between gap-3 px-3 py-2">
                  <span className="min-w-0">
                    <span className="block truncate font-medium">{file.name}</span>
                    <span className="block truncate text-xs text-ink-3">{folderLabel(view, file.folder)}</span>
                  </span>
                  <span className="font-semibold tabular-nums">{size(group.size)}</span>
                </li>
              ))}
            {selected.length > DIALOG_ROWS && (
              <li className="px-3 py-2 text-xs text-ink-3">{t.dupMoreInDialog(selected.length - DIALOG_ROWS)}</li>
            )}
          </ul>
          <DialogFooter>
            <Button variant="secondary" onClick={() => setConfirmOpen(false)} disabled={trashing}>
              {t.cancel}
            </Button>
            <Button onClick={confirmTrash} disabled={trashing}>
              <Trash2 aria-hidden />
              {trashing ? t.trashing : t.trashConfirm(size(selectedBytes))}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Screen>
  );
}
