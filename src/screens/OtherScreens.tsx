// History, Settings and the first-run folder grant.
import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { Button } from "@/components/ui/button";
import { useI18n, type Lang } from "@/i18n";
import { api, formatBytes, type AccessStatus, type HistoryEntry, type Rule } from "@/lib/api";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Logo } from "@/components/Logo";
import { useTheme, type Theme } from "@/theme";
import { Monitor, Moon, Sun } from "lucide-react";

export function HistoryScreen({ history }: { history: HistoryEntry[] }) {
  const { t, lang } = useI18n();
  return (
    <div className="flex flex-col gap-4">
      <h1 className="text-lg font-medium">{t.historyTitle}</h1>
      {history.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t.historyEmpty}</p>
      ) : (
        <ul className="divide-y rounded-lg border text-sm">
          {history.map((h, i) => (
            <li key={`${h.at}-${i}`} className="flex justify-between gap-3 px-3 py-2">
              <span>{new Date(h.at * 1000).toLocaleString(lang === "vi" ? "vi-VN" : "en-US")}</span>
              <span className="text-muted-foreground tabular-nums">
                {t.historyRow(formatBytes(h.freedBytes, lang), h.removedFiles)}
              </span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** Shows the macOS folder picker and reports the outcome in the chosen language. */
export function useGrant(onGranted: () => void) {
  const { t } = useI18n();
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function grant() {
    setBusy(true);
    setMessage(null);
    try {
      const outcome = await api.requestAccess(t.panelMessage, t.panelPrompt);
      if (outcome === "wrongFolder") setMessage(t.wrongFolder);
      if (outcome === "granted") {
        const status = await api.accessStatus();
        if (status.ready) onGranted();
        else setMessage(t.stillNoAccess);
      }
    } catch (e) {
      setMessage(`${t.errorPrefix} ${String(e)}`);
    } finally {
      setBusy(false);
    }
  }
  return { grant, message, busy };
}

export function Onboarding({ onGranted }: { onGranted: () => void }) {
  const { t } = useI18n();
  const { grant, message, busy } = useGrant(onGranted);
  return (
    <div className="flex h-screen flex-col items-center justify-center gap-4 p-8 text-center">
      <Logo className="size-20" />
      <div className="max-w-md space-y-2">
        <h1 className="text-lg font-medium">{t.onboardTitle}</h1>
        <p className="text-sm text-muted-foreground">{t.onboardBody}</p>
      </div>
      <Button size="lg" onClick={grant} disabled={busy}>
        {t.onboardButton}
      </Button>
      {message && <p className="text-sm text-destructive">{message}</p>}
    </div>
  );
}

export function SettingsScreen(props: { rules: Rule[]; access: AccessStatus | null; onAccessChanged: () => void }) {
  const { t, lang, setLang } = useI18n();
  const { theme, setTheme } = useTheme();
  const [version, setVersion] = useState("");
  const { grant, message, busy } = useGrant(props.onAccessChanged);
  useEffect(() => {
    getVersion().then(setVersion).catch(() => setVersion(""));
  }, []);

  const themes: { id: Theme; label: string; icon: React.ReactNode }[] = [
    { id: "system", label: t.themeSystem, icon: <Monitor className="size-3.5" aria-hidden /> },
    { id: "light", label: t.themeLight, icon: <Sun className="size-3.5" aria-hidden /> },
    { id: "dark", label: t.themeDark, icon: <Moon className="size-3.5" aria-hidden /> },
  ];

  return (
    <div className="flex flex-col gap-4">
      <h1 className="text-lg font-medium">{t.settingsTitle}</h1>
      <Tabs defaultValue="general">
        <TabsList>
          <TabsTrigger value="general">{t.tabGeneral}</TabsTrigger>
          <TabsTrigger value="access">{t.tabAccess}</TabsTrigger>
          <TabsTrigger value="rules">{t.tabRules}</TabsTrigger>
          <TabsTrigger value="about">{t.tabAbout}</TabsTrigger>
        </TabsList>

        <TabsContent value="general" className="flex flex-col gap-6">
          <section className="space-y-2">
            <h2 className="text-sm font-medium">{t.language}</h2>
            <div className="flex gap-2">
              {(["vi", "en"] as Lang[]).map((l) => (
                <Button key={l} variant={lang === l ? "default" : "outline"} size="sm" onClick={() => setLang(l)}>
                  {l === "vi" ? "Tiếng Việt" : "English"}
                </Button>
              ))}
            </div>
          </section>
          <section className="space-y-2">
            <h2 className="text-sm font-medium">{t.appearance}</h2>
            <div className="flex gap-2">
              {themes.map((item) => (
                <Button
                  key={item.id}
                  variant={theme === item.id ? "default" : "outline"}
                  size="sm"
                  onClick={() => setTheme(item.id)}
                >
                  {item.icon}
                  {item.label}
                </Button>
              ))}
            </div>
          </section>
        </TabsContent>

        <TabsContent value="access" className="space-y-2">
          {props.access?.sandboxed ? (
            <>
              <div className="flex items-center justify-between gap-3 rounded-lg border p-3 text-sm">
                <span>{props.access.ready ? t.accessReady : t.accessNeeded}</span>
                <Button size="sm" variant="outline" onClick={grant} disabled={busy}>
                  {props.access.ready ? t.regrant : t.grant}
                </Button>
              </div>
              {message && <p className="text-sm text-destructive">{message}</p>}
            </>
          ) : (
            <p className="text-sm text-muted-foreground">{t.accessNotNeeded}</p>
          )}
          <p className="text-xs text-muted-foreground">{t.neverTouched}</p>
        </TabsContent>

        <TabsContent value="rules">
          <ul className="divide-y rounded-lg border text-sm">
            {props.rules.map((r) => (
              <li key={r.id} className="px-3 py-2">
                <p>{r.title[lang]}</p>
                <p className="text-xs text-muted-foreground">
                  {r.why[lang]} {t.ruleAge(r.min_age_hours)}.
                </p>
              </li>
            ))}
          </ul>
        </TabsContent>

        <TabsContent value="about" className="flex flex-col items-start gap-3 text-sm">
          <div className="flex items-center gap-3">
            <Logo className="size-14" />
            <div>
              <p className="text-base font-medium">{t.appName}</p>
              <p className="text-muted-foreground">{t.tagline}</p>
              {version && <p className="text-xs text-muted-foreground">{t.version(version)}</p>}
            </div>
          </div>
          <p className="text-muted-foreground">{t.privacy}</p>
          <p className="text-muted-foreground">{t.updates}</p>
        </TabsContent>
      </Tabs>
    </div>
  );
}
