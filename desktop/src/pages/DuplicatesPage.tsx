import {
  AlertTriangle,
  CheckCircle2,
  CopyCheck,
  FolderOpen,
  Loader2,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { useMemo, useState } from "react";
import { openInExplorer, scanDuplicateFiles, trashDuplicatePaths } from "../api/engine";
import { useI18n } from "../i18n";
import type { DuplicateReport, Outcome } from "../types";
import { formatBytes, formatTimestamp } from "../utils/format";

interface DuplicatesPageProps {
  roots: string[];
  excludePaths: string[];
  onCleaned?: () => void;
}

export function DuplicatesPage({ roots, excludePaths, onCleaned }: DuplicatesPageProps) {
  const { t, isEn } = useI18n();
  const [minMb, setMinMb] = useState<number>(32);
  const [loading, setLoading] = useState(false);
  const [cleaning, setCleaning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<DuplicateReport | null>(null);
  const [selectedPaths, setSelectedPaths] = useState<Set<string>>(new Set());
  const [outcomes, setOutcomes] = useState<Outcome[]>([]);

  const handleScan = async () => {
    setLoading(true);
    setError(null);
    setOutcomes([]);
    setSelectedPaths(new Set()); // 铁律：重复大文件永远不默认预选
    try {
      const targetRoots = roots.length > 0 ? roots : ["."];
      const report = await scanDuplicateFiles(targetRoots, excludePaths, minMb);
      setResult(report);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  };

  const togglePath = (p: string) => {
    setSelectedPaths((prev) => {
      const next = new Set(prev);
      if (next.has(p)) next.delete(p);
      else next.add(p);
      return next;
    });
  };

  const selectedBytes = useMemo(() => {
    if (!result) return 0;
    let sum = 0;
    for (const g of result.groups) {
      for (const f of g.files) {
        if (selectedPaths.has(f.path)) sum += g.size_bytes;
      }
    }
    return sum;
  }, [result, selectedPaths]);

  const handleTrashSelected = async () => {
    if (selectedPaths.size === 0) return;
    setCleaning(true);
    setError(null);
    try {
      const res = await trashDuplicatePaths(Array.from(selectedPaths));
      setOutcomes(res);
      const removed = new Set(res.filter((o) => o.status === "done").map((o) => o.item_id));
      if (removed.size > 0 && result) {
        const nextGroups = result.groups
          .map((g) => ({
            ...g,
            files: g.files.filter((f) => !removed.has(f.path)),
          }))
          .filter((g) => g.files.length >= 2)
          .map((g) => ({
            ...g,
            wasted_bytes: g.size_bytes * (g.files.length - 1),
          }));
        setResult({
          ...result,
          groups: nextGroups,
          total_wasted_bytes: nextGroups.reduce((s, g) => s + g.wasted_bytes, 0),
        });
        setSelectedPaths((prev) => {
          const next = new Set(prev);
          for (const p of removed) next.delete(p);
          return next;
        });
        onCleaned?.();
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setCleaning(false);
    }
  };

  return (
    <div className="space-y-5 pb-16 max-w-6xl mx-auto" data-testid="duplicates-page">
      <div className="flex items-end justify-between gap-4 px-1 flex-wrap">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-[var(--text-primary)] flex items-center gap-2">
            <CopyCheck className="w-5 h-5 text-[var(--accent-violet)]" />
            <span>{t("dupes.title")}</span>
          </h1>
          <p className="text-xs text-[var(--text-muted)] mt-1">{t("dupes.subtitle")}</p>
        </div>
      </div>

      {/* 控制栏 */}
      <div className="glass-surface rounded-2xl p-4 flex flex-wrap items-end justify-between gap-3">
        <div className="flex items-end gap-3 flex-wrap">
          <div className="w-40">
            <label className="text-[11px] font-medium text-[var(--text-secondary)] block mb-1">
              {t("dupes.min_mb")}
            </label>
            <input
              type="number"
              min={1}
              max={10240}
              value={minMb}
              onChange={(e) => setMinMb(Math.max(1, Number(e.target.value) || 32))}
              className="w-full px-3 py-2 rounded-xl bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] text-xs num text-[var(--text-primary)] focus:outline-none"
            />
          </div>
          <button
            type="button"
            disabled={loading}
            onClick={() => void handleScan()}
            className="px-4 py-2 rounded-xl text-xs font-semibold text-white bg-[var(--accent-violet)] hover:brightness-110 disabled:opacity-50 flex items-center gap-1.5 cursor-pointer"
            data-testid="dupes-run-btn"
          >
            {loading ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <CopyCheck className="w-3.5 h-3.5" />}
            <span>{loading ? t("dupes.running") : t("dupes.run")}</span>
          </button>
        </div>

        {selectedPaths.size > 0 && (
          <button
            type="button"
            disabled={cleaning}
            onClick={() => void handleTrashSelected()}
            className="px-4 py-2 rounded-xl text-xs font-semibold text-white bg-[var(--accent-rose)] hover:brightness-110 disabled:opacity-50 flex items-center gap-1.5 cursor-pointer"
          >
            {cleaning ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <Trash2 className="w-3.5 h-3.5" />}
            <span>
              {t("dupes.trash_selected", { count: selectedPaths.size })} ({formatBytes(selectedBytes)})
            </span>
          </button>
        )}
      </div>

      {error && (
        <div className="rounded-xl px-4 py-2.5 text-xs bg-[var(--accent-rose-bg)] border border-[var(--accent-rose-border)] text-[var(--accent-rose)]">
          {error}
        </div>
      )}

      {outcomes.length > 0 && (
        <div className="glass-surface rounded-2xl p-4 space-y-2">
          <div className="text-xs font-semibold text-[var(--text-secondary)]">
            {isEn ? "Recycle Bin Cleanup Results" : "本次重复副本清理结果"}
          </div>
          {outcomes.map((o) => (
            <div
              key={o.item_id}
              className="text-xs flex items-start justify-between gap-3 py-1.5 border-b last:border-b-0 border-[var(--glass-border-subtle)]"
            >
              <div className="min-w-0">
                <div className="font-medium text-[var(--text-primary)] flex items-center gap-1.5">
                  {o.status === "done" ? (
                    <CheckCircle2 className="w-3.5 h-3.5 text-[var(--accent-green)] shrink-0" />
                  ) : (
                    <AlertTriangle className="w-3.5 h-3.5 text-[var(--accent-rose)] shrink-0" />
                  )}
                  <span className="truncate">{o.label}</span>
                </div>
                <div className="text-[11px] text-[var(--text-muted)] mt-0.5">{o.message}</div>
                {o.locking_processes && o.locking_processes.length > 0 && (
                  <div className="text-[11px] text-[var(--accent-amber)] mt-1">
                    {o.locking_processes.map((p) => `${p.name} (PID ${p.pid})`).join(" · ")}
                  </div>
                )}
              </div>
              <span className="num text-[var(--text-secondary)] shrink-0">
                {formatBytes(o.freed)}
              </span>
            </div>
          ))}
        </div>
      )}

      {!result && !loading && (
        <div className="glass-surface rounded-2xl p-10 text-center text-xs text-[var(--text-muted)]">
          {t("dupes.empty")}
        </div>
      )}

      {result && (
        <>
          <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
            <div className="glass-surface rounded-2xl p-4">
              <div className="text-[11px] text-[var(--text-muted)]">{t("dupes.groups")}</div>
              <div className="text-2xl font-bold num text-[var(--accent-violet)] mt-1">
                {result.groups.length}
              </div>
              <div className="text-[11px] text-[var(--text-muted)] mt-1 num">
                Phase1 {result.phase1_candidates} → Phase2 {result.phase2_candidates}
              </div>
            </div>
            <div className="glass-surface rounded-2xl p-4">
              <div className="text-[11px] text-[var(--text-muted)]">{t("dupes.wasted")}</div>
              <div className="text-2xl font-bold num text-[var(--accent-blue)] mt-1">
                {formatBytes(result.total_wasted_bytes)}
              </div>
              <div className="text-[11px] text-[var(--text-muted)] mt-1">
                {isEn ? "Keeping 1 copy per group" : "每组保留 1 份后可腾出"}
              </div>
            </div>
            <div className="glass-surface rounded-2xl p-4">
              <div className="text-[11px] text-[var(--text-muted)]">{t("dupes.scanned")}</div>
              <div className="text-2xl font-bold num text-[var(--accent-green)] mt-1">
                {result.scanned_files}
              </div>
              <div className="text-[11px] text-[var(--text-muted)] mt-1">
                {isEn
                  ? `${result.skipped_cloud_files} cloud placeholders skipped`
                  : `已跳过 ${result.skipped_cloud_files} 个云占位符与同 inode 硬链接`}
              </div>
            </div>
          </div>

          {result.groups.length === 0 ? (
            <div className="glass-surface rounded-2xl p-8 text-center text-xs text-[var(--text-muted)] flex flex-col items-center gap-2">
              <ShieldCheck className="w-6 h-6 text-[var(--accent-green)]" />
              <span>{t("dupes.none_found")}</span>
            </div>
          ) : (
            <div className="space-y-3">
              {result.groups.map((g) => {
                const allSelected = g.files.every((f) => selectedPaths.has(f.path));
                return (
                  <div key={g.id} className="glass-surface rounded-2xl p-4 space-y-2.5">
                    <div className="flex items-center justify-between gap-2 flex-wrap">
                      <div className="flex items-center gap-2">
                        <span className="badge badge-violet mono">{g.id}</span>
                        <span className="text-xs font-semibold num text-[var(--text-primary)]">
                          {formatBytes(g.size_bytes)} × {g.files.length}
                        </span>
                        <span className="text-xs text-[var(--accent-blue)] num">
                          ({isEn ? "wasted" : "冗余"} {formatBytes(g.wasted_bytes)})
                        </span>
                      </div>
                      <span className="text-[10px] mono text-[var(--text-muted)]">
                        SHA-256: {g.sha256.slice(0, 16)}…
                      </span>
                    </div>

                    {allSelected && (
                      <div className="text-xs px-3 py-1.5 rounded-lg bg-[var(--accent-amber-bg)] border border-[var(--accent-amber-border)] text-[var(--accent-amber)] flex items-center gap-1.5">
                        <AlertTriangle className="w-3.5 h-3.5 shrink-0" />
                        <span>{t("dupes.warn_all_selected")}</span>
                      </div>
                    )}

                    <div className="divide-y divide-[var(--glass-border-subtle)]">
                      {g.files.map((f) => {
                        const checked = selectedPaths.has(f.path);
                        return (
                          <div
                            key={f.path}
                            className="py-2 flex items-center justify-between gap-3"
                          >
                            <label className="flex items-center gap-2.5 min-w-0 flex-1 cursor-pointer">
                              <input
                                type="checkbox"
                                checked={checked}
                                onChange={() => togglePath(f.path)}
                                className="accent-[var(--accent-rose)] w-4 h-4 shrink-0"
                              />
                              <div className="min-w-0">
                                <div className="flex items-center gap-2 flex-wrap">
                                  <span
                                    className={`badge ${
                                      f.is_recommended_keep ? "badge-green" : "badge-amber"
                                    }`}
                                  >
                                    {f.is_recommended_keep
                                      ? t("dupes.keep_badge")
                                      : t("dupes.copy_badge")}
                                  </span>
                                  <span className="text-[11px] text-[var(--text-muted)] num">
                                    {formatTimestamp(f.mtime)}
                                  </span>
                                </div>
                                <div className="text-xs mono text-[var(--text-primary)] truncate mt-0.5">
                                  {f.path}
                                </div>
                              </div>
                            </label>
                            <button
                              type="button"
                              onClick={() => openInExplorer(f.path)}
                              className="glass-pill p-1.5 rounded-lg text-[var(--text-secondary)] shrink-0 cursor-pointer"
                              title={t("action.open_explorer")}
                            >
                              <FolderOpen className="w-3.5 h-3.5" />
                            </button>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </>
      )}
    </div>
  );
}
