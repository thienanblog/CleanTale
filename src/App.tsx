// App shell: sidebar navigation (features on top, settings at the bottom), the macOS folder-grant
// gate, and shared data (rules, history, the current scan).
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { Copy, FileText, History, LayoutGrid, Package, PieChart, Settings } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { cn } from "cn";
import { Logo } from "@/components/Logo";
import { TitleBarDragRegion } from "@/components/TitleBar";
import { isMac } from "@/lib/platform";
import { useI18n } from "@/i18n";
import { api, formatBytes, type AccessStatus, type HistoryEntry, type Rule } from "@/lib/api";
import { useScanner } from "@/lib/scanner";
import { AnalyzeScreen } from "@/screens/AnalyzeScreen";
import { CleanScreen } from "@/screens/CleanScreen";
import { DuplicatesScreen } from "@/screens/DuplicatesScreen";
import { HistoryScreen, Onboarding, SettingsScreen } from "@/screens/OtherScreens";

/** "overview", "space", "duplicates", "history", "settings", or "rule:<rule id>" for one rule's groups. */
type View = string;

export default function App() {
  const { t, lang } = useI18n();
  const [view, setView] = useState<View>("overview");
  const [access, setAccess] = useState<AccessStatus | null>(null);
  const [rules, setRules] = useState<Rule[]>([]);
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const ruleMap = useMemo(() => new Map(rules.map((r) => [r.id, r])), [rules]);

  const refreshAccess = () => api.accessStatus().then(setAccess).catch((e) => setError(String(e)));
  const refreshHistory = () => api.history().then(setHistory).catch((e) => setError(String(e)));
  const scanner = useScanner(rules, setError, refreshHistory);

  useEffect(() => {
    refreshAccess();
    refreshHistory();
    api.rules().then(setRules).catch((e) => setError(String(e)));
  }, []);

  // Locations become readable once the folder grant succeeds (onboarding or Settings).
  useEffect(() => {
    if (access?.ready) scanner.refreshLocations();
  }, [access?.ready]);

  // "Settings…" (⌘,) in the macOS app menu.
  useEffect(() => {
    const unlisten = listen("open-settings", () => setView("settings"));
    return () => {
      unlisten.then((off) => off()).catch(() => {});
    };
  }, []);

  // Space per rule for the sidebar counts: the live scan, or the saved one while it is on screen.
  const saved = !scanner.scan && scanner.viewSaved ? scanner.lastSummary : null;
  const bytesByRule = useMemo(() => {
    const m = new Map<string, number>();
    for (const g of scanner.scan?.groups ?? saved?.groups ?? []) m.set(g.ruleId, (m.get(g.ruleId) ?? 0) + g.bytes);
    return m;
  }, [scanner.scan, saved]);
  // A saved summary keeps only the largest groups, so its per-rule sums are shown only when complete.
  const savedComplete = saved !== null && saved.groups.length >= saved.groupCount;
  const countedRules = scanner.scan ? scanner.scannedRules : new Set(savedComplete ? saved.ruleIds : []);

  if (access === null) {
    return (
      <>
        <TitleBarDragRegion />
        {error && <p className={`p-6 text-sm text-danger ${isMac ? "pt-10" : ""}`}>{t.errorPrefix} {error}</p>}
      </>
    );
  }
  if (access.sandboxed && !access.ready)
    return (
      <>
        <TitleBarDragRegion />
        <Onboarding onGranted={refreshAccess} />
      </>
    );

  const ruleCount = (id: string) => (countedRules.has(id) ? formatBytes(bytesByRule.get(id) ?? 0, lang) : undefined);
  const disk = scanner.disk;
  const ruleView = view.startsWith("rule:") ? view.slice(5) : null;
  const isCleanView = view === "overview" || ruleView !== null;

  return (
    <div className="grid h-screen grid-cols-[248px_minmax(0,1fr)] bg-canvas">
      <TitleBarDragRegion />
      <nav className={cn("flex min-h-0 flex-col border-r bg-sidebar px-3 pb-3", isMac ? "pt-11" : "pt-4")}>
        {/* The macOS title bar shows no text, so the sidebar names the app. Windows already shows
            the name in its native title bar, so only the logo appears here. */}
        <div className="mb-2 flex items-center gap-2.5 px-2">
          <Logo className="size-7" />
          {isMac ? <p className="text-[15px] font-bold">{t.appName}</p> : <span className="sr-only">{t.appName}</span>}
        </div>

        <NavSection label={t.navSectionClean}>
          <NavItem icon={<LayoutGrid />} label={t.navOverview} active={view === "overview"} onClick={() => setView("overview")} />
          <NavItem icon={<PieChart />} label={t.navSpace} active={view === "space"} onClick={() => setView("space")} />
          <NavItem icon={<Copy />} label={t.navDuplicates} active={view === "duplicates"} onClick={() => setView("duplicates")} />
          {rules.map((r) => (
            <NavItem
              key={r.id}
              icon={r.root === "user-logs" ? <FileText /> : <Package />}
              label={(r.nav ?? r.title)[lang]}
              hint={r.title[lang]}
              count={ruleCount(r.id)}
              active={ruleView === r.id}
              onClick={() => setView(`rule:${r.id}`)}
            />
          ))}
        </NavSection>
        <NavSection label={t.navSectionActivity}>
          <NavItem icon={<History />} label={t.navHistory} active={view === "history"} onClick={() => setView("history")} />
        </NavSection>

        <div className="flex-1" />
        {disk && disk.totalBytes > 0 && (
          <div className="mx-0.5 mb-2.5 flex flex-col gap-2 rounded-lg bg-surface/70 p-3">
            <span className="text-xs font-semibold">{t.diskTitle}</span>
            <span className="h-1.5 overflow-hidden rounded-full bg-track">
              <span
                className="block h-full rounded-full bg-ink"
                style={{ width: `${Math.min(100, ((disk.totalBytes - disk.availableBytes) / disk.totalBytes) * 100)}%` }}
              />
            </span>
            <span className="text-[11.5px] text-ink-3">
              {t.diskFree(formatBytes(disk.availableBytes, lang), formatBytes(disk.totalBytes, lang))}
            </span>
          </div>
        )}
        <div className="border-t pt-2">
          <NavItem
            icon={<Settings />}
            label={t.navSettings}
            count={isMac ? "⌘," : undefined}
            active={view === "settings"}
            onClick={() => setView("settings")}
          />
        </div>
      </nav>

      <main className="flex min-h-0 min-w-0 flex-col">
        {error && (
          <p className={cn("mx-7 mb-0 rounded-md bg-danger-soft p-3 text-sm text-danger", isMac ? "mt-9" : "mt-4")}>
            {t.errorPrefix} {error}
          </p>
        )}
        {/* Kept mounted so the selection and hover state survive switching screens. */}
        <div className={isCleanView ? "min-h-0 flex-1" : "hidden"}>
          <CleanScreen scanner={scanner} rules={ruleMap} ruleFilter={ruleView} />
        </div>
        {/* Kept mounted so a running analysis and its result survive switching screens. */}
        <div className={view === "space" ? "min-h-0 flex-1" : "hidden"}>
          <AnalyzeScreen
            onTrashed={() => {
              refreshHistory();
              scanner.refreshDisk();
            }}
          />
        </div>
        {/* Kept mounted so a running search and its result survive switching screens. */}
        <div className={view === "duplicates" ? "min-h-0 flex-1" : "hidden"}>
          <DuplicatesScreen
            onTrashed={() => {
              refreshHistory();
              scanner.refreshDisk();
            }}
          />
        </div>
        {view === "history" && <HistoryScreen history={history} />}
        {view === "settings" && <SettingsScreen rules={rules} access={access} onAccessChanged={refreshAccess} />}
      </main>
    </div>
  );
}

function NavSection({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex flex-col gap-0.5">
      <p className="mx-2.5 mt-5 mb-1.5 text-[11px] font-semibold tracking-wider text-ink-3 uppercase">{label}</p>
      {children}
    </div>
  );
}

function NavItem(props: {
  icon: ReactNode;
  label: string;
  /** Full name shown on hover when the label is shortened or cut. */
  hint?: string;
  count?: string;
  active: boolean;
  onClick: () => void;
}) {
  return (
    <button
      onClick={props.onClick}
      title={props.hint}
      aria-current={props.active ? "page" : undefined}
      className={cn(
        "flex h-9 w-full items-center gap-2.5 rounded-md px-2.5 text-left text-[13.5px] transition-colors [&>svg]:size-4 [&>svg]:shrink-0",
        props.active
          ? "bg-surface font-semibold text-ink shadow-raised"
          : "text-ink-2 hover:bg-surface/60",
      )}
    >
      {props.icon}
      <span className="min-w-0 flex-1 truncate">{props.label}</span>
      {props.count && <span className="text-xs font-medium text-ink-3 tabular-nums">{props.count}</span>}
    </button>
  );
}
