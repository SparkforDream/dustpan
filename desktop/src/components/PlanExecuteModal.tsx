import {
  AlertTriangle,
  CheckCircle2,
  Loader2,
  Play,
  ShieldAlert,
  ShieldCheck,
  SkipForward,
  X,
  XCircle,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { applyPlan, subscribeExecProgress } from "../api/engine";
import type { Outcome, PlanPreview } from "../types";
import { formatBytes } from "../utils/format";

interface PlanExecuteModalProps {
  preview: PlanPreview | null;
  onClose: () => void;
  onCompleted: (outcomes: Outcome[]) => void;
  onJumpJournal: () => void;
}

const ACTION_GROUP_LABEL: Record<string, string> = {
  compound: "组合清理（成员全部通过校验才执行）",
  delete: "移入回收站 / 删除",
  command: "工具原生清理命令",
  "git-worktree-remove": "移除 Git Worktree（保留快照引用）",
  "git-branch-delete": "清理已合并分支（保留快照引用）",
  erase: "浏览器历史白名单擦除（不可逆）",
};

export function PlanExecuteModal({
  preview,
  onClose,
  onCompleted,
  onJumpJournal,
}: PlanExecuteModalProps) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [step, setStep] = useState<"review" | "running" | "done">("review");
  const [progressText, setProgressText] = useState("");
  const [liveOutcomes, setLiveOutcomes] = useState<Outcome[]>([]);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  useEffect(() => {
    const dlg = dialogRef.current;
    if (!dlg) return;
    if (preview) {
      setStep("review");
      setLiveOutcomes([]);
      setErrorMsg(null);
      setProgressText("");
      if (!dlg.open) {
        dlg.showModal();
      }
    } else if (dlg.open) {
      dlg.close();
    }
  }, [preview]);

  useEffect(() => {
    const dlg = dialogRef.current;
    if (!dlg) return;
    const handleClose = () => {
      dlg.returnValue = "";
      if (step !== "running") {
        onClose();
      }
    };
    const handleCancel = (e: Event) => {
      if (step === "running") {
        e.preventDefault();
      }
    };
    dlg.addEventListener("close", handleClose);
    dlg.addEventListener("cancel", handleCancel);
    return () => {
      dlg.removeEventListener("close", handleClose);
      dlg.removeEventListener("cancel", handleCancel);
    };
  }, [onClose, step]);

  if (!preview) {
    return <dialog ref={dialogRef} className="liquid-dialog" aria-labelledby="plan-dialog-title" />;
  }

  const activeItems = preview.items.filter((i) => !i.covered_by_combo);
  const grouped = activeItems.reduce<Record<string, typeof activeItems>>((acc, item) => {
    (acc[item.action_kind] ||= []).push(item);
    return acc;
  }, {});
  const dryById = new Map(preview.dry_outcomes.map((o) => [o.item_id, o]));

  const totalFreed = liveOutcomes.reduce((a, o) => a + (o.status === "done" ? o.freed : 0), 0);
  const doneCount = liveOutcomes.filter((o) => o.status === "done").length;
  const skippedCount = liveOutcomes.filter((o) => o.status === "skipped").length;
  const failedCount = liveOutcomes.filter((o) => o.status === "failed").length;

  const handleConfirmExecute = async () => {
    setStep("running");
    setErrorMsg(null);
    setLiveOutcomes([]);
    let unlisten: (() => void) | null = null;
    try {
      unlisten = await subscribeExecProgress((ev) => {
        setProgressText(`正在处理 (${ev.index}/${ev.total})：${ev.outcome.label}`);
        setLiveOutcomes((prev) => [...prev, ev.outcome]);
      });
      const outcomes = await applyPlan(preview.digest, preview.items, (ev) => {
        setProgressText(`正在处理 (${ev.index}/${ev.total})：${ev.outcome.label}`);
        setLiveOutcomes((prev) => [...prev, ev.outcome]);
      });
      setLiveOutcomes(outcomes);
      setStep("done");
      onCompleted(outcomes);
    } catch (err) {
      setErrorMsg(String(err));
      setStep("done");
    } finally {
      unlisten?.();
    }
  };

  return (
    <dialog
      ref={dialogRef}
      className="liquid-dialog"
      aria-labelledby="plan-dialog-title"
    >
      <div className="glass-floating rounded-3xl flex flex-col max-h-[calc(100vh-56px)] overflow-hidden">
        {/* 头部 */}
        <div className="px-6 py-4 border-b border-[var(--glass-border-subtle)] flex items-center justify-between gap-4">
          <div>
            <div className="flex items-center gap-2">
              <ShieldCheck className="w-5 h-5 text-[var(--accent-blue)]" />
              <h1 id="plan-dialog-title" className="text-base font-semibold text-[var(--text-primary)]">
                {step === "review" && "确认清理计划"}
                {step === "running" && "正在清理…"}
                {step === "done" && "清理完成"}
              </h1>
            </div>
            <div className="text-xs text-[var(--text-muted)] mt-1 flex items-center gap-3 mono">
              <span>SHA-256: {preview.digest.slice(0, 12)}</span>
              <span>·</span>
              <span>有效期 {preview.max_age_hours}h</span>
              <span>·</span>
              <span>共 {activeItems.length} 项</span>
            </div>
          </div>
          {step !== "running" && (
            <button
              type="button"
              onClick={() => dialogRef.current?.close()}
              aria-label="关闭窗口"
              className="glass-pill w-8 h-8 rounded-full flex items-center justify-center text-[var(--text-secondary)] cursor-pointer"
            >
              <X className="w-4 h-4" />
            </button>
          )}
        </div>

        {/* 内容区 */}
        <div className="flex-1 overflow-y-auto scroller px-6 py-5 space-y-4">
          {step === "review" && (
            <>
              <div className="rounded-2xl p-4 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] flex items-center justify-between">
                <div>
                  <div className="text-xs text-[var(--text-muted)]">预计净释放空间</div>
                  <div className="text-2xl font-bold num text-[var(--accent-blue)] mt-0.5">
                    {formatBytes(preview.total_estimate)}
                  </div>
                </div>
                <div className="text-right text-xs text-[var(--text-secondary)] space-y-1">
                  <div>执行前已通过路径禁区、目录身份与占用锁预演</div>
                  <div className="text-[var(--accent-amber)]">
                    单项失败不中断整批；组合项任一成员不过整组跳过
                  </div>
                </div>
              </div>

              {Object.entries(grouped).map(([kind, list]) => (
                <div
                  key={kind}
                  className="rounded-2xl p-4 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] space-y-2.5"
                >
                  <div className="text-xs font-semibold text-[var(--text-secondary)] flex items-center justify-between">
                    <span>{ACTION_GROUP_LABEL[kind] ?? kind}</span>
                    <span className="num text-[var(--text-muted)]">{list.length} 项</span>
                  </div>
                  <div className="divide-y divide-[var(--glass-border-subtle)]">
                    {list.map((it) => {
                      const dry = dryById.get(it.id);
                      return (
                        <div key={it.id} className="py-2 first:pt-0 last:pb-0 flex items-start justify-between gap-3">
                          <div className="min-w-0">
                            <div className="text-[13px] font-medium text-[var(--text-primary)] truncate">
                              {it.label}
                            </div>
                            {dry && (
                              <div
                                className={`text-[11px] mt-0.5 ${
                                  dry.status === "skipped"
                                    ? "text-[var(--accent-amber)]"
                                    : "text-[var(--text-muted)]"
                                }`}
                              >
                                {dry.message}
                              </div>
                            )}
                          </div>
                          <div className="text-xs font-semibold num text-[var(--text-primary)] shrink-0">
                            {formatBytes(it.estimate)}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </div>
              ))}
            </>
          )}

          {step === "running" && (
            <div className="py-6 space-y-4">
              <div className="flex items-center gap-3">
                <Loader2 className="w-6 h-6 text-[var(--accent-blue)] animate-spin shrink-0" />
                <div>
                  <div className="text-sm font-semibold text-[var(--text-primary)]">
                    {progressText || "正在校验计划摘要并启动执行器…"}
                  </div>
                  <div className="text-xs text-[var(--text-muted)] mt-0.5 num">
                    已完成 {liveOutcomes.length} / {activeItems.length} 项 · 累计释放{" "}
                    {formatBytes(totalFreed)}
                  </div>
                </div>
              </div>
              <div className="h-2 rounded-full bg-[var(--glass-inset)] overflow-hidden">
                <div
                  className="h-full rounded-full transition-all duration-300"
                  style={{
                    width: `${Math.min(100, Math.round((liveOutcomes.length / Math.max(1, activeItems.length)) * 100))}%`,
                    background: "linear-gradient(90deg, #3b82f6, #10b981)",
                  }}
                />
              </div>
            </div>
          )}

          {step === "done" && (
            <div className="space-y-4">
              {errorMsg && (
                <div
                  className="rounded-xl p-3 text-xs flex items-center gap-2 border"
                  style={{
                    background: "var(--accent-rose-bg)",
                    borderColor: "var(--accent-rose-border)",
                    color: "var(--accent-rose)",
                  }}
                >
                  <ShieldAlert className="w-4 h-4 shrink-0" />
                  <span>{errorMsg}</span>
                </div>
              )}

              <div className="rounded-2xl p-4 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] grid grid-cols-4 gap-3 text-center">
                <div>
                  <div className="text-[11px] text-[var(--text-muted)]">实测释放</div>
                  <div className="text-lg font-bold num text-[var(--accent-green)] mt-0.5">
                    {formatBytes(totalFreed)}
                  </div>
                </div>
                <div>
                  <div className="text-[11px] text-[var(--text-muted)]">成功</div>
                  <div className="text-lg font-bold num text-[var(--text-primary)] mt-0.5">
                    {doneCount}
                  </div>
                </div>
                <div>
                  <div className="text-[11px] text-[var(--text-muted)]">安全跳过</div>
                  <div className="text-lg font-bold num text-[var(--accent-amber)] mt-0.5">
                    {skippedCount}
                  </div>
                </div>
                <div>
                  <div className="text-[11px] text-[var(--text-muted)]">失败</div>
                  <div className="text-lg font-bold num text-[var(--accent-rose)] mt-0.5">
                    {failedCount}
                  </div>
                </div>
              </div>

              <div className="space-y-2">
                {liveOutcomes.map((o, idx) => (
                  <div
                    key={`${o.item_id}-${idx}`}
                    className="rounded-xl px-3.5 py-2.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] flex items-start justify-between gap-3"
                  >
                    <div className="flex items-start gap-2.5 min-w-0">
                      {o.status === "done" && (
                        <CheckCircle2 className="w-4 h-4 text-[var(--accent-green)] mt-0.5 shrink-0" />
                      )}
                      {o.status === "skipped" && (
                        <SkipForward className="w-4 h-4 text-[var(--accent-amber)] mt-0.5 shrink-0" />
                      )}
                      {o.status === "failed" && (
                        <XCircle className="w-4 h-4 text-[var(--accent-rose)] mt-0.5 shrink-0" />
                      )}
                      <div className="min-w-0">
                        <div className="text-xs font-medium text-[var(--text-primary)] truncate">
                          {o.label}
                        </div>
                        <div className="text-[11px] text-[var(--text-muted)] mt-0.5">{o.message}</div>
                        {o.locking_processes && o.locking_processes.length > 0 && (
                          <div className="mt-1 flex items-center gap-1.5 flex-wrap">
                            {o.locking_processes.map((p) => (
                              <span
                                key={p.pid}
                                className="badge badge-amber mono text-[10.5px]"
                              >
                                {p.name} (PID {p.pid})
                              </span>
                            ))}
                          </div>
                        )}
                        {o.recycled === false && (
                          <div className="text-[11px] text-[var(--accent-amber)] mt-0.5 flex items-center gap-1">
                            <AlertTriangle className="w-3 h-3" />
                            <span>已永久删除（未进回收站），可通过日志中的恢复命令重建</span>
                          </div>
                        )}
                      </div>
                    </div>
                    <div className="text-xs font-semibold num text-[var(--text-secondary)] shrink-0">
                      {formatBytes(o.freed)}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>

        {/* 底部操作栏：破坏性确认把 autofocus 留在安全动作（取消）上 */}
        <div className="px-6 py-4 border-t border-[var(--glass-border-subtle)] flex items-center justify-end gap-3">
          {step === "review" && (
            <>
              <button
                type="button"
                autoFocus
                onClick={() => dialogRef.current?.close()}
                className="glass-pill px-4 py-2 rounded-full text-xs font-medium text-[var(--text-primary)] cursor-pointer"
              >
                取消
              </button>
              <button
                type="button"
                onClick={handleConfirmExecute}
                disabled={activeItems.length === 0}
                className="glass-cta px-5 py-2 rounded-full text-xs font-semibold flex items-center gap-1.5 cursor-pointer"
              >
                <Play className="w-3.5 h-3.5" />
                <span>确认执行清理（{formatBytes(preview.total_estimate)}）</span>
              </button>
            </>
          )}

          {step === "done" && (
            <>
              <button
                type="button"
                onClick={() => {
                  dialogRef.current?.close();
                  onJumpJournal();
                }}
                className="glass-pill px-4 py-2 rounded-full text-xs font-medium text-[var(--text-primary)] cursor-pointer"
              >
                查看操作日志与恢复命令
              </button>
              <button
                type="button"
                autoFocus
                onClick={() => dialogRef.current?.close()}
                className="glass-cta px-5 py-2 rounded-full text-xs font-semibold cursor-pointer"
              >
                完成
              </button>
            </>
          )}
        </div>
      </div>
    </dialog>
  );
}
