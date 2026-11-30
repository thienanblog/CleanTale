// App shell: sidebar navigation, the macOS folder-grant gate, and shared data (rules, history).
import { useEffect, useMemo, useState } from "react";
import { History, Settings, Sparkles } from "lucide-react";
import { useI18n } from "@/i18n";
import { api, type AccessStatus, type HistoryEntry, type Rule } from "@/lib/api";
import { CleanScreen } from "@/screens/CleanScreen";
import { HistoryScreen, Onboarding, SettingsScreen } from "@/screens/OtherScreens";

type Screen = "clean" | "history" | "settings";

export default function App() {
  const { t } = useI18n();
  const [screen, setScreen] = useState<Screen>("clean");
  const [access, setAccess] = useState<AccessStatus | null>(null);
  const [rules, setRules] = useState<Rule[]>([]);
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const ruleMap = useMemo(() => new Map(rules.map((r) => [r.id, r])), [rules]);

  const refreshAccess = () => api.accessStatus().then(setAccess).catch((e) => setError(String(e)));
  const refreshHistory = () => api.history().then(setHistory).catch((e) => setError(String(e)));

  useEffect(() => {
    refreshAccess();
    refreshHistory();
    api.rules().then(setRules).catch((e) => setError(String(e)));
  }, []);

  if (access === null) {
    return error ? <p className="p-6 text-sm text-destructive">{t.errorPrefix} {error}</p> : null;
  }
  if (access.sandboxed && !access.ready) return <Onboarding onGranted={refreshAccess} />;

  const nav: { id: Screen; label: string; icon: React.ReactNode }[] = [
    { id: "clean", label: t.navClean, icon: <Sparkles className="size-4" aria-hidden /> },
    { id: "history", label: t.navHistory, icon: <History className="size-4" aria-hidden /> },
    { id: "settings", label: t.navSettings, icon: <Settings className="size-4" aria-hidden /> },
  ];

  return (
    <div className="grid h-screen grid-cols-[180px_minmax(0,1fr)]">
      <nav className="flex flex-col gap-1 border-r bg-muted/40 p-3">
        <p className="mb-3 px-2 font-medium">{t.appName}</p>
        {nav.map((item) => (
          <button
            key={item.id}
            onClick={() => setScreen(item.id)}
            aria-current={screen === item.id ? "page" : undefined}
            className={`flex items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm ${
              screen === item.id ? "bg-accent font-medium" : "text-muted-foreground hover:bg-accent/60"
            }`}
          >
            {item.icon}
            {item.label}
          </button>
        ))}
      </nav>
      <main className="overflow-y-auto p-6">
        {error && (
          <p className="mb-4 rounded-md bg-destructive/10 p-3 text-sm text-destructive">
            {t.errorPrefix} {error}
          </p>
        )}
        {/* Kept mounted so the scan survives switching screens. */}
        <div className={screen === "clean" ? "h-full" : "hidden"}>
          <CleanScreen rules={ruleMap} onHistoryChanged={refreshHistory} onError={setError} />
        </div>
        {screen === "history" && <HistoryScreen history={history} />}
        {screen === "settings" && <SettingsScreen rules={rules} access={access} onAccessChanged={refreshAccess} />}
      </main>
    </div>
  );
}
