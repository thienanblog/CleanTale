// Scan results split into "safe" and "review", plus the review-and-confirm dialog.
import { useMemo, useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { useI18n } from "@/i18n";
import { api, formatBytes, type CleanReport, type Group, type Rule, type ScanReport } from "@/lib/api";
import { AlertTriangle, Eye, Lock, ShieldCheck, Sparkles } from "lucide-react";

interface Props {
  rules: Map<string, Rule>;
  onHistoryChanged: () => void;
  onError: (message: string | null) => void;
}

export function CleanScreen({ rules, onHistoryChanged, onError }: Props) {
  const { t, lang } = useI18n();
  const [scan, setScan] = useState<ScanReport | null>(null);
  const [names, setNames] = useState<Record<string, string>>({});
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState<"scan" | "clean" | null>(null);
  const [reviewOpen, setReviewOpen] = useState(false);
  const [result, setResult] = useState<CleanReport | null>(null);
  const size = (b: number) => formatBytes(b, lang);

  async function runScan(keepResult = false) {
    setBusy("scan");
    if (!keepResult) {
      setResult(null);
      onError(null);
    }
    try {
      const report = await api.scan();
      setScan(report);
      setSelected(new Set(report.groups.filter((g) => g.preselected).map((g) => g.id)));
      const folderNames = report.groups.map((g) => g.child).filter((c): c is string => !!c);
      api.appNames(folderNames).then(setNames).catch(() => setNames({}));
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(null);
    }
  }

  async function runClean() {
    setBusy("clean");
    onError(null);
    try {
      setResult(await api.clean([...selected]));
      onHistoryChanged();
    } catch (e) {
      onError(String(e));
    } finally {
      setReviewOpen(false);
      setBusy(null);
    }
    // The backend forgets a scan once it is used; scan again so the list matches the disk.
    await runScan(true);
  }

  const label = (g: Group) => (g.child ? (names[g.child] ?? g.child) : (rules.get(g.ruleId)?.title[lang] ?? g.ruleId));
  const groups = scan?.groups ?? [];
  const safe = groups.filter((g) => g.preselected);
  const review = groups.filter((g) => !g.preselected);
  const chosen = useMemo(() => (scan?.groups ?? []).filter((g) => selected.has(g.id)), [scan, selected]);
  const chosenBytes = chosen.reduce((s, g) => s + g.bytes, 0);

  function toggleAll(ids: string[], on: boolean) {
    setSelected((prev) => {
      const next = new Set(prev);
      for (const id of ids) {
        if (on) next.add(id);
        else next.delete(id);
      }
      return next;
    });
  }

  function toggle(id: string, on: boolean) {
    setSelected((prev) => {
      const next = new Set(prev);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  if (!scan) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-4 text-center">
        <Sparkles className="size-10 text-muted-foreground" aria-hidden />
        <div className="max-w-sm space-y-1">
          <h1 className="text-lg font-medium">{t.emptyTitle}</h1>
          <p className="text-sm text-muted-foreground">{t.emptyBody}</p>
        </div>
        <Button size="lg" onClick={() => runScan()} disabled={busy !== null}>
          {busy === "scan" ? t.scanning : t.scan}
        </Button>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-5">
      <header className="flex items-start justify-between gap-4">
        <div>
          <p className="text-sm text-muted-foreground">{t.reclaimable}</p>
          <p className="text-3xl font-medium tabular-nums">{size(scan.totalBytes)}</p>
          <p className="text-xs text-muted-foreground">
            {t.scanMeta(scan.groups.length, (scan.durationMs / 1000).toFixed(1))}
          </p>
        </div>
        <div className="flex gap-2">
          <Button variant="outline" onClick={() => runScan()} disabled={busy !== null}>
            {busy === "scan" ? t.scanning : t.rescan}
          </Button>
          <Button onClick={() => setReviewOpen(true)} disabled={busy !== null || chosen.length === 0}>
            {t.reviewAndClean(size(chosenBytes))}
          </Button>
        </div>
      </header>

      {result && (
        <p className="rounded-md bg-muted p-3 text-sm">
          {t.result(size(result.freedBytes), result.removedFiles)}
          {result.rejected.length > 0 && ` ${t.resultSkipped(result.rejected.length)}`}
          {result.failures.length > 0 && ` ${t.resultFailed(result.failures.length)}`}
        </p>
      )}

      {scan.unavailableRules.length > 0 && (
        <p className="text-sm text-muted-foreground">
          {t.unavailable(scan.unavailableRules.map((id) => rules.get(id)?.title[lang] ?? id).join(", "))}
        </p>
      )}

      {groups.length === 0 ? (
        <div className="rounded-lg border p-6 text-center">
          <p className="font-medium">{t.cleanTitle}</p>
          <p className="text-sm text-muted-foreground">{t.cleanBody}</p>
        </div>
      ) : (
        <>
          <GroupList
            title={t.tierSafe}
            icon={<ShieldCheck className="size-4" aria-hidden />}
            tone="text-emerald-700 dark:text-emerald-400"
            groups={safe}
            selected={selected}
            onToggle={toggle}
            onToggleAll={toggleAll}
            label={label}
            rules={rules}
          />
          <GroupList
            title={t.tierReview}
            icon={<Eye className="size-4" aria-hidden />}
            tone="text-amber-700 dark:text-amber-400"
            groups={review}
            selected={selected}
            onToggle={toggle}
            onToggleAll={toggleAll}
            label={label}
            rules={rules}
          />
        </>
      )}

      <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
        <Lock className="size-3.5" aria-hidden /> {t.neverTouched}
      </p>

      <Dialog open={reviewOpen} onOpenChange={(open) => busy !== "clean" && setReviewOpen(open)}>
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>{t.reviewTitle(size(chosenBytes), chosen.length)}</DialogTitle>
            <DialogDescription>{t.reviewBody}</DialogDescription>
          </DialogHeader>
          <ul className="max-h-72 divide-y overflow-y-auto rounded-md border text-sm">
            {chosen.map((g) => (
              <li key={g.id} className="px-3 py-2">
                <div className="flex justify-between gap-3">
                  <span className="truncate">{label(g)}</span>
                  <span className="tabular-nums">{size(g.bytes)}</span>
                </div>
                <p className="truncate font-mono text-[11px] text-muted-foreground" title={g.path}>
                  {g.path}
                </p>
              </li>
            ))}
          </ul>
          {chosen.some((g) => g.ownerRunning) && (
            <p className="flex items-center gap-2 rounded-md bg-amber-500/10 p-2 text-sm text-amber-800 dark:text-amber-300">
              <AlertTriangle className="size-4" aria-hidden /> {t.reviewRunning}
            </p>
          )}
          <p className="text-xs text-muted-foreground">{t.reviewRules}</p>
          <DialogFooter>
            <Button variant="outline" onClick={() => setReviewOpen(false)} disabled={busy === "clean"}>
              {t.cancel}
            </Button>
            <Button onClick={runClean} disabled={busy === "clean"}>
              {busy === "clean" ? t.cleaning : t.moveToTrash(size(chosenBytes))}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}

function GroupList(props: {
  title: string;
  icon: React.ReactNode;
  tone: string;
  groups: Group[];
  selected: Set<string>;
  onToggle: (id: string, on: boolean) => void;
  onToggleAll: (ids: string[], on: boolean) => void;
  label: (g: Group) => string;
  rules: Map<string, Rule>;
}) {
  const { t, lang } = useI18n();
  if (props.groups.length === 0) return null;
  const selectable = props.groups.filter((g) => !g.ownerRunning).map((g) => g.id);
  const allOn = selectable.length > 0 && selectable.every((id) => props.selected.has(id));
  return (
    <section>
      <div className="mb-2 flex items-center justify-between">
        <h2 className={`flex items-center gap-1.5 text-sm font-medium ${props.tone}`}>
          {props.icon} {props.title}
        </h2>
        {selectable.length > 0 && (
          <Button variant="ghost" size="sm" onClick={() => props.onToggleAll(selectable, !allOn)}>
            {allOn ? t.selectNone : t.selectAll}
          </Button>
        )}
      </div>
      <ul className="divide-y rounded-lg border">
        {props.groups.map((g) => {
          const why = g.child ? null : props.rules.get(g.ruleId)?.why[lang];
          return (
            <li key={g.id} className="flex items-center gap-3 px-3 py-2">
              <Checkbox
                checked={props.selected.has(g.id)}
                disabled={g.ownerRunning}
                onCheckedChange={(v) => props.onToggle(g.id, v === true)}
                aria-label={props.label(g)}
              />
              <div className="min-w-0 flex-1">
                <p className="truncate text-sm">{props.label(g)}</p>
                <p className="truncate text-xs text-muted-foreground">
                  {why ? `${why} · ` : ""}
                  {t.files(g.files)}
                  {g.keptRecent > 0 && ` · ${t.keptRecent(g.keptRecent)}`}
                </p>
              </div>
              {g.ownerRunning && <Badge variant="outline">{t.appRunning}</Badge>}
              {!g.ownerRunning && g.tier === "review" && <Badge variant="secondary">{t.large}</Badge>}
              <span className="w-20 text-right text-sm tabular-nums">{formatBytes(g.bytes, lang)}</span>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
