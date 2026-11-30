// Overview (all groups) or one rule's groups: the start screen (scan type and locations, the saved
// last result), the scanning state with progress, and the result dashboard with a donut by group,
// a ranked list, a detail card and the review-and-confirm dialog. A saved result is view only.
import { useEffect, useMemo, useState } from "react";
import { AlertTriangle, ArrowLeft, CheckCircle2, Clock, Lock, RotateCw, Search, ShieldCheck, Trash2 } from "lucide-react";
import { cn } from "cn";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from "@/components/ui/dialog";
import { Segmented } from "@/components/ui/segmented";
import { Panel, Tag } from "@/components/ui/tag";
import { Donut, ScanRing, type Slice } from "@/components/Donut";
import { Screen } from "@/components/Screen";
import { useI18n, type Strings } from "@/i18n";
import { api, formatBytes, type Breakdown, type Group, type Rule, type ScanMode } from "@/lib/api";
import type { Scanner } from "@/lib/scanner";

const PALETTE = ["--chart-1", "--chart-2", "--chart-3", "--chart-4", "--chart-5", "--chart-6"].map((v) => `var(${v})`);
const OTHER_COLOR = "var(--chart-other)";
const OTHER_ID = "__other";

type Filter = "all" | "safe" | "review";

/** A group as shown: from the live scan, or from the saved summary (no path, nothing selectable). */
type Row = Pick<
  Group,
  "id" | "ruleId" | "child" | "tier" | "bytes" | "files" | "preselected" | "keptRecent" | "newestModified"
> & {
  path: string | null;
  /** null: unknown (a saved result does not record running apps). */
  ownerRunning: boolean | null;
};

interface Props {
  scanner: Scanner;
  rules: Map<string, Rule>;
  /** Show only this rule's groups; null shows every group. */
  ruleFilter: string | null;
}

/** Local calendar days between a time and today (0 = today, 1 = yesterday). */
function daysSince(secs: number) {
  const then = new Date(secs * 1000);
  const now = new Date();
  const day = (d: Date) => Date.UTC(d.getFullYear(), d.getMonth(), d.getDate());
  return Math.max(0, Math.round((day(now) - day(then)) / 86_400_000));
}

function modeLabel(t: Strings, mode: ScanMode) {
  return mode === "quick" ? t.modeQuick : mode === "full" ? t.modeFull : t.modeCustom;
}

export function CleanScreen({ scanner, rules, ruleFilter }: Props) {
  const { t, lang } = useI18n();
  const { scan, phase, selected } = scanner;
  const [filter, setFilter] = useState<Filter>("all");
  const [hovered, setHovered] = useState<string | null>(null);
  const [focusId, setFocusId] = useState<string | null>(null);
  const [reviewOpen, setReviewOpen] = useState(false);
  // The start screen shown over a result, to pick another scan type.
  const [choosing, setChoosing] = useState(false);
  const size = (b: number) => formatBytes(b, lang);
  const locale = lang === "vi" ? "vi-VN" : "en-US";

  const saved = !scan && scanner.viewSaved ? scanner.lastSummary : null;
  const readOnly = saved !== null;
  const covered = scan ? scanner.scannedRules : new Set(saved?.ruleIds ?? []);

  const label = (g: Pick<Row, "child" | "ruleId">) =>
    g.child ? (scanner.names[g.child] ?? g.child) : (rules.get(g.ruleId)?.title[lang] ?? g.ruleId);
  const title = ruleFilter ? (rules.get(ruleFilter)?.title[lang] ?? ruleFilter) : t.navOverview;

  // Groups in this view, largest first, each with its chart color (top six get a hue).
  const ranked = useMemo(() => {
    const rows: Row[] = scan
      ? scan.groups
      : saved
        ? saved.groups.map((g) => ({ ...g, preselected: false, ownerRunning: null, keptRecent: 0, path: null }))
        : [];
    return rows
      .filter((g) => !ruleFilter || g.ruleId === ruleFilter)
      .sort((a, b) => b.bytes - a.bytes)
      .map((g, i) => ({ group: g, rank: i + 1, color: i < PALETTE.length ? PALETTE[i] : OTHER_COLOR }));
  }, [scan, saved, ruleFilter]);
  const viewBytes = ranked.reduce((s, r) => s + r.group.bytes, 0);
  // A saved result cannot tell safe from running, so it is shown unfiltered.
  const shownFilter: Filter = readOnly ? "all" : filter;
  const listed = ranked.filter(({ group: g }) =>
    shownFilter === "all"
      ? true
      : shownFilter === "safe"
        ? g.tier === "safe" && !g.ownerRunning
        : g.tier === "review" || !!g.ownerRunning,
  );
  // The saved summary keeps only the largest groups; its totals still cover the whole scan.
  const partial = saved !== null && saved.groups.length < saved.groupCount;
  const centerBytes = partial && !ruleFilter ? saved.totalBytes : viewBytes;
  const centerGroups = partial && !ruleFilter ? saved.groupCount : ranked.length;
  const chosen = (scan?.groups ?? []).filter((g) => selected.has(g.id));
  const chosenBytes = chosen.reduce((s, g) => s + g.bytes, 0);
  // The selection spans every view and filter; say so when some of it is not in the list shown.
  const listedIds = new Set(listed.map((r) => r.group.id));
  const chosenElsewhere = chosen.filter((g) => !listedIds.has(g.id)).length;

  const slices: Slice[] = useMemo(() => {
    const top = ranked
      .slice(0, PALETTE.length)
      .map((r) => ({ id: r.group.id, label: label(r.group), bytes: r.group.bytes, color: r.color }));
    const rest = ranked.slice(PALETTE.length);
    if (rest.length > 0)
      top.push({ id: OTHER_ID, label: t.otherGroups(rest.length), bytes: rest.reduce((s, r) => s + r.group.bytes, 0), color: OTHER_COLOR });
    return top.filter((s) => s.bytes > 0);
    // `label` reads names, rules and the language.
  }, [ranked, scanner.names, rules, lang, t]);

  const pct = (bytes: number) => {
    if (viewBytes === 0) return "0%";
    const p = (bytes / viewBytes) * 100;
    return p > 0 && p < 1 ? "<1%" : `${Math.round(p)}%`;
  };
  const hoveredSlice = slices.find((s) => s.id === hovered);
  const focus = ranked.find((r) => r.group.id === focusId) ?? ranked[0];

  function toggle(id: string, on: boolean) {
    scanner.setSelected((prev) => {
      const next = new Set(prev);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  }
  const selectable = readOnly ? [] : listed.filter(({ group: g }) => !g.ownerRunning).map(({ group: g }) => g.id);
  const allOn = selectable.length > 0 && selectable.every((id) => selected.has(id));
  function toggleAll() {
    scanner.setSelected((prev) => {
      const next = new Set(prev);
      for (const id of selectable) {
        if (allOn) next.delete(id);
        else next.add(id);
      }
      return next;
    });
  }

  async function confirmClean() {
    await scanner.runClean();
    setReviewOpen(false);
  }

  function startScan(scope?: Parameters<Scanner["runScan"]>[0]) {
    setChoosing(false);
    void scanner.runScan(scope);
  }

  const busy = phase !== "idle";

  // Scanning (not a quiet refresh after cleaning): a centered progress ring.
  if (phase === "scanning" && !scanner.refreshing) {
    const p = scanner.progress;
    const fraction = p && p.total > 0 ? p.done / p.total : null;
    const current = p ? (p.child ?? rules.get(p.ruleId)?.title[lang] ?? p.ruleId) : null;
    return (
      <Screen title={title} subtitle={t.scanning}>
        <div className="flex min-h-full flex-col items-center justify-center gap-5 py-6 text-center">
          <ScanRing fraction={fraction}>
            {fraction === null ? (
              <Search className="size-7 text-accent" aria-hidden />
            ) : (
              <span className="text-4xl font-bold tabular-nums">{Math.round(fraction * 100)}%</span>
            )}
            <span className="text-sm font-semibold">{p ? t.foundSoFar(size(p.bytesFound)) : t.scanning}</span>
          </ScanRing>
          <div className="flex max-w-md flex-col gap-1">
            {p && <p className="text-[13px] font-medium tabular-nums">{t.progressGroups(p.done, p.total)}</p>}
            {current && <p className="truncate font-mono text-xs text-ink-3">{current}</p>}
            <p className="text-[13px] text-ink-3">{t.scanningBody}</p>
          </div>
          <Button variant="danger" onClick={scanner.cancelScan}>
            {t.cancelScan}
          </Button>
        </div>
      </Screen>
    );
  }

  // Nothing to show yet, or the user is picking another scan type: the start screen.
  if ((!scan && !saved) || choosing) {
    return (
      <Screen title={title} subtitle={choosing ? t.scanKind : t.notScanned}>
        <StartPanel scanner={scanner} onScan={() => startScan()} onBack={choosing ? () => setChoosing(false) : undefined} />
      </Screen>
    );
  }

  const subtitle = saved
    ? t.savedMeta(new Date(saved.at * 1000).toLocaleString(locale, { dateStyle: "short", timeStyle: "short" }), saved.groupCount)
    : scan && scanner.scannedAt
      ? `${t.scannedMeta(
          scanner.scannedAt.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" }),
          (scan.durationMs / 1000).toFixed(1),
          scan.groups.length,
        )}${scanner.scanMode ? ` · ${modeLabel(t, scanner.scanMode)}` : ""}`
      : t.scanning;
  const unavailable = scan?.unavailableRules ?? saved?.unavailableRules ?? [];
  const ruleUnreadable = !!ruleFilter && unavailable.includes(ruleFilter);
  const ruleNotScanned = !!ruleFilter && !covered.has(ruleFilter);
  // "Tidy" only when the overview covered every rule and read them all.
  const machineTidy = !ruleFilter && unavailable.length === 0 && [...rules.keys()].every((id) => covered.has(id));
  const savedScope = saved ? { mode: saved.mode, ids: saved.ruleIds } : null;

  const footer = readOnly ? (
    <footer className="flex shrink-0 items-center gap-4 border-t bg-surface px-7 py-3.5">
      <Clock className="size-5 shrink-0 text-ink-3" aria-hidden />
      <p className="min-w-0 flex-1 text-[13px] text-ink-2">{t.savedNote}</p>
      <Button size="lg" onClick={() => startScan(savedScope ? { scope: savedScope } : undefined)} disabled={busy}>
        <RotateCw aria-hidden />
        {t.rescanToClean}
      </Button>
    </footer>
  ) : (
    <footer className="flex shrink-0 items-center gap-4 border-t bg-surface px-7 py-3.5">
      <ShieldCheck className="size-5 shrink-0 text-ok" aria-hidden />
      <div className="min-w-0 flex-1">
        <p className="text-sm font-bold tabular-nums">
          {chosen.length > 0 ? t.selectedSummary(size(chosenBytes), chosen.length) : t.selectedNone}
        </p>
        <p className="truncate text-xs text-ink-3">
          {chosenElsewhere > 0 ? `${t.selectedElsewhere(chosenElsewhere)} ` : ""}
          {t.footerNote}
        </p>
      </div>
      <Button size="lg" onClick={() => setReviewOpen(true)} disabled={busy || chosen.length === 0}>
        <Trash2 aria-hidden />
        {t.reviewAndTrash}
      </Button>
    </footer>
  );

  return (
    <Screen
      title={title}
      subtitle={phase === "scanning" ? t.scanning : subtitle}
      actions={
        <>
          <Button variant="ghost" onClick={() => setChoosing(true)} disabled={busy}>
            {t.otherMode}
          </Button>
          {!readOnly && (
            <Button
              variant="secondary"
              onClick={() => startScan(scanner.shownScope ? { scope: scanner.shownScope } : undefined)}
              disabled={busy}
            >
              <RotateCw aria-hidden />
              {t.rescan}
            </Button>
          )}
        </>
      }
      footer={ranked.length > 0 || readOnly ? footer : undefined}
    >
      <div className="flex flex-col gap-5">
        {scanner.result && !readOnly && (
          <p className="flex items-center gap-2 rounded-lg bg-ok-soft p-3 text-[13px] text-ok">
            <CheckCircle2 className="size-4 shrink-0" aria-hidden />
            <span>
              {t.result(size(scanner.result.freedBytes), scanner.result.removedFiles)}
              {scanner.result.rejected.length > 0 && ` ${t.resultSkipped(scanner.result.rejected.length)}`}
              {scanner.result.failures.length > 0 && ` ${t.resultFailed(scanner.result.failures.length)}`}
            </span>
          </p>
        )}
        {partial && <p className="text-[13px] text-ink-3">{t.savedPartial(saved.groups.length)}</p>}
        {unavailable.length > 0 && (
          <p className="text-[13px] text-ink-3">
            {t.unavailable(unavailable.map((id) => rules.get(id)?.title[lang] ?? id).join(", "))}
          </p>
        )}

        {ruleNotScanned ? (
          <Panel className="flex flex-col items-center gap-3 p-10 text-center">
            <p className="text-[13px] text-ink-3">{t.notScannedRule}</p>
            <Button
              variant="secondary"
              onClick={() => ruleFilter && startScan({ scope: { mode: "custom", ids: [ruleFilter] } })}
              disabled={busy}
            >
              <Search aria-hidden />
              {t.scanThisRule}
            </Button>
          </Panel>
        ) : ranked.length === 0 ? (
          // An unreadable rule shows only its warning; the machine-wide "tidy" message needs the
          // overview with every rule read.
          ruleUnreadable ? null : machineTidy ? (
            <Panel className="flex flex-col items-center gap-2 p-10 text-center">
              <CheckCircle2 className="size-8 text-ok" aria-hidden />
              <p className="font-bold">{t.cleanTitle}</p>
              <p className="text-[13px] text-ink-3">{t.cleanBody}</p>
            </Panel>
          ) : (
            <Panel className="p-10 text-center text-[13px] text-ink-3">{ruleFilter ? t.ruleEmpty : t.nothingFound}</Panel>
          )
        ) : (
          <div className="grid items-start gap-5 min-[1060px]:grid-cols-[290px_minmax(0,1fr)]">
            <div className="grid gap-5 min-[760px]:max-[1059px]:grid-cols-2">
              <Panel className="flex flex-col gap-4 p-5">
                <h2 className="text-[13px] font-semibold">{t.byApp}</h2>
                <Donut
                  slices={slices}
                  hovered={hovered}
                  onHover={setHovered}
                  onPick={(id) => id !== OTHER_ID && setFocusId(id)}
                  label={t.chartLabel}
                  center={
                    hoveredSlice
                      ? { top: hoveredSlice.label, big: size(hoveredSlice.bytes), sub: t.ofTotal(pct(hoveredSlice.bytes)) }
                      : { top: t.canFree, big: size(centerBytes), sub: t.groupsCount(centerGroups) }
                  }
                />
                <div className="grid grid-cols-2 gap-2">
                  <Stat label={t.statGroups} value={centerGroups.toLocaleString(locale)} />
                  <Stat label={t.statFiles} value={ranked.reduce((s, r) => s + r.group.files, 0).toLocaleString(locale)} />
                </div>
              </Panel>
              {focus && (
                <Detail
                  entry={focus}
                  pct={pct(focus.group.bytes)}
                  label={label(focus.group)}
                  rules={rules}
                  scanId={readOnly || phase === "scanning" ? null : (scan?.scanId ?? null)}
                />
              )}
            </div>

            <Panel className="p-2">
              <div className="flex flex-wrap items-center justify-between gap-3 px-3 pt-2 pb-3">
                <h2 className="text-[13px] font-semibold">{t.rankingTitle}</h2>
                <div className="flex items-center gap-2">
                  {!readOnly && (
                    <Segmented<Filter>
                      label={t.rankingTitle}
                      value={filter}
                      onChange={setFilter}
                      options={[
                        { value: "all", label: t.filterAll },
                        { value: "safe", label: t.filterSafe },
                        { value: "review", label: t.filterReview },
                      ]}
                    />
                  )}
                  {selectable.length > 0 && (
                    <Button variant="ghost" size="sm" onClick={toggleAll}>
                      {allOn ? t.selectNone : t.selectAll}
                    </Button>
                  )}
                </div>
              </div>
              {listed.length === 0 ? (
                <p className="px-3 py-6 text-center text-[13px] text-ink-3">{t.emptyFilter}</p>
              ) : (
                <ul className="flex flex-col">
                  {listed.map(({ group: g, rank, color }) => {
                    const isHover = hovered === g.id || (hovered === OTHER_ID && color === OTHER_COLOR);
                    return (
                      <li
                        key={g.id}
                        onMouseEnter={() => setHovered(rank <= PALETTE.length ? g.id : OTHER_ID)}
                        onMouseLeave={() => setHovered(null)}
                        className={cn(
                          "grid grid-cols-[18px_22px_minmax(0,1fr)_minmax(60px,140px)_72px] items-center gap-3 rounded-md px-3 py-2",
                          focus?.group.id === g.id ? "bg-accent-soft" : isHover && "bg-surface-2",
                        )}
                      >
                        {readOnly ? (
                          <span aria-hidden />
                        ) : (
                          <Checkbox
                            checked={selected.has(g.id)}
                            disabled={g.ownerRunning || busy}
                            onCheckedChange={(v) => toggle(g.id, v === true)}
                            aria-label={label(g)}
                          />
                        )}
                        <span className="text-center text-xs text-ink-3 tabular-nums">{rank}</span>
                        <button onClick={() => setFocusId(g.id)} className="flex min-w-0 items-center gap-2.5 text-left">
                          <span className="size-2.5 shrink-0 rounded-[3px]" style={{ background: color }} />
                          <span className="min-w-0 flex-1">
                            <span className="block truncate text-[13.5px] font-semibold">{label(g)}</span>
                            <span className="flex min-w-0 items-center gap-2">
                              <span className="truncate text-xs text-ink-3">
                                {g.child ? `${rules.get(g.ruleId)?.title[lang] ?? ""} · ` : ""}
                                {t.files(g.files)}
                              </span>
                              {g.ownerRunning && <Tag>{t.appRunning}</Tag>}
                              {!g.ownerRunning && g.tier === "review" && <Tag tone="warn">{t.tagReview}</Tag>}
                            </span>
                          </span>
                        </button>
                        <span className="h-1.5 overflow-hidden rounded-full bg-track">
                          <span
                            className="block h-full rounded-full"
                            style={{ width: `${Math.max(3, (g.bytes / (ranked[0]?.group.bytes || 1)) * 100)}%`, background: color }}
                          />
                        </span>
                        <span className="text-right text-[13px] font-semibold tabular-nums">{size(g.bytes)}</span>
                      </li>
                    );
                  })}
                </ul>
              )}
              <p className="flex items-center gap-1.5 border-t px-3 pt-3 pb-2 text-xs text-ink-3">
                <Lock className="size-3.5 shrink-0" aria-hidden /> {t.neverTouched}
              </p>
            </Panel>
          </div>
        )}
      </div>

      <Dialog open={reviewOpen} onOpenChange={(open) => phase !== "cleaning" && setReviewOpen(open)}>
        <DialogContent>
          <DialogTitle>{t.reviewTitle(size(chosenBytes), chosen.length)}</DialogTitle>
          <DialogDescription>{t.reviewBody}</DialogDescription>
          <ul className="max-h-72 divide-y overflow-y-auto rounded-lg border">
            {chosen.map((g) => (
              <li key={g.id} className="px-3 py-2">
                <div className="flex justify-between gap-3">
                  <span className="truncate font-medium">{label(g)}</span>
                  <span className="font-semibold tabular-nums">{size(g.bytes)}</span>
                </div>
                <p className="truncate font-mono text-[11px] text-ink-3" title={g.path}>
                  {g.path}
                </p>
              </li>
            ))}
          </ul>
          {chosen.some((g) => g.ownerRunning) && (
            <p className="flex items-center gap-2 rounded-md bg-warn-soft p-2.5 text-[13px] text-warn">
              <AlertTriangle className="size-4 shrink-0" aria-hidden /> {t.reviewRunning}
            </p>
          )}
          <p className="text-xs text-ink-3">{t.reviewRules}</p>
          <DialogFooter>
            <Button variant="secondary" onClick={() => setReviewOpen(false)} disabled={phase === "cleaning"}>
              {t.cancel}
            </Button>
            <Button onClick={confirmClean} disabled={phase !== "idle"}>
              <Trash2 aria-hidden />
              {phase === "cleaning" ? t.cleaning : t.moveToTrash(size(chosenBytes))}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Screen>
  );
}

/** Scan type, locations for "choose locations", the scan button and the saved last result. */
function StartPanel({ scanner, onScan, onBack }: { scanner: Scanner; onScan: () => void; onBack?: () => void }) {
  const { t, lang } = useI18n();
  const mode = scanner.mode;
  const canScan =
    mode !== "custom" || scanner.locations.some((l) => l.available && scanner.customIds.has(l.id));
  const last = scanner.lastSummary;
  const desc = mode === "quick" ? t.modeQuickDesc : mode === "full" ? t.modeFullDesc : t.modeCustomDesc;

  return (
    <div className="flex min-h-full flex-col items-center justify-center gap-6 py-4 text-center">
      {onBack && (
        <Button variant="ghost" size="sm" onClick={onBack} className="self-start">
          <ArrowLeft aria-hidden />
          {t.backToResults}
        </Button>
      )}
      <div className="relative flex size-[240px] items-center justify-center rounded-full border-[14px] border-track">
        <button
          onClick={onScan}
          disabled={!canScan}
          className="flex size-[164px] flex-col items-center justify-center gap-1 rounded-full bg-accent text-on-accent shadow-[0_0_0_10px_color-mix(in_oklab,var(--accent)_14%,transparent)] transition-colors hover:bg-accent-hover focus-visible:outline-2 focus-visible:outline-offset-4 disabled:opacity-50"
        >
          <Search className="size-7" aria-hidden />
          <span className="text-2xl font-bold">{t.scan}</span>
          <span className="text-xs font-semibold opacity-90">{modeLabel(t, mode)}</span>
        </button>
      </div>

      <div className="flex flex-col items-center gap-3">
        <Segmented<ScanMode>
          label={t.scanKind}
          value={mode}
          onChange={scanner.setMode}
          options={[
            { value: "quick", label: t.modeQuick },
            { value: "full", label: t.modeFull },
            { value: "custom", label: t.modeCustom },
          ]}
        />
        <p className="max-w-md text-[13px] leading-relaxed text-ink-3">{desc}</p>
      </div>

      {mode === "custom" && (
        <div className="flex w-full max-w-md flex-col gap-2 text-left">
          {scanner.locations.map((l) => (
            <label
              key={l.id}
              className={cn(
                "flex items-center gap-3 rounded-lg border bg-surface px-3.5 py-3",
                !l.available && "opacity-60",
              )}
            >
              <Checkbox
                checked={l.available && scanner.customIds.has(l.id)}
                disabled={!l.available}
                onCheckedChange={(v) => scanner.toggleCustom(l.id, v === true)}
              />
              <span className="min-w-0 flex-1">
                <span className="block text-[13.5px] font-semibold">{l.title[lang]}</span>
                <span className="block text-xs text-ink-3">{l.why[lang]}</span>
              </span>
              {!l.available && <Tag>{t.locationUnavailable}</Tag>}
            </label>
          ))}
          {!canScan && <p className="text-xs text-warn">{t.pickOneLocation}</p>}
        </div>
      )}

      {last && !onBack && (
        <Panel className="flex w-full max-w-xl items-center gap-4 p-4 text-left">
          <span className="flex size-10 shrink-0 items-center justify-center rounded-md bg-surface-2 text-ink-2">
            <Clock className="size-[18px]" aria-hidden />
          </span>
          <div className="min-w-0 flex-1">
            <p className="text-[13.5px] font-semibold">
              {t.lastScanTitle(t.ago(daysSince(last.at)), formatBytes(last.totalBytes, lang))}
            </p>
            <p className="text-xs text-ink-3">{t.lastScanBody}</p>
          </div>
          <Button variant="secondary" onClick={() => scanner.setViewSaved(true)}>
            {t.viewLast}
          </Button>
        </Panel>
      )}

      <p className="flex items-center gap-1.5 text-xs text-ink-3">
        <Lock className="size-3.5" aria-hidden /> {t.neverTouched}
      </p>
    </div>
  );
}

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div className="rounded-md bg-surface-2 p-2.5">
      <span className="block text-[11.5px] text-ink-3">{label}</span>
      <span className="text-[15px] font-bold tabular-nums">{value}</span>
    </div>
  );
}

function Detail(props: {
  entry: { group: Row; color: string };
  pct: string;
  label: string;
  rules: Map<string, Rule>;
  /** The live scan's id; null for a saved result, which has no breakdown. */
  scanId: number | null;
}) {
  const { t, lang } = useI18n();
  const g = props.entry.group;
  const rule = props.rules.get(g.ruleId);
  return (
    <Panel className="flex flex-col gap-3 p-5">
      <div className="flex items-center gap-2">
        <span className="size-2.5 shrink-0 rounded-[3px]" style={{ background: props.entry.color }} />
        <h2 className="min-w-0 flex-1 truncate text-sm font-bold">{props.label}</h2>
      </div>
      <p className="flex items-baseline gap-2">
        <span className="text-2xl font-bold tabular-nums">{formatBytes(g.bytes, lang)}</span>
        <span className="text-xs text-ink-3">{t.ofTotal(props.pct)}</span>
      </p>
      <div className="flex flex-wrap gap-1.5">
        {g.ownerRunning ? (
          <Tag>{t.appRunning}</Tag>
        ) : g.tier === "review" ? (
          <Tag tone="warn">{t.tagReview}</Tag>
        ) : g.ownerRunning === false ? (
          <Tag tone="ok">{t.tagSafe}</Tag>
        ) : null}
        <Tag>{t.files(g.files)}</Tag>
        {g.keptRecent > 0 && <Tag>{t.keptRecent(g.keptRecent)}</Tag>}
        {g.newestModified !== null && <Tag>{t.lastChanged(t.ago(daysSince(g.newestModified)))}</Tag>}
      </div>
      {props.scanId !== null && <BreakdownList groupId={g.id} scanId={props.scanId} color={props.entry.color} />}
      {rule && (
        <div className="rounded-md bg-surface-2 p-3 text-xs leading-relaxed text-ink-2">
          <span className="mb-0.5 block font-semibold text-ink">{t.whySafe}</span>
          {rule.why[lang]} {t.ruleAge(rule.min_age_hours)}.
        </div>
      )}
      {g.path && (
        <p className="truncate font-mono text-[11px] text-ink-3" title={g.path}>
          {g.path}
        </p>
      )}
    </Panel>
  );
}

/** The largest entries inside a group of the live scan (read-only, loaded on demand). */
function BreakdownList({ groupId, scanId, color }: { groupId: string; scanId: number; color: string }) {
  const { t, lang } = useI18n();
  const key = `${scanId}:${groupId}`;
  const [state, setState] = useState<{ key: string; data: Breakdown | null }>({ key: "", data: null });
  useEffect(() => {
    let live = true;
    api
      .groupBreakdown(groupId, 5)
      .then((data) => live && setState({ key, data }))
      .catch(() => live && setState({ key, data: null }));
    return () => {
      live = false;
    };
  }, [key]);

  if (state.key !== key) return <div className="h-24 animate-pulse rounded-md bg-surface-2" aria-hidden />;
  const data = state.data;
  if (!data) return null;
  const top = data.entries[0]?.bytes || 1;
  return (
    <div className="flex flex-col gap-1">
      <span className="text-xs font-semibold text-ink-2">{t.largestInside}</span>
      {data.entries.length === 0 ? (
        <p className="text-xs text-ink-3">{t.breakdownEmpty}</p>
      ) : (
        data.entries.map((e) => (
          <div key={e.name} className="grid grid-cols-[minmax(0,1fr)_auto] gap-x-3 gap-y-1 py-1 text-xs">
            <span className="truncate" title={e.name}>
              {e.name}
              {e.isDir ? "/" : ""}
            </span>
            <span className="text-right font-semibold tabular-nums">{formatBytes(e.bytes, lang)}</span>
            <span className="h-1 overflow-hidden rounded-full bg-track">
              <span className="block h-full rounded-full" style={{ width: `${Math.max(3, (e.bytes / top) * 100)}%`, background: color }} />
            </span>
            <span className="text-right text-[11px] text-ink-3">
              {e.newestModified !== null ? t.ago(daysSince(e.newestModified)) : ""}
            </span>
          </div>
        ))
      )}
      {data.rest.count > 0 && (
        <p className="text-[11px] text-ink-3">{t.breakdownRest(data.rest.count, formatBytes(data.rest.bytes, lang))}</p>
      )}
    </div>
  );
}
