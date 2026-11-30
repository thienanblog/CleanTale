// History, Settings and the first-run folder grant.
import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { Button } from "@/components/ui/button";
import { useI18n, type Lang } from "@/i18n";
import { api, formatBytes, type AccessStatus, type HistoryEntry, type Rule } from "@/lib/api";
import { FolderOpen } from "lucide-react";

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
      <FolderOpen className="size-10 text-muted-foreground" aria-hidden />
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
  const [version, setVersion] = useState("");
  const { grant, message, busy } = useGrant(props.onAccessChanged);
  useEffect(() => {
    getVersion().then(setVersion).catch(() => setVersion(""));
  }, []);

  return (
    <div className="flex flex-col gap-6">
      <h1 className="text-lg font-medium">{t.settingsTitle}</h1>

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

      {props.access?.sandboxed && (
        <section className="space-y-2">
          <h2 className="text-sm font-medium">{t.access}</h2>
          <div className="flex items-center justify-between gap-3 rounded-lg border p-3 text-sm">
            <span>{props.access.ready ? t.accessReady : t.accessNeeded}</span>
            <Button size="sm" variant="outline" onClick={grant} disabled={busy}>
              {props.access.ready ? t.regrant : t.grant}
            </Button>
          </div>
          {message && <p className="text-sm text-destructive">{message}</p>}
        </section>
      )}

      <section className="space-y-2">
        <h2 className="text-sm font-medium">{t.rulesTitle}</h2>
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
      </section>

      <section className="space-y-1 text-sm">
        <h2 className="font-medium">{t.about}</h2>
        {version && <p className="text-muted-foreground">{t.version(version)}</p>}
        <p className="text-muted-foreground">{t.privacy}</p>
        <p className="text-muted-foreground">{t.updates}</p>
      </section>
    </div>
  );
}
