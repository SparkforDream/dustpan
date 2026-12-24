import {
  ChevronRight,
  File,
  FilePlus2,
  Folder,
  FolderOpen,
  FolderSearch,
  HardDrive,
  Loader2,
  Radar,
  ShieldCheck,
} from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import {
  draftRulePackFromDir,
  openInExplorer,
  pickDirectory,
  scanHeavyUncovered,
} from "../api/engine";
import { useI18n } from "../i18n";
import type { HeavyNode, HeavyReport, Report } from "../types";
import { formatBytes } from "../utils/format";

interface HeavyPageProps {
  defaultRoots: string[];
  excludePaths: string[];
  report: Report | null;
}

const TREEMAP_PALETTE = [
  "rgba(59, 130, 246, 0.24)",
  "rgba(139, 92, 246, 0.24)",
  "rgba(16, 185, 129, 0.24)",
  "rgba(245, 158, 11, 0.24)",
  "rgba(236, 72, 153, 0.22)",
  "rgba(14, 165, 233, 0.22)",
  "rgba(99, 102, 241, 0.22)",
  "rgba(249, 115, 22, 0.22)",
];

const TREEMAP_BORDERS = [
  "rgba(59, 130, 246, 0.48)",
  "rgba(139, 92, 246, 0.48)",
  "rgba(16, 185, 129, 0.48)",
  "rgba(245, 158, 11, 0.48)",
  "rgba(236, 72, 153, 0.45)",
  "rgba(14, 165, 233, 0.45)",
  "rgba(99, 102, 241, 0.45)",
  "rgba(249, 115, 22, 0.45)",
];

export function HeavyPage({ defaultRoots, excludePaths, report }: HeavyPageProps) {
  const { t, isEn } = useI18n();
  const [rootInput, setRootInput] = useState<string>(defaultRoots[0] ?? "");
  const [minMb, setMinMb] = useState<number>(10);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [heavy, setHeavy] = useState<HeavyReport | null>(null);
  const [drillStack, setDrillStack] = useState<string[]>([]);
  const [draftMsg, setDraftMsg] = useState<string | null>(null);
  const [draftingPath, setDraftingPath] = useState<string | null>(null);

  useEffect(() => {
    if (!rootInput && defaultRoots[0]) {
      setRootInput(defaultRoots[0]);
    }
  }, [defaultRoots, rootInput]);

  const coveredPaths = useMemo(() => {
    if (!report) return [];
    const set = new Set<string>();
    for (const thing of report.things) {
      for (const item of thing.items) {
        if (item.path) set.add(item.path);
      }
    }
    return Array.from(set);
  }, [report]);

  const runInspect = async (targetRoot?: string, pushHistory = false) => {
    const dir = (targetRoot ?? rootInput).trim();
    if (!dir) return;
    setLoading(true);
    setError(null);
    setDraftMsg(null);
    try {
      const res = await scanHeavyUncovered(dir, coveredPaths, excludePaths, 24, minMb);
      setHeavy(res);
      if (pushHistory) {
        setDrillStack((prev) => [...prev, dir]);
      } else if (!targetRoot) {
        setDrillStack([dir]);
      }
      setRootInput(dir);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  };

  const handlePickRoot = async () => {
    const picked = await pickDirectory();
    if (picked) {
      setRootInput(picked);
      setDrillStack([picked]);
    }
  };

  const handleDrillNode = (node: HeavyNode) => {
    if (!node.is_dir) {
      openInExplorer(node.path);
      return;
    }
    void runInspect(node.path, true);
  };

  const handleBreadcrumb = (idx: number) => {
    const target = drillStack[idx];
    if (!target) return;
    setDrillStack((prev) => prev.slice(0, idx + 1));
    void runInspect(target, false);
  };

  const handleDraftRule = async (dirPath: string, name: string) => {
    setDraftingPath(dirPath);
    setDraftMsg(null);
    setError(null);
    try {
      const pack = await draftRulePackFromDir(dirPath, name);
      setDraftMsg(t("heavy.drafted_ok", { file: pack.file_name }));
    } catch (err) {
      setError(String(err));
    } finally {
      setDraftingPath(null);
    }
  };

  const treemapItems = useMemo(() => {
    if (!heavy) return [];
    return heavy.tree.slice(0, 12);
  }, [heavy]);

  return (
    <div className="space-y-5 pb-16 max-w-6xl mx-auto" data-testid="heavy-page">
      <div className="flex items-end justify-between gap-4 px-1 flex-wrap">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-[var(--text-primary)] flex items-center gap-2">
            <Radar className="w-5 h-5 text-[var(--accent-blue)]" />
            <span>{t("heavy.title")}</span>
          </h1>
          <p className="text-xs text-[var(--text-muted)] mt-1">{t("heavy.subtitle")}</p>
        </div>
      </div>

      {/* 控制栏 */}
      <div className="glass-surface rounded-2xl p-4 flex flex-wrap items-end gap-3">
        <div className="flex-1 min-w-[260px]">
          <label className="text-[11px] font-medium text-[var(--text-secondary)] block mb-1">
            {t("heavy.root_label")}
          </label>
          <div className="flex items-center gap-2">
            <input
              type="text"
              value={rootInput}
              onChange={(e) => setRootInput(e.target.value)}
              placeholder="D:\workspace"
              className="flex-1 px-3 py-2 rounded-xl bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] text-xs mono text-[var(--text-primary)] focus:outline-none"
            />
            <button
              type="button"
              onClick={handlePickRoot}
              className="glass-pill px-3 py-2 rounded-xl text-xs text-[var(--text-secondary)] flex items-center gap-1.5 cursor-pointer"
            >
              <FolderSearch className="w-3.5 h-3.5" />
              <span>{isEn ? "Browse" : "选择"}</span>
            </button>
          </div>
        </div>

        <div className="w-32">
          <label className="text-[11px] font-medium text-[var(--text-secondary)] block mb-1">
            {t("heavy.min_mb")}
          </label>
          <input
            type="number"
            min={1}
            max={10240}
            value={minMb}
            onChange={(e) => setMinMb(Math.max(1, Number(e.target.value) || 10))}
            className="w-full px-3 py-2 rounded-xl bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] text-xs num text-[var(--text-primary)] focus:outline-none"
          />
        </div>

        <button
          type="button"
          disabled={loading || !rootInput.trim()}
          onClick={() => void runInspect()}
          className="px-4 py-2 rounded-xl text-xs font-semibold text-white bg-[var(--accent-blue)] hover:brightness-110 disabled:opacity-50 flex items-center gap-1.5 cursor-pointer"
          data-testid="heavy-run-btn"
        >
          {loading ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <HardDrive className="w-3.5 h-3.5" />}
          <span>{loading ? t("heavy.running") : t("heavy.run")}</span>
        </button>
      </div>

      {defaultRoots.length > 1 && (
        <div className="flex items-center gap-2 flex-wrap px-1">
          <span className="text-[11px] text-[var(--text-muted)]">
            {isEn ? "Quick roots:" : "快捷目录："}
          </span>
          {defaultRoots.map((r) => (
            <button
              key={r}
              type="button"
              onClick={() => void runInspect(r, false)}
              className="glass-pill px-2.5 py-1 rounded-full text-[11px] mono text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
            >
              {r}
            </button>
          ))}
        </div>
      )}

      {error && (
        <div className="rounded-xl px-4 py-2.5 text-xs bg-[var(--accent-rose-bg)] border border-[var(--accent-rose-border)] text-[var(--accent-rose)]">
          {error}
        </div>
      )}
      {draftMsg && (
        <div className="rounded-xl px-4 py-2.5 text-xs bg-[var(--accent-green-bg)] border border-[var(--accent-green-border)] text-[var(--accent-green)] flex items-center gap-2">
          <ShieldCheck className="w-4 h-4 shrink-0" />
          <span>{draftMsg}</span>
        </div>
      )}

      {!heavy && !loading && (
        <div className="glass-surface rounded-2xl p-10 text-center text-xs text-[var(--text-muted)]">
          {t("heavy.empty")}
        </div>
      )}

      {heavy && (
        <>
          {/* 面包屑与统计摘要 */}
          <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
            <div className="glass-surface rounded-2xl p-4">
              <div className="text-[11px] text-[var(--text-muted)]">{t("heavy.total_uncovered")}</div>
              <div className="text-2xl font-bold num text-[var(--accent-blue)] mt-1">
                {formatBytes(heavy.total_bytes)}
              </div>
              <div className="text-[11px] text-[var(--text-muted)] mt-1 num">
                {heavy.scanned_dirs} {isEn ? "dirs" : "目录"} · {heavy.scanned_files} {isEn ? "files" : "文件"}
              </div>
            </div>
            <div className="glass-surface rounded-2xl p-4">
              <div className="text-[11px] text-[var(--text-muted)]">{t("heavy.excluded_covered")}</div>
              <div className="text-2xl font-bold num text-[var(--accent-green)] mt-1">
                {heavy.excluded_covered_count}
              </div>
              <div className="text-[11px] text-[var(--text-muted)] mt-1">
                {isEn ? "Already handled by built-in rules" : "已由内置规则接管，避免重复排查"}
              </div>
            </div>
            <div className="glass-surface rounded-2xl p-4">
              <div className="text-[11px] text-[var(--text-muted)]">{t("heavy.skipped_cloud")}</div>
              <div className="text-2xl font-bold num text-[var(--accent-violet)] mt-1">
                {heavy.skipped_cloud_files}
              </div>
              <div className="text-[11px] text-[var(--text-muted)] mt-1">
                {isEn ? "Zero OneDrive/iCloud download triggers" : "OneDrive / iCloud 占位符零回拉"}
              </div>
            </div>
          </div>

          {/* 钻取面包屑 */}
          {drillStack.length > 0 && (
            <div className="flex items-center gap-1.5 flex-wrap px-1 text-xs">
              {drillStack.map((p, idx) => (
                <div key={`${p}-${idx}`} className="flex items-center gap-1.5">
                  {idx > 0 && <ChevronRight className="w-3.5 h-3.5 text-[var(--text-muted)]" />}
                  <button
                    type="button"
                    onClick={() => handleBreadcrumb(idx)}
                    className={`px-2.5 py-1 rounded-lg mono text-[11px] cursor-pointer ${
                      idx === drillStack.length - 1
                        ? "bg-[var(--accent-blue-bg)] text-[var(--accent-blue)] font-semibold"
                        : "glass-pill text-[var(--text-secondary)]"
                    }`}
                  >
                    {idx === 0 ? p : p.split(/[\\/]/).filter(Boolean).pop() ?? p}
                  </button>
                </div>
              ))}
            </div>
          )}

          {/* 交互式空间热力树图 */}
          <div className="glass-surface rounded-2xl p-4 space-y-3" data-testid="heavy-treemap">
            <div className="text-xs font-semibold text-[var(--text-secondary)]">
              {t("heavy.treemap_title")}
            </div>
            {treemapItems.length === 0 ? (
              <div className="text-xs text-[var(--text-muted)] py-6 text-center">
                {isEn ? "No uncovered sub-items above threshold." : "该目录下未发现超过阈值的规则外大户。"}
              </div>
            ) : (
              <div className="flex flex-wrap gap-2 min-h-[200px]">
                {treemapItems.map((node, idx) => {
                  const weight = Math.max(12, Math.min(100, Math.round(node.share_pct * 1.45)));
                  return (
                    <button
                      key={node.path}
                      type="button"
                      onClick={() => handleDrillNode(node)}
                      style={{
                        flexGrow: Math.max(1, Math.round(node.share_pct * 10)),
                        flexBasis: `${weight}%`,
                        background: TREEMAP_PALETTE[idx % TREEMAP_PALETTE.length],
                        borderColor: TREEMAP_BORDERS[idx % TREEMAP_BORDERS.length],
                      }}
                      className="min-w-[145px] min-h-[88px] rounded-xl border p-3 text-left flex flex-col justify-between transition-transform hover:scale-[1.01] cursor-pointer"
                    >
                      <div className="flex items-start justify-between gap-2">
                        <span className="text-xs font-semibold text-[var(--text-primary)] truncate flex items-center gap-1.5">
                          {node.is_dir ? (
                            <Folder className="w-3.5 h-3.5 shrink-0" />
                          ) : (
                            <File className="w-3.5 h-3.5 shrink-0" />
                          )}
                          <span className="truncate">{node.name}</span>
                        </span>
                        <span className="text-[11px] num font-semibold text-[var(--text-secondary)] shrink-0">
                          {node.share_pct.toFixed(1)}%
                        </span>
                      </div>
                      <div className="flex items-end justify-between gap-2 mt-3">
                        <span className="text-base font-bold num text-[var(--text-primary)]">
                          {formatBytes(node.bytes)}
                        </span>
                        <span className="text-[10px] text-[var(--text-muted)]">
                          {node.is_dir
                            ? isEn
                              ? `${node.file_count} files · Drill`
                              : `${node.file_count} 文件 · 点击下钻`
                            : isEn
                              ? "Reveal"
                              : "资源管理器定位"}
                        </span>
                      </div>
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          {/* Top 目录 + Top 文件双栏 */}
          <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
            <div className="glass-surface rounded-2xl p-4 space-y-3">
              <div className="text-xs font-semibold text-[var(--text-secondary)]">
                {t("heavy.top_dirs")} ({heavy.top_dirs.length})
              </div>
              <div className="divide-y divide-[var(--glass-border-subtle)]">
                {heavy.top_dirs.slice(0, 12).map((d) => (
                  <div key={d.path} className="py-2.5 flex items-center justify-between gap-2">
                    <div className="min-w-0 flex-1">
                      <button
                        type="button"
                        onClick={() => handleDrillNode(d)}
                        className="text-xs font-semibold text-[var(--text-primary)] hover:text-[var(--accent-blue)] truncate block text-left cursor-pointer"
                      >
                        {d.name}
                      </button>
                      <div className="text-[11px] mono text-[var(--text-muted)] truncate">
                        {d.path}
                      </div>
                    </div>
                    <div className="flex items-center gap-1.5 shrink-0">
                      <span className="text-xs font-semibold num text-[var(--text-primary)] mr-1">
                        {formatBytes(d.bytes)}
                      </span>
                      <button
                        type="button"
                        onClick={() => openInExplorer(d.path)}
                        className="glass-pill p-1.5 rounded-lg text-[var(--text-secondary)] cursor-pointer"
                        title={t("action.open_explorer")}
                      >
                        <FolderOpen className="w-3.5 h-3.5" />
                      </button>
                      <button
                        type="button"
                        disabled={draftingPath === d.path}
                        onClick={() => void handleDraftRule(d.path, d.name)}
                        className="glass-pill px-2 py-1 rounded-lg text-[11px] text-[var(--accent-blue)] flex items-center gap-1 cursor-pointer"
                        title={t("heavy.draft_rule")}
                      >
                        <FilePlus2 className="w-3 h-3" />
                        <span>{t("heavy.draft_rule")}</span>
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            </div>

            <div className="glass-surface rounded-2xl p-4 space-y-3">
              <div className="text-xs font-semibold text-[var(--text-secondary)]">
                {t("heavy.top_files")} ({heavy.top_files.length})
              </div>
              <div className="divide-y divide-[var(--glass-border-subtle)]">
                {heavy.top_files.slice(0, 12).map((f) => (
                  <div key={f.path} className="py-2.5 flex items-center justify-between gap-2">
                    <div className="min-w-0 flex-1">
                      <div className="text-xs font-semibold text-[var(--text-primary)] truncate">
                        {f.name}
                      </div>
                      <div className="text-[11px] mono text-[var(--text-muted)] truncate">
                        {f.path}
                      </div>
                    </div>
                    <div className="flex items-center gap-2 shrink-0">
                      <span className="text-xs font-semibold num text-[var(--text-primary)]">
                        {formatBytes(f.bytes)}
                      </span>
                      <button
                        type="button"
                        onClick={() => openInExplorer(f.path)}
                        className="glass-pill p-1.5 rounded-lg text-[var(--text-secondary)] cursor-pointer"
                        title={t("action.open_explorer")}
                      >
                        <FolderOpen className="w-3.5 h-3.5" />
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </div>
        </>
      )}
    </div>
  );
}
