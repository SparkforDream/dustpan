import {
  AlertTriangle,
  Check,
  Copy,
  EyeOff,
  FolderOpen,
  HardDrive,
  Layers,
  Loader2,
  Lock,
  ShieldCheck,
  Terminal,
  X,
} from "lucide-react";
import { useEffect, useState } from "react";
import { inspectFileLocks, openInExplorer } from "../api/engine";
import { useI18n } from "../i18n";
import type { FileLockProbe, ReclaimItem, Thing } from "../types";
import { formatAge, formatBytes, tierMeta } from "../utils/format";

interface EvidenceDrawerProps {
  thing: Thing | null;
  item: ReclaimItem | null;
  onClose: () => void;
  onExcludePath?: (path: string) => void;
  onCompactVhdx?: (path: string, title: string) => void;
}

export function EvidenceDrawer({
  thing,
  item,
  onClose,
  onExcludePath,
  onCompactVhdx,
}: EvidenceDrawerProps) {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);
  const [lockLoading, setLockLoading] = useState(false);
  const [lockProbe, setLockProbe] = useState<FileLockProbe | null>(null);

  useEffect(() => {
    setLockProbe(null);
  }, [item?.id]);

  if (!thing || !item) return null;
  const meta = tierMeta(item.tier);

  const handleProbeLocks = async () => {
    const target = item.path ?? thing.path;
    if (!target) return;
    setLockLoading(true);
    try {
      const res = await inspectFileLocks(target);
      setLockProbe(res);
    } finally {
      setLockLoading(false);
    }
  };

  const handleCopy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    } catch {
      /* ignore */
    }
  };

  return (
    <aside
      aria-label="证据检视抽屉"
      className="glass-floating w-[390px] shrink-0 h-full rounded-2xl flex flex-col overflow-hidden animate-in"
    >
      {/* 顶部标题 */}
      <div className="px-5 py-4 flex items-start justify-between gap-3 border-b border-[var(--glass-border-subtle)]">
        <div className="min-w-0">
          <div className="flex items-center gap-2 mb-1.5">
            <span className={`badge badge-${meta.tone}`}>{meta.label}</span>
            <span className="text-xs text-[var(--text-muted)] mono">{item.rule_id}</span>
          </div>
          <h2 className="text-[15px] font-semibold leading-snug text-[var(--text-primary)] break-words">
            {item.label}
          </h2>
          <p className="text-xs text-[var(--text-muted)] mt-1">
            所属：{thing.title} · {formatAge(thing.age_days)} · 来源 {thing.activity_source}
          </p>
        </div>
        <button
          type="button"
          onClick={onClose}
          aria-label="关闭证据抽屉"
          className="glass-pill w-8 h-8 rounded-full flex items-center justify-center text-[var(--text-secondary)] cursor-pointer shrink-0"
        >
          <X className="w-4 h-4" />
        </button>
      </div>

      {/* 主体 */}
      <div className="flex-1 overflow-y-auto scroller px-5 py-4 space-y-4">
        {/* 空间账目卡 */}
        <div className="rounded-xl p-3.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)]">
          <div className="grid grid-cols-2 gap-3">
            <div>
              <div className="text-[11px] text-[var(--text-muted)]">预计实际腾出</div>
              <div className="text-xl font-semibold num text-[var(--accent-blue)] mt-0.5">
                {formatBytes(item.estimate)}
                {item.estimate_is_lower_bound ? "+" : ""}
              </div>
            </div>
            <div>
              <div className="text-[11px] text-[var(--text-muted)]">目录表面占用</div>
              <div className="text-xl font-semibold num text-[var(--text-primary)] mt-0.5">
                {formatBytes(item.bytes)}
              </div>
            </div>
          </div>
          {item.bytes > item.estimate && item.tier !== "guide" && (
            <p className="text-xs text-[var(--accent-amber)] mt-2.5 flex items-start gap-1.5">
              <AlertTriangle className="w-3.5 h-3.5 mt-0.5 shrink-0" />
              <span>
                差额 {formatBytes(item.bytes - item.estimate)} 属于硬链接共享或工具保留部分，单删此项不会释放。
              </span>
            </p>
          )}
        </div>

        {/* 判定证据原文 */}
        <div>
          <div className="text-xs font-medium text-[var(--text-secondary)] mb-1.5 flex items-center gap-1.5">
            <ShieldCheck className="w-3.5 h-3.5 text-[var(--accent-green)]" />
            <span>判定依据（证据原文）</span>
          </div>
          <p className="text-[13px] leading-relaxed text-[var(--text-primary)] rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)]">
            {item.reason}
          </p>
        </div>

        {/* 告警与硬链接提示 */}
        {item.warnings.length > 0 && (
          <div className="space-y-2">
            <div className="text-xs font-medium text-[var(--accent-amber)] flex items-center gap-1.5">
              <AlertTriangle className="w-3.5 h-3.5" />
              <span>风险与共享提醒</span>
            </div>
            {item.warnings.map((w, idx) => (
              <div
                key={idx}
                className="text-xs leading-relaxed px-3 py-2 rounded-xl border"
                style={{
                  background: "var(--accent-amber-bg)",
                  borderColor: "var(--accent-amber-border)",
                  color: "var(--text-primary)",
                }}
              >
                {w}
              </div>
            ))}
          </div>
        )}

        {/* 恢复命令 */}
        {item.restore && (
          <div>
            <div className="flex items-center justify-between mb-1.5 gap-2">
              <span className="text-xs font-medium text-[var(--text-secondary)] flex items-center gap-1.5">
                <Terminal className="w-3.5 h-3.5 text-[var(--accent-blue)]" />
                <span>{item.tier === "guide" ? "推荐处理命令（仅指引）" : "删后如何恢复"}</span>
              </span>
              <div className="flex items-center gap-1.5">
                {item.tier === "guide" &&
                  (item.rule_id === "vhdx-wsl2" || item.rule_id === "vhdx-docker") &&
                  item.path &&
                  onCompactVhdx && (
                    <button
                      type="button"
                      onClick={() => onCompactVhdx(item.path!, thing.title)}
                      className="glass-pill px-2.5 py-1 rounded-full text-[11px] font-medium flex items-center gap-1 text-[var(--accent-violet)] cursor-pointer"
                    >
                      <HardDrive className="w-3 h-3" />
                      <span>引导压缩</span>
                    </button>
                  )}
                <button
                  type="button"
                  onClick={() => handleCopy(item.restore!)}
                  className="glass-pill px-2.5 py-1 rounded-full text-[11px] flex items-center gap-1 text-[var(--text-secondary)] cursor-pointer"
                >
                  {copied ? <Check className="w-3 h-3 text-[var(--accent-green)]" /> : <Copy className="w-3 h-3" />}
                  <span>{copied ? "已复制" : "复制"}</span>
                </button>
              </div>
            </div>
            <pre className="mono text-xs p-3 rounded-xl bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] whitespace-pre-wrap break-all text-[var(--text-primary)]">
              {item.restore}
            </pre>
          </div>
        )}

        {/* 底层执行动作明细 */}
        <div>
          <div className="text-xs font-medium text-[var(--text-secondary)] mb-1.5 flex items-center gap-1.5">
            <Layers className="w-3.5 h-3.5 text-[var(--accent-violet)]" />
            <span>底层执行方式（{item.action.kind}）</span>
          </div>
          <div className="rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] text-xs space-y-2">
            {item.path && (
              <div className="flex items-start justify-between gap-2">
                <span className="mono text-[11px] text-[var(--text-secondary)] break-all">
                  {item.path}
                </span>
                <div className="flex items-center gap-1 shrink-0">
                  <button
                    type="button"
                    disabled={lockLoading}
                    onClick={() => void handleProbeLocks()}
                    className="glass-pill px-2 py-1 rounded-lg text-[11px] flex items-center gap-1 text-[var(--accent-amber)] cursor-pointer disabled:opacity-50"
                    title={t("locks.probe_btn")}
                  >
                    {lockLoading ? <Loader2 className="w-3 h-3 animate-spin" /> : <Lock className="w-3 h-3" />}
                    <span>{lockLoading ? t("locks.probing") : t("locks.probe_btn")}</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => openInExplorer(item.path!)}
                    className="glass-pill px-2 py-1 rounded-lg text-[11px] flex items-center gap-1 text-[var(--text-primary)] cursor-pointer"
                    title="在 Windows 资源管理器中定位"
                  >
                    <FolderOpen className="w-3 h-3" />
                    <span>{t("action.open_explorer")}</span>
                  </button>
                </div>
              </div>
            )}

            {lockProbe && (
              <div className="rounded-lg p-2.5 bg-[var(--glass-surface)] border border-[var(--glass-border-subtle)] space-y-1">
                <div className="text-[11px] font-semibold text-[var(--text-secondary)] flex items-center gap-1">
                  <Lock className="w-3 h-3 text-[var(--accent-amber)]" />
                  <span>{t("locks.title")}</span>
                </div>
                {lockProbe.locking_processes.length === 0 ? (
                  <div className="text-[11px] text-[var(--accent-green)]">{t("locks.none")}</div>
                ) : (
                  <div className="space-y-1">
                    {lockProbe.locking_processes.map((p) => (
                      <div key={p.pid} className="text-[11px] mono text-[var(--accent-amber)]">
                        • {p.name} (PID {p.pid} · {p.app_type})
                      </div>
                    ))}
                    {lockProbe.advice && (
                      <div className="text-[11px] text-[var(--text-muted)]">{lockProbe.advice}</div>
                    )}
                  </div>
                )}
              </div>
            )}

            {item.action.kind === "delete" && item.action.paths.length > 1 && (
              <div className="text-[11px] text-[var(--text-muted)]">
                批量目标：共 {item.action.paths.length} 个独立文件路径（每个均经 real_path 规范化）
              </div>
            )}

            {item.action.kind === "command" && (
              <div className="mono text-[11px] text-[var(--accent-blue)]">
                $ {item.action.argv.join(" ")}
              </div>
            )}

            {item.action.kind === "compound" && (
              <div className="space-y-1">
                <div className="text-[11px] text-[var(--text-muted)]">
                  原子组合（全员预检通过才执行）：
                </div>
                {item.action.members.map((m) => (
                  <div key={m} className="mono text-[11px] text-[var(--text-secondary)] break-all">
                    • {m}
                  </div>
                ))}
              </div>
            )}

            {item.action.kind === "erase" && (
              <div className="space-y-1">
                <div className="text-[11px] text-[var(--accent-rose)]">
                  SQLite 白名单事务清理（不碰密码/书签/银行卡表）：
                </div>
                {item.action.statements.map((sql) => (
                  <div key={sql} className="mono text-[11px] text-[var(--text-secondary)]">
                    {sql};
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      </div>

      {/* 底部快速保护操作 */}
      {onExcludePath && (item.path || thing.path) && (
        <div className="px-5 py-3 border-t border-[var(--glass-border-subtle)] flex items-center justify-between gap-2 bg-[var(--glass-inset)]">
          <span className="text-[11px] text-[var(--text-muted)]">
            不想再看到这个目录？
          </span>
          <button
            type="button"
            onClick={() => onExcludePath(item.path ?? thing.path)}
            className="glass-pill px-3 py-1.5 rounded-full text-xs font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer"
          >
            <EyeOff className="w-3.5 h-3.5" />
            <span>加入忽略列表</span>
          </button>
        </div>
      )}
    </aside>
  );
}
