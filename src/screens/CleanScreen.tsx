// Overview (all groups) or one rule's groups: scan hero, scanning state, and the result dashboard
// with a donut by group, a ranked list, a detail card and the review-and-confirm dialog.
import { useMemo, useState } from "react";
import { AlertTriangle, CheckCircle2, Lock, RotateCw, Search, ShieldCheck, Trash2 } from "lucide-react";
import { cn } from "cn";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from "@/components/ui/dialog";
import { Segmented } from "@/components/ui/segmented";
import { Panel, Tag } from "@/components/ui/tag";
import { Donut, ScanRing, type Slice } from "@/components/Donut";
import { Screen } from "@/components/Screen";
import { useI18n } from "@/i18n";
import { formatBytes, type Group, type Rule } from "@/lib/api";
import type { Scanner } from "@/lib/scanner";

const PALETTE = ["--chart-1", "--chart-2", "--chart-3", "--chart-4", "--chart-5", "--chart-6"].map((v) => `var(${v})`);
const OTHER_COLOR = "var(--chart-other)";
const OTHER_ID = "__other";

type Filter = "all" | "safe" | "review";

interface Props {
  scanner: Scanner;
  rules: Map<string, Rule>;
  /** Show only this rule's groups; null shows every group. */
  ruleFilter: string | null;
}

export function CleanScreen({ scanner, rules, ruleFilter }: Props) {
  const { t, lang } = useI18n();
  const { scan, phase, selected } = scanner;
  const [filter, setFilter] = useState<Filter>("all");
  const [hovered, setHovered] = useState<string | null>(null);
  const [focusId, setFocusId] = useState<string | null>(null);
  const [reviewOpen, setReviewOpen] = useState(false);
  const size = (b: number) => formatBytes(b, lang);

  const label = (g: Group) =>
    g.child ? (scanner.names[g.child] ?? g.child) : (rules.get(g.ruleId)?.title[lang] ?? g.ruleId);
  const title = ruleFilter ? (rules.get(ruleFilter)?.title[lang] ?? ruleFilter) : t.navOverview;

  // Groups in this view, largest first, each with its chart color (top six get a hue).
  const ranked = useMemo(() => {
    const groups = (scan?.groups ?? []).filter((g) => !ruleFilter || g.ruleId === ruleFilter);
    return [...groups]
      .sort((a, b) => b.bytes - a.bytes)
      .map((g, i) => ({ group: g, rank: i + 1, color: i < PALETTE.length ? PALETTE[i] : OTHER_COLOR }));
  }, [scan, ruleFilter]);
  const viewBytes = ranked.reduce((s, r) => s + r.group.bytes, 0);
  const listed = ranked.filter(({ group: g }) =>
    filter === "all" ? true : filter === "safe" ? g.preselected : !g.preselected,
  );
  const chosen = (scan?.groups ?? []).filter((g) => selected.has(g.id));
  const chosenBytes = chosen.reduce((s, g) => s + g.bytes, 0);
  // The selection spans every view and filter; say so when some of it is not in the list shown.
  const listedIds = new Set(listed.map((r) => r.group.id));
  const chosenElsewhere = chosen.filter((g) => !listedIds.has(g.id)).length;

  const slices: Slice[] = useMemo(() => {
    const top = ranked.slice(0, PALETTE.length).map((r) => ({ id: r.group.id, label: label(r.group), bytes: r.group.bytes, color: r.color }));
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
  const selectable = listed.filter(({ group: g }) => !g.ownerRunning).map(({ group: g }) => g.id);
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

  const busy = phase !== "idle";
  const subtitle =
    phase === "scanning"
      ? t.scanning
      : scan && scanner.scannedAt
        ? t.scannedMeta(
            scanner.scannedAt.toLocaleTimeString(lang === "vi" ? "vi-VN" : "en-US", { hour: "2-digit", minute: "2-digit" }),
            (scan.durationMs / 1000).toFixed(1),
            ranked.length,
          )
        : t.notScanned;

  // Scanning, or nothing scanned yet: a centered hero.
  if (!scan || (phase === "scanning" && !scanner.refreshing)) {
    return (
      <Screen title={title} subtitle={subtitle}>
        <div className="flex min-h-full flex-col items-center justify-center gap-6 py-6 text-center">
          {phase === "scanning" ? (
            <>
              <ScanRing>
                <Search className="size-7 text-accent" aria-hidden />
                <span className="text-lg font-bold">{t.scanning}</span>
              </ScanRing>
              <p className="max-w-sm text-[13px] text-ink-3">{t.scanningBody}</p>
              <Button variant="danger" onClick={scanner.cancelScan}>
                {t.cancelScan}
              </Button>
            </>
          ) : (
            <>
              <div className="relative flex size-[260px] items-center justify-center rounded-full border-[14px] border-track">
                <button
                  onClick={() => scanner.runScan()}
                  className="flex size-[176px] flex-col items-center justify-center gap-1 rounded-full bg-accent text-on-accent shadow-[0_0_0_10px_color-mix(in_oklab,var(--accent)_14%,transparent)] transition-colors hover:bg-accent-hover focus-visible:outline-2 focus-visible:outline-offset-4"
                >
                  <Search className="size-7" aria-hidden />
                  <span className="text-2xl font-bold">{t.scan}</span>
                </button>
              </div>
              <div className="max-w-md space-y-1.5">
                <h2 className="text-lg font-bold">{t.emptyTitle}</h2>
                <p className="text-[13px] leading-relaxed text-ink-3">{t.emptyBody}</p>
              </div>
              <p className="flex items-center gap-1.5 text-xs text-ink-3">
                <Lock className="size-3.5" aria-hidden /> {t.neverTouched}
              </p>
            </>
          )}
        </div>
      </Screen>
    );
  }

  // With nothing found: an unreadable rule shows only its warning, and the machine-wide "tidy"
  // message needs the overview with every rule read.
  const ruleUnreadable = !!ruleFilter && scan.unavailableRules.includes(ruleFilter);
  const machineTidy = !ruleFilter && scan.unavailableRules.length === 0;

  const footer = (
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
      subtitle={subtitle}
      actions={
        <Button variant="secondary" onClick={() => scanner.runScan()} disabled={busy}>
          <RotateCw aria-hidden />
          {t.rescan}
        </Button>
      }
      footer={ranked.length > 0 ? footer : undefined}
    >
      <div className="flex flex-col gap-5">
        {scanner.result && (
          <p className="flex items-center gap-2 rounded-lg bg-ok-soft p-3 text-[13px] text-ok">
            <CheckCircle2 className="size-4 shrink-0" aria-hidden />
            <span>
              {t.result(size(scanner.result.freedBytes), scanner.result.removedFiles)}
              {scanner.result.rejected.length > 0 && ` ${t.resultSkipped(scanner.result.rejected.length)}`}
              {scanner.result.failures.length > 0 && ` ${t.resultFailed(scanner.result.failures.length)}`}
            </span>
          </p>
        )}
        {scan.unavailableRules.length > 0 && (
          <p className="text-[13px] text-ink-3">
            {t.unavailable(scan.unavailableRules.map((id) => rules.get(id)?.title[lang] ?? id).join(", "))}
          </p>
        )}

        {ranked.length === 0 ? (
          ruleUnreadable ? null : machineTidy ? (
            <Panel className="flex flex-col items-center gap-2 p-10 text-center">
              <CheckCircle2 className="size-8 text-ok" aria-hidden />
              <p className="font-bold">{t.cleanTitle}</p>
              <p className="text-[13px] text-ink-3">{t.cleanBody}</p>
            </Panel>
          ) : (
            <Panel className="p-10 text-center text-[13px] text-ink-3">{t.ruleEmpty}</Panel>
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
                      : { top: t.canFree, big: size(viewBytes), sub: t.groupsCount(ranked.length) }
                  }
                />
                <div className="grid grid-cols-2 gap-2">
                  <Stat label={t.statGroups} value={String(ranked.length)} />
                  <Stat
                    label={t.statFiles}
                    value={ranked.reduce((s, r) => s + r.group.files, 0).toLocaleString(lang === "vi" ? "vi-VN" : "en-US")}
                  />
                </div>
              </Panel>
              {focus && <Detail entry={focus} pct={pct(focus.group.bytes)} label={label(focus.group)} rules={rules} />}
            </div>

            <Panel className="p-2">
              <div className="flex flex-wrap items-center justify-between gap-3 px-3 pt-2 pb-3">
                <h2 className="text-[13px] font-semibold">{t.rankingTitle}</h2>
                <div className="flex items-center gap-2">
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
                        <Checkbox
                          checked={selected.has(g.id)}
                          disabled={g.ownerRunning || busy}
                          onCheckedChange={(v) => toggle(g.id, v === true)}
                          aria-label={label(g)}
                        />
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

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div className="rounded-md bg-surface-2 p-2.5">
      <span className="block text-[11.5px] text-ink-3">{label}</span>
      <span className="text-[15px] font-bold tabular-nums">{value}</span>
    </div>
  );
}

function Detail(props: {
  entry: { group: Group; color: string };
  pct: string;
  label: string;
  rules: Map<string, Rule>;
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
        ) : (
          <Tag tone="ok">{t.tagSafe}</Tag>
        )}
        <Tag>{t.files(g.files)}</Tag>
        {g.keptRecent > 0 && <Tag>{t.keptRecent(g.keptRecent)}</Tag>}
      </div>
      {rule && (
        <div className="rounded-md bg-surface-2 p-3 text-xs leading-relaxed text-ink-2">
          <span className="mb-0.5 block font-semibold text-ink">{t.whySafe}</span>
          {rule.why[lang]} {t.ruleAge(rule.min_age_hours)}.
        </div>
      )}
      <p className="truncate font-mono text-[11px] text-ink-3" title={g.path}>
        {g.path}
      </p>
    </Panel>
  );
}
