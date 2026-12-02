import { FolderOpen, FolderPlus, Loader2, Play, Sparkles, X } from "lucide-react";
import { pickDirectory } from "../api/engine";
import type { ScanProgress, ScanRequest } from "../types";

interface ScanLaunchViewProps {
  scanReq: ScanRequest;
  onChangeScanReq: (next: ScanRequest) => void;
  scanning: boolean;
  scanProgress: ScanProgress | null;
  smoothPct: number;
  finishing: boolean;
  onStartScan: () => void;
}

const SCOPE_TOGGLES: Array<{
  key: keyof Omit<ScanRequest, "roots" | "combo_min_gain">;
  label: string;
}> = [
  { key: "include_agent_home", label: "Agent 数据" },
  { key: "include_temp", label: "临时文件" },
  { key: "include_caches", label: "开发缓存" },
  { key: "include_frames", label: "渲染帧" },
  { key: "include_models", label: "本地模型" },
  { key: "include_worktrees", label: "Worktrees" },
  { key: "include_browser", label: "浏览器历史" },
];

export function ScanLaunchView({
  scanReq,
  onChangeScanReq,
  scanning,
  scanProgress,
  smoothPct,
  finishing,
  onStartScan,
}: ScanLaunchViewProps) {
  const handleAddDir = async () => {
    const picked = await pickDirectory();
    if (!picked) return;
    const clean = picked.trim();
    if (!clean || scanReq.roots.includes(clean)) return;
    onChangeScanReq({ ...scanReq, roots: [...scanReq.roots, clean] });
  };

  const handleRemoveDir = (target: string) => {
    if (scanReq.roots.length <= 1) return;
    onChangeScanReq({
      ...scanReq,
      roots: scanReq.roots.filter((r) => r !== target),
    });
  };

  const toggleScope = (key: keyof Omit<ScanRequest, "roots" | "combo_min_gain">) => {
    onChangeScanReq({ ...scanReq, [key]: !scanReq[key] });
  };

  const clampedWidth = Math.max(0, Math.min(100, smoothPct));
  const displayPct = finishing && clampedWidth >= 99.5 ? 100 : Math.min(96, Math.floor(clampedWidth));

  return (
    <div className="min-h-full flex items-center justify-center py-8">
      <div className="glass-card rounded-3xl p-8 w-full max-w-2xl space-y-6 animate-in">
        <div className="space-y-2">
          <div className="inline-flex items-center gap-1.5 text-[11.5px] font-medium text-[var(--accent-blue)]">
            <Sparkles className="w-3.5 h-3.5" />
            <span>只读扫描 · 清理前二次确认</span>
          </div>
          <h1 className="text-2xl font-semibold tracking-tight text-[var(--text-primary)]">
            准备好检查磁盘空间了吗？
          </h1>
          <p className="text-xs text-[var(--text-muted)] leading-relaxed">
            仅扫描可重建依赖、AI 工具缓存、渲染中间帧与临时残留，不修改源码与凭据。
          </p>
        </div>

        {/* 扫描目录 */}
        <div className="space-y-2">
          <div className="text-[11.5px] font-medium text-[var(--text-muted)]">扫描目录</div>
          <div className="flex flex-wrap items-center gap-2">
            {scanReq.roots.map((dir) => (
              <span
                key={dir}
                className="glass-pill pl-3 pr-2 py-1.5 rounded-full text-xs text-[var(--text-primary)] inline-flex items-center gap-2"
              >
                <FolderOpen className="w-3.5 h-3.5 text-[var(--accent-blue)] shrink-0" />
                <span className="mono">{dir}</span>
                {scanReq.roots.length > 1 && !scanning && (
                  <button
                    type="button"
                    onClick={() => handleRemoveDir(dir)}
                    aria-label={`移除 ${dir}`}
                    className="text-[var(--text-muted)] hover:text-[var(--accent-rose)] cursor-pointer"
                  >
                    <X className="w-3 h-3" />
                  </button>
                )}
              </span>
            ))}

            {!scanning && (
              <button
                type="button"
                onClick={handleAddDir}
                className="glass-pill px-3 py-1.5 rounded-full text-xs text-[var(--accent-blue)] inline-flex items-center gap-1.5 cursor-pointer"
              >
                <FolderPlus className="w-3.5 h-3.5" />
                <span>添加目录</span>
              </button>
            )}
          </div>
        </div>

        {/* 扫描模块快选 */}
        <div className="space-y-2">
          <div className="text-[11.5px] font-medium text-[var(--text-muted)]">包含范围</div>
          <div className="flex flex-wrap gap-2">
            <span className="glass-pill-active px-3 py-1 rounded-full text-[11.5px] text-[var(--accent-blue)] font-medium">
              项目与虚拟环境
            </span>
            {SCOPE_TOGGLES.map((item) => {
              const on = scanReq[item.key];
              return (
                <button
                  key={item.key}
                  type="button"
                  disabled={scanning}
                  onClick={() => toggleScope(item.key)}
                  className={`px-3 py-1 rounded-full text-[11.5px] transition-all cursor-pointer disabled:opacity-55 ${
                    on
                      ? "glass-pill-active text-[var(--accent-blue)] font-medium"
                      : "glass-pill text-[var(--text-muted)]"
                  }`}
                >
                  {item.label}
                </button>
              );
            })}
          </div>
        </div>

        {/* 动作区：静默等待或丝滑渐近进度 */}
        <div className="pt-2">
          {scanning ? (
            <div className="space-y-3">
              <div className="flex items-center justify-between text-xs">
                <span className="text-[var(--text-primary)] flex items-center gap-2 font-medium">
                  <Loader2 className="w-3.5 h-3.5 animate-spin text-[var(--accent-blue)]" />
                  <span>{finishing ? "整理扫描结果…" : scanProgress?.message ?? "准备扫描…"}</span>
                </span>
                <span className="text-[var(--text-muted)] num">{displayPct}%</span>
              </div>
              <div className="h-1.5 rounded-full bg-[var(--glass-inset)] overflow-hidden">
                <div
                  className="h-full rounded-full progress-bar-fill"
                  style={{ width: `${Math.max(1.5, clampedWidth)}%` }}
                />
              </div>
            </div>
          ) : (
            <button
              type="button"
              onClick={onStartScan}
              disabled={scanReq.roots.length === 0}
              className="glass-cta px-6 py-2.5 rounded-full text-sm font-medium inline-flex items-center gap-2 cursor-pointer"
            >
              <Play className="w-4 h-4 fill-current" />
              <span>开始扫描</span>
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
