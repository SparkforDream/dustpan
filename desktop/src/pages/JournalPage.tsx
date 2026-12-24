import {
  AlertTriangle,
  Award,
  BarChart3,
  Check,
  CheckCircle2,
  ClipboardList,
  Copy,
  Download,
  GitBranch,
  RefreshCw,
  Search,
  Trash2,
} from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { getReclaimStats, openRecycleBin } from "../api/engine";
import { useI18n } from "../i18n";
import type { JournalEntry, ReclaimStats, Report, RuntimeInfo } from "../types";
import { downloadMarkdownFile } from "../utils/exportReport";
import { formatBytes, formatTimestamp } from "../utils/format";

interface JournalPageProps {
  entries: JournalEntry[];
  onRefresh: () => void;
  runtimeInfo: RuntimeInfo | null;
  report: Report | null;
}

function sanitizeText(raw: string, userProfile?: string): string {
  let out = raw;
  if (userProfile) {
    const escaped = userProfile.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    out = out.replace(new RegExp(escaped, "gi"), "<USERPROFILE>");
    const userName = userProfile.split(/[\\/]/).filter(Boolean).pop();
    if (userName && userName.length >= 2) {
      const escName = userName.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      out = out.replace(new RegExp(escName, "gi"), "<USER>");
    }
  }
  out = out.replace(/[A-Za-z]:\\Users\\[^\\/\s]+/gi, "<USERPROFILE>");
  return out;
}

export function JournalPage({
  entries,
  onRefresh,
  runtimeInfo,
  report,
}: JournalPageProps) {
  const { t, isEn } = useI18n();
  const [copiedIdx, setCopiedIdx] = useState<number | null>(null);
  const [diagCopied, setDiagCopied] = useState(false);
  const [query, setQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<"all" | "done" | "failed" | "skipped">("all");
  const [actionFilter, setActionFilter] = useState<string>("all");
  const [stats, setStats] = useState<ReclaimStats | null>(null);

  useEffect(() => {
    let active = true;
    void getReclaimStats().then((res) => {
      if (active) setStats(res);
    });
    return () => {
      active = false;
    };
  }, [entries]);

  const actionKinds = useMemo(() => {
    const set = new Set<string>();
    for (const e of entries) set.add(e.action);
    return Array.from(set).sort();
  }, [entries]);

  const filteredEntries = useMemo(() => {
    const q = query.trim().toLowerCase();
    return entries.filter((e) => {
      if (statusFilter !== "all" && e.status !== statusFilter) return false;
      if (actionFilter !== "all" && e.action !== actionFilter) return false;
      if (!q) return true;
      return (
        e.label.toLowerCase().includes(q) ||
        e.message.toLowerCase().includes(q) ||
        e.action.toLowerCase().includes(q) ||
        e.paths.some((p) => p.toLowerCase().includes(q))
      );
    });
  }, [entries, query, statusFilter, actionFilter]);

  const totalFreed = useMemo(
    () =>
      filteredEntries
        .filter((e) => e.status === "done")
        .reduce((s, e) => s + (Number.isFinite(e.freed) ? e.freed : 0), 0),
    [filteredEntries]
  );

  const handleExportCsv = () => {
    const profile = runtimeInfo?.user_profile;
    const csvEscape = (v: string) => `"${v.replace(/"/g, '""')}"`;
    const header = ["timestamp", "status", "action", "label", "freed_bytes", "recycled", "path", "message"].join(",");
    const rows = filteredEntries.map((e) =>
      [
        formatTimestamp(e.ts),
        e.status,
        e.action,
        sanitizeText(e.label, profile),
        String(e.freed),
        e.recycled == null ? "" : String(e.recycled),
        sanitizeText(e.paths[0] ?? "", profile),
        sanitizeText(e.message, profile),
      ]
        .map(csvEscape)
        .join(",")
    );
    const stamp = new Date().toISOString().slice(0, 10);
    downloadMarkdownFile(`dustpan-journal-${stamp}.csv`, `\uFEFF${[header, ...rows].join("\n")}`);
  };

  const handleExportJson = () => {
    const profile = runtimeInfo?.user_profile;
    const sanitized = filteredEntries.map((e) => ({
      ...e,
      label: sanitizeText(e.label, profile),
      message: sanitizeText(e.message, profile),
      paths: e.paths.map((p) => sanitizeText(p, profile)),
    }));
    const stamp = new Date().toISOString().slice(0, 10);
    downloadMarkdownFile(`dustpan-journal-${stamp}.json`, JSON.stringify(sanitized, null, 2));
  };

  const handleCopy = async (idx: number, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedIdx(idx);
      setTimeout(() => setCopiedIdx(null), 1500);
    } catch {
      /* ignore */
    }
  };

  const handleCopyDiagnostics = async () => {
    const doneCount = entries.filter((e) => e.status === "done").length;
    const failedEntries = entries.filter((e) => e.status === "failed");
    const skippedCount = entries.filter((e) => e.status === "skipped").length;
    const lines = [
      "### Dustpan 脱敏诊断摘要",
      `- 版本：v${runtimeInfo?.version ?? "1.0.0"} (${runtimeInfo?.os_arch ?? "x86_64"})`,
      `- 最近扫描耗时：${runtimeInfo?.last_scan_ms != null ? `${(runtimeInfo.last_scan_ms / 1000).toFixed(2)}s` : "未扫描"}`,
      `- 扫描对象：${report ? `${report.things.length} 组 / ${report.scanned_dirs} 目录` : "无"}`,
      `- 清理记录统计：成功 ${doneCount} / 跳过 ${skippedCount} / 失败 ${failedEntries.length}`,
    ];
    if (failedEntries.length > 0) {
      lines.push("- 最近失败原因（已自动脱敏）：");
      for (const f of failedEntries.slice(0, 5)) {
        const cleanMsg = sanitizeText(f.message, runtimeInfo?.user_profile);
        lines.push(`  - [${f.action}] ${cleanMsg.slice(0, 220)}`);
      }
    }
    try {
      await navigator.clipboard.writeText(lines.join("\n"));
      setDiagCopied(true);
      setTimeout(() => setDiagCopied(false), 2000);
    } catch {
      /* ignore */
    }
  };

  const maxDayBytes = useMemo(
    () => Math.max(1, ...(stats?.by_day.map((d) => d.freed_bytes) ?? [1])),
    [stats]
  );

  const catLabel = (cat: string) => {
    const map: Record<string, [string, string]> = {
      "project-artifacts": ["项目构建产物", "Project Artifacts"],
      "dev-cache": ["全局开发缓存", "Dev Caches"],
      "agent-ide": ["Agent & IDE", "Agent & IDE"],
      models: ["本地模型", "Local Models"],
      duplicates: ["重复大文件", "Duplicates"],
      git: ["Git Worktrees", "Git Worktrees"],
      browser: ["浏览器历史", "Browser"],
    };
    const pair = map[cat];
    return pair ? (isEn ? pair[1] : pair[0]) : cat;
  };

  return (
    <div className="space-y-5 pb-16 max-w-5xl mx-auto">
      {/* v0.8 空间回血成就总览 */}
      {stats && (
        <section
          data-testid="reclaim-analytics-card"
          className="glass-surface rounded-2xl p-5 space-y-4"
        >
          <div className="flex items-center justify-between gap-3 flex-wrap">
            <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
              <Award className="w-4 h-4 text-[var(--accent-amber)]" />
              <span>{t("analytics.title")}</span>
            </div>
            <span className="text-[11px] text-[var(--text-muted)]">
              {isEn ? "Aggregated from local sanitized journal" : "基于本地脱敏清理日志统计"}
            </span>
          </div>

          <div className="grid grid-cols-2 md:grid-cols-4 gap-3">
            <div className="rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)]">
              <div className="text-[11px] text-[var(--text-muted)]">{t("analytics.total_freed")}</div>
              <div className="text-xl font-bold num text-[var(--accent-green)] mt-0.5">
                {formatBytes(stats.total_freed_bytes)}
              </div>
            </div>
            <div className="rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)]">
              <div className="text-[11px] text-[var(--text-muted)]">{t("analytics.total_runs")}</div>
              <div className="text-xl font-bold num text-[var(--text-primary)] mt-0.5">
                {stats.total_runs}
              </div>
            </div>
            <div className="rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)]">
              <div className="text-[11px] text-[var(--text-muted)]">{t("analytics.total_items")}</div>
              <div className="text-xl font-bold num text-[var(--accent-blue)] mt-0.5">
                {stats.total_items_cleaned}
              </div>
            </div>
            <div className="rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)]">
              <div className="text-[11px] text-[var(--text-muted)]">{t("analytics.recycled_ratio")}</div>
              <div className="text-xl font-bold num text-[var(--accent-violet)] mt-0.5">
                {stats.total_items_cleaned > 0
                  ? `${Math.round((stats.recycled_items / stats.total_items_cleaned) * 100)}%`
                  : "—"}
              </div>
            </div>
          </div>

          {(stats.by_day.length > 0 || stats.by_category.length > 0) && (
            <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
              {stats.by_day.length > 0 && (
                <div className="rounded-xl p-3.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] space-y-2.5">
                  <div className="text-[11.5px] font-medium text-[var(--text-secondary)] flex items-center gap-1.5">
                    <BarChart3 className="w-3.5 h-3.5 text-[var(--accent-blue)]" />
                    <span>{t("analytics.daily_trend")}</span>
                  </div>
                  <div className="flex items-end gap-2 h-24 pt-2">
                    {stats.by_day.slice(-10).map((d) => {
                      const pct = Math.max(10, Math.round((d.freed_bytes / maxDayBytes) * 100));
                      return (
                        <div
                          key={d.date}
                          className="flex-1 flex flex-col items-center justify-end gap-1 h-full"
                          title={`${d.date}: ${formatBytes(d.freed_bytes)} (${d.item_count})`}
                        >
                          <div
                            className="w-full rounded-t-md bg-[var(--accent-blue)]/80 min-h-[6px]"
                            style={{ height: `${pct}%` }}
                          />
                          <span className="text-[9.5px] num text-[var(--text-muted)]">
                            {d.date.slice(5)}
                          </span>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}

              {stats.by_category.length > 0 && (
                <div className="rounded-xl p-3.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] space-y-2">
                  <div className="text-[11.5px] font-medium text-[var(--text-secondary)]">
                    {t("analytics.by_category")}
                  </div>
                  <div className="space-y-1.5">
                    {stats.by_category.slice(0, 5).map((c) => {
                      const pct =
                        stats.total_freed_bytes > 0
                          ? Math.max(4, Math.round((c.freed_bytes / stats.total_freed_bytes) * 100))
                          : 0;
                      return (
                        <div key={c.category} className="space-y-0.5">
                          <div className="flex items-center justify-between text-[11px]">
                            <span className="text-[var(--text-primary)]">{catLabel(c.category)}</span>
                            <span className="num text-[var(--text-muted)]">
                              {formatBytes(c.freed_bytes)} ({c.item_count})
                            </span>
                          </div>
                          <div className="h-1.5 rounded-full bg-[var(--glass-surface)] overflow-hidden">
                            <div
                              className="h-full rounded-full bg-[var(--accent-green)]"
                              style={{ width: `${pct}%` }}
                            />
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>
          )}

          {/* 里程碑成就徽章 */}
          <div className="grid grid-cols-2 md:grid-cols-4 gap-2.5">
            {stats.milestones.map((m) => (
              <div
                key={m.id}
                className={`rounded-xl px-3 py-2.5 border text-xs ${
                  m.unlocked
                    ? "bg-[var(--accent-green-bg)] border-[var(--accent-green-border)]"
                    : "bg-[var(--glass-inset)] border-[var(--glass-border-subtle)] opacity-80"
                }`}
              >
                <div className="flex items-center justify-between gap-1">
                  <span className="font-semibold text-[var(--text-primary)] truncate">
                    {t(`analytics.milestone.${m.id}`)}
                  </span>
                  {m.unlocked ? (
                    <span className="text-[10px] font-semibold text-[var(--accent-green)] shrink-0">
                      {t("analytics.unlocked")}
                    </span>
                  ) : (
                    <span className="text-[10px] num text-[var(--text-muted)] shrink-0">
                      {m.progress_pct}%
                    </span>
                  )}
                </div>
                <div className="h-1 rounded-full bg-[var(--glass-surface)] overflow-hidden mt-1.5">
                  <div
                    className={`h-full rounded-full ${
                      m.unlocked ? "bg-[var(--accent-green)]" : "bg-[var(--accent-blue)]/70"
                    }`}
                    style={{ width: `${m.progress_pct}%` }}
                  />
                </div>
              </div>
            ))}
          </div>
        </section>
      )}

      <div className="flex items-end justify-between gap-4 px-1 flex-wrap">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-[var(--text-primary)]">
            {isEn ? "Cleanup Journal" : "清理记录"}
          </h1>
          <p className="text-xs text-[var(--text-muted)] mt-1">
            每次清理都会记录回收站落点、恢复命令与 Git 快照引用。
          </p>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => openRecycleBin()}
            className="glass-pill px-3.5 py-1.5 rounded-full text-xs font-medium text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer"
          >
            <Trash2 className="w-3.5 h-3.5 text-[var(--accent-green)]" />
            <span>打开回收站</span>
          </button>
          <button
            type="button"
            onClick={handleCopyDiagnostics}
            className="glass-pill px-3.5 py-1.5 rounded-full text-xs font-medium text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer"
          >
            {diagCopied ? (
              <Check className="w-3.5 h-3.5 text-[var(--accent-green)]" />
            ) : (
              <ClipboardList className="w-3.5 h-3.5 text-[var(--accent-blue)]" />
            )}
            <span>{diagCopied ? "已复制脱敏摘要" : "复制脱敏诊断"}</span>
          </button>
          <button
            type="button"
            disabled={filteredEntries.length === 0}
            onClick={handleExportCsv}
            title="导出脱敏 CSV 审计账单"
            className="glass-pill px-3 py-1.5 rounded-full text-xs font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer disabled:opacity-40"
          >
            <Download className="w-3.5 h-3.5" />
            <span>CSV</span>
          </button>
          <button
            type="button"
            disabled={filteredEntries.length === 0}
            onClick={handleExportJson}
            title="导出脱敏 JSON 审计账单"
            className="glass-pill px-3 py-1.5 rounded-full text-xs font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer disabled:opacity-40"
          >
            <Download className="w-3.5 h-3.5" />
            <span>JSON</span>
          </button>
          <button
            type="button"
            onClick={onRefresh}
            className="glass-pill px-3.5 py-1.5 rounded-full text-xs font-medium text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer"
          >
            <RefreshCw className="w-3.5 h-3.5" />
            <span>刷新</span>
          </button>
        </div>
      </div>

      {/* 筛选与统计栏 */}
      {entries.length > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-2.5 px-1">
          <div className="flex flex-wrap items-center gap-2">
            <div className="glass-pill px-3 py-1.5 rounded-full flex items-center gap-2 w-52">
              <Search className="w-3.5 h-3.5 text-[var(--text-muted)] shrink-0" />
              <input
                type="search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="搜索名称、动作或路径…"
                aria-label="筛选清理记录"
                className="bg-transparent border-none outline-none text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] w-full"
              />
            </div>

            {(
              [
                ["all", "全部"],
                ["done", "成功"],
                ["failed", "失败"],
                ["skipped", "跳过"],
              ] as const
            ).map(([id, label]) => (
              <button
                key={id}
                type="button"
                onClick={() => setStatusFilter(id)}
                className={`glass-pill px-3 py-1.5 rounded-full text-xs cursor-pointer ${
                  statusFilter === id
                    ? "glass-pill-active text-[var(--accent-blue)] font-semibold"
                    : "text-[var(--text-secondary)]"
                }`}
              >
                {label}
              </button>
            ))}

            {actionKinds.length > 1 && (
              <select
                value={actionFilter}
                onChange={(e) => setActionFilter(e.target.value)}
                aria-label="按动作类型筛选"
                className="glass-pill px-3 py-1.5 rounded-full text-xs text-[var(--text-primary)] bg-transparent outline-none cursor-pointer"
              >
                <option value="all">全部动作</option>
                {actionKinds.map((a) => (
                  <option key={a} value={a}>
                    {a}
                  </option>
                ))}
              </select>
            )}
          </div>

          <div className="text-xs text-[var(--text-muted)] num">
            显示 {filteredEntries.length} / {entries.length} 条 · 累计释放{" "}
            <strong className="text-[var(--accent-green)]">{formatBytes(totalFreed)}</strong>
          </div>
        </div>
      )}

      {filteredEntries.length === 0 ? (
        <div className="glass-card rounded-2xl p-10 text-center text-sm text-[var(--text-muted)]">
          {entries.length === 0 ? "暂无清理执行记录。" : "没有匹配当前筛选条件的记录。"}
        </div>
      ) : (
        <div className="space-y-2.5">
          {filteredEntries.map((entry, idx) => {
            const restoreCmd =
              entry.git_ref && entry.paths[0]
                ? `git branch ${entry.paths[0]} ${entry.git_ref}`
                : entry.restore;

            return (
              <div
                key={`${entry.plan_digest}-${entry.item_id}-${idx}`}
                className="glass-card rounded-2xl px-5 py-4 flex flex-wrap items-start justify-between gap-4"
              >
                <div className="space-y-1.5 min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <CheckCircle2 className="w-4 h-4 text-[var(--accent-green)] shrink-0" />
                    <span className="text-sm font-semibold text-[var(--text-primary)]">
                      {entry.label}
                    </span>
                    <span className="badge badge-neutral mono">{entry.action}</span>
                    {entry.recycled === true && (
                      <span className="badge badge-green">
                        <Trash2 className="w-3 h-3" />
                        已进回收站
                      </span>
                    )}
                    {entry.recycled === false && (
                      <span className="badge badge-amber">
                        <AlertTriangle className="w-3 h-3" />
                        已永久删除
                      </span>
                    )}
                    {entry.git_ref && (
                      <span className="badge badge-blue">
                        <GitBranch className="w-3 h-3" />
                        Git Ref 已保护
                      </span>
                    )}
                  </div>

                  <div className="text-xs text-[var(--text-secondary)]">{entry.message}</div>

                  <div className="text-[11px] text-[var(--text-muted)] mono flex flex-wrap items-center gap-3">
                    <span>{formatTimestamp(entry.ts)}</span>
                    <span>摘要 {entry.plan_digest.slice(0, 12)}</span>
                    {entry.paths[0] && <span className="truncate max-w-md">{entry.paths[0]}</span>}
                  </div>
                </div>

                <div className="flex flex-col items-end gap-2 shrink-0">
                  <div className="text-sm font-bold num text-[var(--accent-green)]">
                    +{formatBytes(entry.freed)}
                  </div>
                  {restoreCmd && (
                    <button
                      type="button"
                      onClick={() => handleCopy(idx, restoreCmd)}
                      className="glass-pill px-3 py-1.5 rounded-full text-[11px] font-medium text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer"
                      title={restoreCmd}
                    >
                      {copiedIdx === idx ? (
                        <Check className="w-3 h-3 text-[var(--accent-green)]" />
                      ) : (
                        <Copy className="w-3 h-3" />
                      )}
                      <span>{copiedIdx === idx ? "已复制恢复命令" : "复制恢复命令"}</span>
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
