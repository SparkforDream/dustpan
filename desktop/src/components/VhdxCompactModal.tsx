import {
  AlertTriangle,
  CheckCircle2,
  HardDrive,
  Loader2,
  ShieldCheck,
  Terminal,
  X,
} from "lucide-react";
import { useEffect, useState } from "react";
import { probeVhdxCompact, runVhdxCompact } from "../api/engine";
import type { VhdxCompactProbe, VhdxCompactResult } from "../types";
import { formatBytes } from "../utils/format";

interface VhdxCompactModalProps {
  path: string;
  title: string;
  onClose: () => void;
  onCompleted: () => void;
}

export function VhdxCompactModal({
  path,
  title,
  onClose,
  onCompleted,
}: VhdxCompactModalProps) {
  const [probe, setProbe] = useState<VhdxCompactProbe | null>(null);
  const [probing, setProbing] = useState(true);
  const [confirmed, setConfirmed] = useState(false);
  const [running, setRunning] = useState(false);
  const [result, setResult] = useState<VhdxCompactResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    setProbing(true);
    probeVhdxCompact(path)
      .then((res) => {
        if (active) setProbe(res);
      })
      .catch((e) => {
        if (active) setError(String(e));
      })
      .finally(() => {
        if (active) setProbing(false);
      });
    return () => {
      active = false;
    };
  }, [path]);

  const handleRun = async () => {
    setRunning(true);
    setError(null);
    try {
      const res = await runVhdxCompact(path);
      setResult(res);
      if (res.ok) onCompleted();
    } catch (e) {
      setError(String(e));
    } finally {
      setRunning(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-6 bg-black/45 backdrop-blur-sm animate-in"
      role="dialog"
      aria-modal="true"
      aria-label="虚拟磁盘引导式安全压缩"
    >
      <div className="glass-floating w-full max-w-xl rounded-3xl overflow-hidden flex flex-col">
        <div className="px-6 py-4 flex items-center justify-between border-b border-[var(--glass-border-subtle)]">
          <div className="flex items-center gap-2.5 min-w-0">
            <div
              className="w-8 h-8 rounded-xl flex items-center justify-center shrink-0"
              style={{ background: "var(--accent-violet-bg)", color: "var(--accent-violet)" }}
            >
              <HardDrive className="w-4 h-4" />
            </div>
            <div className="min-w-0">
              <div className="text-sm font-semibold text-[var(--text-primary)] truncate">
                虚拟磁盘无损压缩向导
              </div>
              <div className="text-[11px] text-[var(--text-muted)] truncate">{title}</div>
            </div>
          </div>
          <button
            type="button"
            disabled={running}
            onClick={onClose}
            aria-label="关闭向导"
            className="glass-pill w-8 h-8 rounded-full flex items-center justify-center text-[var(--text-secondary)] cursor-pointer disabled:opacity-40"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-6 space-y-4 text-xs">
          {probing && (
            <div className="py-8 flex items-center justify-center gap-2.5 text-[var(--text-secondary)]">
              <Loader2 className="w-4 h-4 animate-spin text-[var(--accent-blue)]" />
              <span>正在预检 WSL 运行状态与系统压缩方式…</span>
            </div>
          )}

          {error && (
            <div
              className="rounded-xl p-3 border text-[var(--accent-rose)]"
              style={{
                background: "var(--accent-rose-bg)",
                borderColor: "var(--accent-rose-border)",
              }}
            >
              {error}
            </div>
          )}

          {!probing && probe && !result && (
            <>
              <div className="rounded-2xl p-4 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] space-y-2.5">
                <div className="flex items-center justify-between">
                  <span className="text-[var(--text-muted)]">当前物理占用</span>
                  <span className="text-base font-semibold num text-[var(--accent-violet)]">
                    {formatBytes(probe.before_bytes)}
                  </span>
                </div>
                <div className="flex items-center justify-between">
                  <span className="text-[var(--text-muted)]">自动匹配引擎</span>
                  <span className="mono text-[var(--text-primary)]">
                    {probe.has_optimize_vhd
                      ? "Optimize-VHD (Hyper-V Full)"
                      : "diskpart (只读挂载安全压缩 · 全版本通用)"}
                  </span>
                </div>
                <div className="mono text-[11px] text-[var(--text-muted)] break-all pt-1 border-t border-[var(--glass-border-subtle)]">
                  {probe.path}
                </div>
              </div>

              {(probe.wsl_running.length > 0 || probe.docker_running) && (
                <div
                  className="rounded-2xl p-3.5 border space-y-1.5"
                  style={{
                    background: "var(--accent-amber-bg)",
                    borderColor: "var(--accent-amber-border)",
                  }}
                >
                  <div className="font-semibold text-[var(--accent-amber)] flex items-center gap-1.5">
                    <AlertTriangle className="w-3.5 h-3.5" />
                    <span>检测到活跃实例</span>
                  </div>
                  {probe.wsl_running.length > 0 && (
                    <p className="text-[var(--text-primary)]">
                      正在运行的 WSL 发行版：{probe.wsl_running.join("、")}（压缩前将执行{" "}
                      <code className="mono">wsl --shutdown</code>）。
                    </p>
                  )}
                  {probe.docker_running && (
                    <p className="text-[var(--text-primary)]">
                      检测到 <strong>Docker Desktop</strong> 正在运行，请先手动退出托盘里的 Docker Desktop 再继续，否则虚拟磁盘会被锁死。
                    </p>
                  )}
                </div>
              )}

              <div className="rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] text-[var(--text-secondary)] flex items-start gap-2">
                <ShieldCheck className="w-4 h-4 text-[var(--accent-green)] shrink-0 mt-0.5" />
                <span>
                  本操作<strong>绝不会删除 `.vhdx` 或其内部 Linux 数据</strong>，仅回收虚拟磁盘中已释放的稀疏空洞空间；完成后自动记入本地日志。
                </span>
              </div>

              <label className="flex items-start gap-2.5 cursor-pointer select-none pt-1">
                <input
                  type="checkbox"
                  checked={confirmed}
                  onChange={(e) => setConfirmed(e.target.checked)}
                  className="mt-0.5 accent-[var(--accent-blue)] w-4 h-4 cursor-pointer"
                />
                <span className="text-[var(--text-primary)] leading-relaxed">
                  我已保存 WSL 内未提交工作并退出 Docker Desktop，确认执行{" "}
                  <code className="mono">wsl --shutdown</code> 并开始无损压缩。
                </span>
              </label>
            </>
          )}

          {result && (
            <div className="space-y-3">
              <div
                className="rounded-2xl p-4 border space-y-2"
                style={{
                  background: result.ok ? "var(--accent-green-bg)" : "var(--accent-rose-bg)",
                  borderColor: result.ok
                    ? "var(--accent-green-border)"
                    : "var(--accent-rose-border)",
                }}
              >
                <div className="flex items-center gap-2 font-semibold text-sm text-[var(--text-primary)]">
                  {result.ok ? (
                    <CheckCircle2 className="w-4 h-4 text-[var(--accent-green)]" />
                  ) : (
                    <AlertTriangle className="w-4 h-4 text-[var(--accent-rose)]" />
                  )}
                  <span>{result.message}</span>
                </div>
                <div className="grid grid-cols-3 gap-2 pt-1 num text-[11.5px]">
                  <div>
                    <div className="text-[var(--text-muted)]">压缩前</div>
                    <div className="font-semibold text-[var(--text-primary)]">
                      {formatBytes(result.before_bytes)}
                    </div>
                  </div>
                  <div>
                    <div className="text-[var(--text-muted)]">压缩后</div>
                    <div className="font-semibold text-[var(--text-primary)]">
                      {formatBytes(result.after_bytes)}
                    </div>
                  </div>
                  <div>
                    <div className="text-[var(--text-muted)]">实际回收</div>
                    <div className="font-semibold text-[var(--accent-green)]">
                      {formatBytes(result.freed_bytes)}
                    </div>
                  </div>
                </div>
              </div>

              {result.detail && (
                <div>
                  <div className="text-[11px] text-[var(--text-muted)] flex items-center gap-1 mb-1">
                    <Terminal className="w-3 h-3" />
                    <span>底层输出（{result.method}）</span>
                  </div>
                  <pre className="mono text-[11px] max-h-36 overflow-y-auto scroller p-3 rounded-xl bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] whitespace-pre-wrap break-all text-[var(--text-secondary)]">
                    {result.detail}
                  </pre>
                </div>
              )}
            </div>
          )}
        </div>

        <div className="px-6 py-4 border-t border-[var(--glass-border-subtle)] flex items-center justify-end gap-2.5">
          {!result ? (
            <>
              <button
                type="button"
                disabled={running}
                onClick={onClose}
                className="glass-pill px-4 py-2 rounded-full text-xs text-[var(--text-secondary)] cursor-pointer disabled:opacity-40"
              >
                取消
              </button>
              <button
                type="button"
                disabled={probing || !probe?.exists || !confirmed || running}
                onClick={handleRun}
                className="glass-cta px-5 py-2 rounded-full text-xs font-medium inline-flex items-center gap-1.5 cursor-pointer disabled:opacity-45"
              >
                {running && <Loader2 className="w-3.5 h-3.5 animate-spin" />}
                <span>{running ? "正在压缩虚拟磁盘…" : "开始安全压缩"}</span>
              </button>
            </>
          ) : (
            <button
              type="button"
              onClick={onClose}
              className="glass-cta px-5 py-2 rounded-full text-xs font-medium cursor-pointer"
            >
              完成
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
