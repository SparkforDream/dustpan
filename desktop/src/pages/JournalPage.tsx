import {
  AlertTriangle,
  Check,
  CheckCircle2,
  Copy,
  GitBranch,
  RefreshCw,
  Trash2,
} from "lucide-react";
import { useState } from "react";
import type { JournalEntry } from "../types";
import { formatBytes, formatTimestamp } from "../utils/format";

interface JournalPageProps {
  entries: JournalEntry[];
  onRefresh: () => void;
}

export function JournalPage({ entries, onRefresh }: JournalPageProps) {
  const [copiedIdx, setCopiedIdx] = useState<number | null>(null);

  const handleCopy = async (idx: number, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedIdx(idx);
      setTimeout(() => setCopiedIdx(null), 1500);
    } catch {
      /* ignore */
    }
  };

  return (
    <div className="space-y-5 pb-16 max-w-5xl mx-auto">
      <div className="flex items-end justify-between gap-4 px-1">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-[var(--text-primary)]">
            清理记录
          </h1>
          <p className="text-xs text-[var(--text-muted)] mt-1">
            每次清理都会记录回收站落点、恢复命令与 Git 快照引用。
          </p>
        </div>
        <button
          type="button"
          onClick={onRefresh}
          className="glass-pill px-3.5 py-1.5 rounded-full text-xs font-medium text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer"
        >
          <RefreshCw className="w-3.5 h-3.5" />
          <span>刷新</span>
        </button>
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
