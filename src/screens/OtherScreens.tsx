// History, Settings and the first-run folder grant.
import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { FolderOpen, Monitor, Moon, Sun, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Segmented } from "@/components/ui/segmented";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Panel } from "@/components/ui/tag";
import { Logo } from "@/components/Logo";
import { Screen } from "@/components/Screen";
import { useI18n, type LangPref } from "@/i18n";
import { api, formatBytes, type AccessStatus, type HistoryEntry, type Rule } from "@/lib/api";
import { useTheme, type Theme } from "@/theme";

export function HistoryScreen({ history }: { history: HistoryEntry[] }) {
  const { t, lang } = useI18n();
  const total = history.reduce((s, h) => s + h.freedBytes, 0);
  return (
    <Screen title={t.historyTitle} subtitle={history.length > 0 ? t.historyTotal(formatBytes(total, lang)) : undefined}>
      {history.length === 0 ? (
        <Panel className="p-10 text-center text-[13px] text-ink-3">{t.historyEmpty}</Panel>
      ) : (
        <Panel className="p-2">
          <ul className="flex flex-col">
            {history.map((h, i) => (
              <li key={`${h.at}-${i}`} className="flex items-center gap-3 rounded-md px-3 py-2.5 hover:bg-surface-2">
                <span className="flex size-8 shrink-0 items-center justify-center rounded-md bg-accent-soft text-accent-ink">
                  <Trash2 className="size-4" aria-hidden />
                </span>
                <span className="min-w-0 flex-1 text-[13.5px]">
                  {new Date(h.at * 1000).toLocaleString(lang === "vi" ? "vi-VN" : "en-US")}
                </span>
                <span className="text-[13px] text-ink-3 tabular-nums">
                  {t.historyRow(formatBytes(h.freedBytes, lang), h.removedFiles)}
                </span>
              </li>
            ))}
          </ul>
        </Panel>
      )}
    </Screen>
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
    <div className="flex h-screen flex-col items-center justify-center gap-6 bg-canvas p-8 text-center">
      <Logo className="size-20" />
      <div className="max-w-md space-y-2">
        <h1 className="text-xl font-bold">{t.onboardTitle}</h1>
        <p className="text-[13px] leading-relaxed text-ink-3">{t.onboardBody}</p>
      </div>
      <Button size="lg" onClick={grant} disabled={busy}>
        <FolderOpen aria-hidden />
        {t.onboardButton}
      </Button>
      {message && <p className="text-sm text-danger">{message}</p>}
    </div>
  );
}

export function SettingsScreen(props: { rules: Rule[]; access: AccessStatus | null; onAccessChanged: () => void }) {
  const { t, lang, pref, setPref } = useI18n();
  const { theme, setTheme } = useTheme();
  const [version, setVersion] = useState("");
  const { grant, message, busy } = useGrant(props.onAccessChanged);
  useEffect(() => {
    getVersion().then(setVersion).catch(() => setVersion(""));
  }, []);

  return (
    <Screen title={t.settingsTitle}>
      <Tabs defaultValue="general" className="max-w-2xl">
        <TabsList>
          <TabsTrigger value="general">{t.tabGeneral}</TabsTrigger>
          <TabsTrigger value="access">{t.tabAccess}</TabsTrigger>
          <TabsTrigger value="rules">{t.tabRules}</TabsTrigger>
          <TabsTrigger value="about">{t.tabAbout}</TabsTrigger>
        </TabsList>

        <TabsContent value="general">
          <Panel className="divide-y">
            <SettingRow label={t.language}>
              <Segmented<LangPref>
                label={t.language}
                value={pref}
                onChange={setPref}
                options={[
                  { value: "system", label: t.themeSystem, icon: <Monitor className="size-3.5" aria-hidden /> },
                  { value: "vi", label: "Tiếng Việt" },
                  { value: "en", label: "English" },
                ]}
              />
            </SettingRow>
            <SettingRow label={t.appearance}>
              <Segmented<Theme>
                label={t.appearance}
                value={theme}
                onChange={setTheme}
                options={[
                  { value: "system", label: t.themeSystem, icon: <Monitor className="size-3.5" aria-hidden /> },
                  { value: "light", label: t.themeLight, icon: <Sun className="size-3.5" aria-hidden /> },
                  { value: "dark", label: t.themeDark, icon: <Moon className="size-3.5" aria-hidden /> },
                ]}
              />
            </SettingRow>
          </Panel>
        </TabsContent>

        <TabsContent value="access" className="flex flex-col gap-3">
          {props.access?.sandboxed ? (
            <Panel>
              <SettingRow label={props.access.ready ? t.accessReady : t.accessNeeded}>
                <Button size="sm" variant="secondary" onClick={grant} disabled={busy}>
                  {props.access.ready ? t.regrant : t.grant}
                </Button>
              </SettingRow>
            </Panel>
          ) : (
            <p className="text-[13px] text-ink-3">{t.accessNotNeeded}</p>
          )}
          {message && <p className="text-sm text-danger">{message}</p>}
          <p className="text-xs text-ink-3">{t.neverTouched}</p>
        </TabsContent>

        <TabsContent value="rules">
          <Panel className="divide-y">
            {props.rules.map((r) => (
              <div key={r.id} className="px-4 py-3">
                <p className="text-[13.5px] font-semibold">{r.title[lang]}</p>
                <p className="text-xs leading-relaxed text-ink-3">
                  {r.why[lang]} {t.ruleAge(r.min_age_hours)}.
                </p>
              </div>
            ))}
          </Panel>
        </TabsContent>

        <TabsContent value="about">
          <Panel className="flex flex-col gap-4 p-5 text-[13px]">
            <div className="flex items-center gap-4">
              <Logo className="size-14" />
              <div>
                <p className="text-base font-bold">{t.appName}</p>
                <p className="text-ink-3">{t.tagline}</p>
                {version && <p className="text-xs text-ink-3">{t.version(version)}</p>}
              </div>
            </div>
            <p className="text-ink-2">{t.privacy}</p>
            <p className="text-ink-2">{t.updates}</p>
            <p className="text-xs text-ink-3">{t.fontLicense}</p>
          </Panel>
        </TabsContent>
      </Tabs>
    </Screen>
  );
}

function SettingRow({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
      <span className="text-[13.5px] font-medium">{label}</span>
      {children}
    </div>
  );
}
