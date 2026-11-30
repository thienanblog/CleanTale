// Minimal phase 1 UI: scan, review the groups, move the selected ones to the Trash, see the result.
// The full screens and i18n come in phase 2.
import { useEffect, useMemo, useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { api, formatBytes, type CleanReport, type Group, type HistoryEntry, type Rule, type ScanReport } from "@/lib/api";

function groupLabel(group: Group, rules: Map<string, Rule>): string {
  return group.child ?? rules.get(group.ruleId)?.title.vi ?? group.ruleId;
}

export default function App() {
  const [rules, setRules] = useState<Map<string, Rule>>(new Map());
  const [scan, setScan] = useState<ScanReport | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState<"scan" | "clean" | null>(null);
  const [result, setResult] = useState<CleanReport | null>(null);
  const [history, setHistory] = useState<HistoryEntry[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.rules().then((list) => setRules(new Map(list.map((r) => [r.id, r])))).catch((e) => setError(String(e)));
    api.history().then(setHistory).catch((e) => setError(String(e)));
  }, []);

  async function runScan() {
    setBusy("scan");
    setError(null);
    try {
      const report = await api.scan();
      setScan(report);
      setSelected(new Set(report.groups.filter((g) => g.preselected).map((g) => g.id)));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  }

  async function runClean() {
    if (!scan || selected.size === 0) return;
    setBusy("clean");
    setError(null);
    try {
      setResult(await api.clean([...selected], "trash"));
      setHistory(await api.history());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
    // The backend forgets a scan once it is used; scan again so the list matches the disk.
    await runScan();
  }

  const selectedBytes = useMemo(
    () => (scan?.groups ?? []).filter((g) => selected.has(g.id)).reduce((sum, g) => sum + g.bytes, 0),
    [scan, selected],
  );

  function toggle(id: string, on: boolean) {
    setSelected((prev) => {
      const next = new Set(prev);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  return (
    <main className="mx-auto flex max-w-3xl flex-col gap-6 p-6">
      <header className="flex items-start justify-between gap-4">
        <div>
          <p className="text-sm text-muted-foreground">Có thể giải phóng</p>
          <p className="text-3xl font-medium">{scan ? formatBytes(scan.totalBytes) : "—"}</p>
          {scan && (
            <p className="text-xs text-muted-foreground">
              {scan.groups.length} nhóm · quét trong {(scan.durationMs / 1000).toFixed(1)} giây
            </p>
          )}
        </div>
        <div className="flex gap-2">
          <Button variant="outline" onClick={runScan} disabled={busy !== null}>
            {busy === "scan" ? "Đang quét…" : scan ? "Quét lại" : "Quét"}
          </Button>
          <Button onClick={runClean} disabled={busy !== null || selected.size === 0}>
            {busy === "clean" ? "Đang dọn…" : `Chuyển ${formatBytes(selectedBytes)} vào Thùng rác`}
          </Button>
        </div>
      </header>

      {error && <p className="rounded-md bg-destructive/10 p-3 text-sm text-destructive">{error}</p>}

      {result && (
        <p className="rounded-md bg-muted p-3 text-sm">
          Đã chuyển {formatBytes(result.freedBytes)} ({result.removedFiles} file) vào Thùng rác.
          {result.failures.length > 0 && ` ${result.failures.length} mục không chuyển được.`}
          {result.rejected.length > 0 && ` Bỏ qua ${result.rejected.length} nhóm.`}
        </p>
      )}

      {scan?.unavailableRules.length ? (
        <p className="text-sm text-muted-foreground">
          Chưa đọc được: {scan.unavailableRules.map((id) => rules.get(id)?.title.vi ?? id).join(", ")}.
        </p>
      ) : null}

      {scan && (
        <ul className="divide-y rounded-lg border">
          {scan.groups.map((group) => (
            <li key={group.id} className="flex items-center gap-3 px-3 py-2">
              <Checkbox
                checked={selected.has(group.id)}
                disabled={group.ownerRunning}
                onCheckedChange={(v) => toggle(group.id, v === true)}
                aria-label={groupLabel(group, rules)}
              />
              <div className="min-w-0 flex-1">
                <p className="truncate text-sm">{groupLabel(group, rules)}</p>
                <p className="truncate text-xs text-muted-foreground">
                  {group.files} file
                  {group.keptRecent > 0 && ` · giữ ${group.keptRecent} file mới`}
                </p>
              </div>
              {group.ownerRunning && <Badge variant="outline">App đang chạy</Badge>}
              {group.tier === "review" && !group.ownerRunning && <Badge variant="secondary">Cần xem lại</Badge>}
              <span className="w-20 text-right text-sm tabular-nums">{formatBytes(group.bytes)}</span>
            </li>
          ))}
        </ul>
      )}

      {history.length > 0 && (
        <section className="text-sm">
          <h2 className="mb-2 font-medium">Lịch sử dọn</h2>
          <ul className="space-y-1 text-muted-foreground">
            {history.slice(0, 5).map((h, i) => (
              <li key={`${h.at}-${i}`}>
                {new Date(h.at * 1000).toLocaleString("vi-VN")} · {formatBytes(h.freedBytes)} · {h.removedFiles} file
              </li>
            ))}
          </ul>
        </section>
      )}
    </main>
  );
}
