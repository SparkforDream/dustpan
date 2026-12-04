import {
  AlertTriangle,
  Check,
  CheckCircle2,
  ClipboardList,
  Copy,
  GitBranch,
  RefreshCw,
  Trash2,
} from "lucide-react";
import { useState } from "react";
import { openRecycleBin } from "../api/engine";
import type { JournalEntry, Report, RuntimeInfo } from "../types";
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
  const [copiedIdx, setCopiedIdx] = useState<number | null>(null);
  const [diagCopied, setDiagCopied] = useState(false);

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
      `- 版本：v${runtimeInfo?.version ?? "0.2.0"} (${runtimeInfo?.os_arch ?? "x86_64"})`,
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

  return (
    <div className="space-y-5 pb-16 max-w-5xl mx-auto">
      <div className="flex items-end justify-between gap-4 px-1 flex-wrap">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-[var(--text-primary)]">
            清理记录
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
            onClick={onRefresh}
            className="glass-pill px-3.5 py-1.5 rounded-full text-xs font-medium text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer"
          >
            <RefreshCw className="w-3.5 h-3.5" />
            <span>刷新</span>
          </button>
        </div>
      </div>

      {entries.length === 0 ? (
        <div className="glass-card rounded-2xl p-10 text-center text-sm text-[var(--text-muted)]">
          暂无清理执行记录。
        </div>
      ) : (
        <div className="space-y-2.5">
          {entries.map((entry, idx) => {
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
