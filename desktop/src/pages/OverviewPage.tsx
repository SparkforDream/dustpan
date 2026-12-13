import {
  AlertTriangle,
  ArrowRight,
  Bot,
  Box,
  CheckCircle2,
  Clock,
  Download,
  Film,
  FolderGit2,
  GlobeLock,
  HardDrive,
  Layers,
  Sparkles,
  Trash2,
  TrendingDown,
  TrendingUp,
} from "lucide-react";
import type {
  NavSection,
  Report,
  ScanDiff,
  SnapshotPoint,
  VolumeUsage,
} from "../types";
import {
  collectCoveredIds,
  computeReportStats,
  formatBytes,
  formatDuration,
  sectionForKind,
  thingReclaimable,
} from "../utils/format";

interface OverviewPageProps {
  report: Report;
  selectedIds: Set<string>;
  lastScanMs: number | null;
  cumulativeFreedBytes: number;
  scanDiff: ScanDiff | null;
  scanHistory: SnapshotPoint[];
  volumes: VolumeUsage[];
  onNavigate: (sec: NavSection) => void;
  onStartPreview: () => void;
  onExportAudit: () => void;
}

const MODULE_DEFS: Array<{
  section: Exclude<NavSection, "overview" | "journal" | "settings">;
  title: string;
  subtitle: string;
  icon: typeof Bot;
  tone: string;
  bg: string;
}> = [
  {
    section: "projects",
    title: "项目缓存",
    subtitle: "构建产物、依赖目录与孤儿环境",
    icon: Box,
    tone: "var(--accent-blue)",
    bg: "var(--accent-blue-bg)",
  },
  {
    section: "caches",
    title: "开发缓存",
    subtitle: "pnpm / uv / Conda / Cargo / Go 与硬链接核算",
    icon: Layers,
    tone: "var(--accent-amber)",
    bg: "var(--accent-amber-bg)",
  },
  {
    section: "vhdx",
    title: "虚拟磁盘",
    subtitle: "WSL2 / Docker .vhdx 虚胖体检（仅指引）",
    icon: HardDrive,
    tone: "var(--accent-violet)",
    bg: "var(--accent-violet-bg)",
  },
  {
    section: "agent",
    title: "Agent 与 IDE",
    subtitle: "Claude / Cursor / VS Code / Trae 缓存与快照",
    icon: Bot,
    tone: "var(--accent-violet)",
    bg: "var(--accent-violet-bg)",
  },
  {
    section: "temp",
    title: "临时文件",
    subtitle: "重复副本、安装包与过期缓存",
    icon: Trash2,
    tone: "var(--accent-green)",
    bg: "var(--accent-green-bg)",
  },
  {
    section: "media",
    title: "渲染与模型",
    subtitle: "视频中间帧与本地权重",
    icon: Film,
    tone: "var(--accent-blue)",
    bg: "var(--accent-blue-bg)",
  },
  {
    section: "worktrees",
    title: "Worktrees",
    subtitle: "孤立或已合并工作树",
    icon: FolderGit2,
    tone: "var(--accent-amber)",
    bg: "var(--accent-amber-bg)",
  },
  {
    section: "browser",
    title: "浏览器",
    subtitle: "历史记录白名单清理",
    icon: GlobeLock,
    tone: "var(--accent-rose)",
    bg: "var(--accent-rose-bg)",
  },
];

export function OverviewPage({
  report,
  selectedIds,
  lastScanMs,
  cumulativeFreedBytes,
  scanDiff,
  scanHistory,
  volumes,
  onNavigate,
  onStartPreview,
  onExportAudit,
}: OverviewPageProps) {
  const stats = computeReportStats(report, selectedIds);
  const covered = collectCoveredIds(report);

  const barTotal = Math.max(
    1,
    stats.preselectedBytes + stats.userDecisionBytes + stats.guideBytes
  );
  const pPre = (stats.preselectedBytes / barTotal) * 100;
  const pDec = (stats.userDecisionBytes / barTotal) * 100;
  const pGuide = (stats.guideBytes / barTotal) * 100;

  const moduleRows = MODULE_DEFS.map((m) => {
    const things = report.things.filter((t) => sectionForKind(t.kind) === m.section);
    const bytes = things.reduce((acc, t) => acc + thingReclaimable(t, covered), 0);
    const guideBytes = things.reduce(
      (acc, t) =>
        acc +
        t.items
          .filter((it) => it.tier === "guide")
          .reduce((s, it) => s + it.bytes, 0),
      0
    );
    const itemCount = things.reduce((acc, t) => acc + t.items.length, 0);
    return {
      ...m,
      bytes,
      guideBytes,
      displayBytes: bytes > 0 ? bytes : guideBytes,
      guideOnly: bytes === 0 && guideBytes > 0,
      itemCount,
      thingCount: things.length,
    };
  });

  const activeModules = moduleRows
    .filter((m) => m.displayBytes > 0 || m.itemCount > 0)
    .sort((a, b) => {
      if (a.guideOnly !== b.guideOnly) return a.guideOnly ? 1 : -1;
      return b.displayBytes - a.displayBytes;
    });
  const cleanModules = moduleRows.filter((m) => m.displayBytes === 0 && m.itemCount === 0);
  const maxBytes = Math.max(1, ...activeModules.map((m) => m.displayBytes));
  const scanDurationLabel = formatDuration(lastScanMs);

  return (
    <div className="space-y-6 pb-28 max-w-5xl mx-auto">
      {/* 顶部主透镜区 */}
      <section className="glass-card rounded-3xl p-7">
        <div className="flex flex-wrap items-end justify-between gap-6">
          <div className="space-y-2">
            <div className="text-xs font-medium text-[var(--text-muted)]">
              可安全释放空间
            </div>
            <div className="flex items-baseline gap-3">
              <span className="text-[44px] leading-none font-semibold tracking-tight num text-[var(--text-primary)]">
                {formatBytes(stats.preselectedBytes)}
              </span>
              {stats.totalReclaimable > stats.preselectedBytes && (
                <span className="text-sm text-[var(--text-muted)] num">
                  / 共识别 {formatBytes(stats.totalReclaimable)}
                </span>
              )}
            </div>

            <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-xs text-[var(--text-muted)] num pt-0.5">
              <span>
                {report.scanned_dirs.toLocaleString()} 目录 ·{" "}
                {report.scanned_files.toLocaleString()} 文件
              </span>
              {scanDurationLabel && (
                <span className="inline-flex items-center gap-1 text-[var(--accent-blue)]">
                  <Clock className="w-3.5 h-3.5" />
                  耗时 {scanDurationLabel}
                </span>
              )}
              {cumulativeFreedBytes > 0 && (
                <button
                  type="button"
                  onClick={() => onNavigate("journal")}
                  className="inline-flex items-center gap-1 text-[var(--accent-green)] hover:underline cursor-pointer"
                  title="查看历史清理记录"
                >
                  <Sparkles className="w-3.5 h-3.5" />
                  累计已安全释放 {formatBytes(cumulativeFreedBytes)}
                </button>
              )}
              {scanDiff && scanDiff.prev_ts != null && scanDiff.delta_reclaimable !== 0 && (
                <span
                  className={`inline-flex items-center gap-1 ${
                    scanDiff.delta_reclaimable > 0
                      ? "text-[var(--accent-amber)]"
                      : "text-[var(--accent-green)]"
                  }`}
                >
                  {scanDiff.delta_reclaimable > 0 ? (
                    <TrendingUp className="w-3.5 h-3.5" />
                  ) : (
                    <TrendingDown className="w-3.5 h-3.5" />
                  )}
                  较上次{" "}
                  {scanDiff.delta_reclaimable > 0
                    ? `+${formatBytes(scanDiff.delta_reclaimable)}`
                    : `-${formatBytes(Math.abs(scanDiff.delta_reclaimable))}`}
                </span>
              )}
              {stats.sharedTrappedHintCount > 0 && (
                <span className="inline-flex items-center gap-1 text-[var(--accent-amber)]">
                  <AlertTriangle className="w-3.5 h-3.5" />
                  {stats.sharedTrappedHintCount} 处硬链接共享提醒
                </span>
              )}
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2.5">
            <button
              type="button"
              onClick={onExportAudit}
              title="导出脱敏 Markdown 磁盘体检报告"
              className="glass-pill px-3.5 py-2.5 rounded-full text-xs font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer"
            >
              <Download className="w-3.5 h-3.5 opacity-75" />
              <span>导出体检单</span>
            </button>
            {stats.userDecisionBytes > 0 && (
              <button
                type="button"
                onClick={() => onNavigate(activeModules[0]?.section ?? "caches")}
                className="glass-pill px-4 py-2.5 rounded-full text-xs font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer"
              >
                <span className="num">待确认 {formatBytes(stats.userDecisionBytes)}</span>
                <ArrowRight className="w-3.5 h-3.5 opacity-60" />
              </button>
            )}
            <button
              type="button"
              onClick={onStartPreview}
              disabled={stats.selectedCount === 0}
              className="glass-cta px-5 py-2.5 rounded-full text-xs font-medium flex items-center gap-2 cursor-pointer"
            >
              <span className="num">预览清理（{formatBytes(stats.selectedBytes)}）</span>
              <ArrowRight className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>

        {/* 纤细比例条 */}
        <div className="mt-6 space-y-2.5">
          <div className="h-1.5 rounded-full bg-[var(--glass-inset)] overflow-hidden flex gap-0.5">
            {pPre > 0 && (
              <div
                style={{
                  width: `${Math.max(2, pPre)}%`,
                  background: "var(--accent-blue)",
                }}
                className="h-full rounded-full transition-all duration-500"
              />
            )}
            {pDec > 0 && (
              <div
                style={{
                  width: `${Math.max(2, pDec)}%`,
                  background: "var(--accent-amber)",
                }}
                className="h-full rounded-full transition-all duration-500"
              />
            )}
            {pGuide > 0 && (
              <div
                style={{
                  width: `${Math.max(1.5, pGuide)}%`,
                  background: "var(--text-muted)",
                  opacity: 0.4,
                }}
                className="h-full rounded-full transition-all duration-500"
              />
            )}
          </div>

          <div className="flex flex-wrap items-center gap-5 text-[11.5px] text-[var(--text-muted)] num">
            <span className="inline-flex items-center gap-1.5">
              <span
                className="w-2 h-2 rounded-full"
                style={{ background: "var(--accent-blue)" }}
              />
              可安全预选 {formatBytes(stats.preselectedBytes)}
            </span>
            <span className="inline-flex items-center gap-1.5">
              <span
                className="w-2 h-2 rounded-full"
                style={{ background: "var(--accent-amber)" }}
              />
              需手动确认 {formatBytes(stats.userDecisionBytes)}
            </span>
            {stats.guideBytes > 0 && (
              <span className="inline-flex items-center gap-1.5">
                <span className="w-2 h-2 rounded-full bg-[var(--text-muted)] opacity-50" />
                仅查看 {formatBytes(stats.guideBytes)}
              </span>
            )}
          </div>
        </div>
      </section>

      {/* 本地固定卷实时磁盘余量 */}
      {volumes.length > 0 && (
        <section
          data-testid="volume-usage-strip"
          className="glass-card rounded-2xl p-4 space-y-3"
        >
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 text-xs font-semibold text-[var(--text-primary)]">
              <HardDrive className="w-3.5 h-3.5 text-[var(--accent-blue)]" />
              <span>本地磁盘余量</span>
            </div>
            <span className="text-[11px] text-[var(--text-muted)]">
              清理或压缩虚拟磁盘后实时刷新
            </span>
          </div>
          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-2.5">
            {volumes.map((v) => {
              const barColor =
                v.used_pct >= 92
                  ? "var(--accent-rose)"
                  : v.used_pct >= 85
                    ? "var(--accent-amber)"
                    : "var(--accent-blue)";
              return (
                <div
                  key={v.drive}
                  className="rounded-xl px-3.5 py-2.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] space-y-1.5"
                >
                  <div className="flex items-center justify-between gap-2 text-xs">
                    <span className="font-semibold mono text-[var(--text-primary)]">
                      {v.drive}
                    </span>
                    <span
                      className="mono text-[11px] font-medium"
                      style={{ color: barColor }}
                    >
                      已用 {v.used_pct.toFixed(1)}%
                    </span>
                  </div>
                  <div className="h-1.5 rounded-full overflow-hidden bg-[var(--glass-border-subtle)]">
                    <div
                      className="h-full rounded-full transition-all duration-300"
                      style={{
                        width: `${Math.min(100, Math.max(2, v.used_pct))}%`,
                        background: barColor,
                      }}
                    />
                  </div>
                  <div className="flex items-center justify-between text-[11px] text-[var(--text-muted)] mono">
                    <span>可用 {formatBytes(v.free_bytes)}</span>
                    <span>共 {formatBytes(v.total_bytes)}</span>
                  </div>
                </div>
              );
            })}
          </div>
        </section>
      )}

      {/* 空间暴涨追踪（较上次扫描净增 >= 20 MB 的项） + 微型趋势折线图 */}
      {(scanHistory.length >= 2 || (scanDiff && scanDiff.top_risers.length > 0)) && (
        <section className="glass-card rounded-2xl p-4 space-y-3">
          {scanHistory.length >= 2 && (() => {
            const vals = scanHistory.map((p) => p.total_reclaimable);
            const minV = Math.min(...vals);
            const maxV = Math.max(...vals);
            const span = Math.max(1, maxV - minV);
            const W = 220;
            const H = 38;
            const pts = vals
              .map((v, i) => {
                const x = (i / (vals.length - 1)) * (W - 8) + 4;
                const y = H - 5 - ((v - minV) / span) * (H - 10);
                return `${x.toFixed(1)},${y.toFixed(1)}`;
              })
              .join(" ");
            return (
              <div className="flex flex-wrap items-center justify-between gap-4 px-1">
                <div className="space-y-0.5">
                  <div className="text-xs font-semibold text-[var(--text-primary)]">
                    近期可回收空间趋势（最近 {scanHistory.length} 次扫描）
                  </div>
                  <div className="text-[11px] text-[var(--text-muted)] num">
                    区间 {formatBytes(minV)} — {formatBytes(maxV)}
                  </div>
                </div>
                <svg
                  width={W}
                  height={H}
                  viewBox={`0 0 ${W} ${H}`}
                  className="shrink-0 overflow-visible"
                  aria-label="历史空间趋势折线图"
                >
                  <polyline
                    fill="none"
                    stroke="var(--accent-blue)"
                    strokeWidth="2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    points={pts}
                  />
                  {vals.map((v, i) => {
                    const x = (i / (vals.length - 1)) * (W - 8) + 4;
                    const y = H - 5 - ((v - minV) / span) * (H - 10);
                    return (
                      <circle
                        key={i}
                        cx={x}
                        cy={y}
                        r={i === vals.length - 1 ? 3.5 : 2}
                        fill={i === vals.length - 1 ? "var(--accent-blue)" : "var(--text-muted)"}
                      />
                    );
                  })}
                </svg>
              </div>
            );
          })()}

          {scanDiff && scanDiff.top_risers.length > 0 && (
            <div className="space-y-2 pt-1 border-t border-[var(--glass-border-subtle)]">
              <div className="flex items-center justify-between px-1">
                <span className="text-xs font-semibold text-[var(--accent-amber)] inline-flex items-center gap-1.5">
                  <TrendingUp className="w-3.5 h-3.5" />
                  <span>较上次扫描明显增长的大户</span>
                </span>
                <span className="text-[11px] text-[var(--text-muted)]">点击直达分类</span>
              </div>
              <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-2">
                {scanDiff.top_risers.slice(0, 3).map((r) => (
                  <button
                    key={r.id}
                    type="button"
                    onClick={() => onNavigate(sectionForKind(r.kind))}
                    className="rounded-xl px-3.5 py-2.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] hover:border-[var(--accent-amber-border)] flex items-center justify-between gap-2 text-left cursor-pointer transition-colors"
                  >
                    <div className="min-w-0">
                      <div className="text-xs font-medium text-[var(--text-primary)] truncate">
                        {r.title}
                      </div>
                      <div className="text-[10.5px] text-[var(--text-muted)] num">
                        当前 {formatBytes(r.curr_bytes)}
                      </div>
                    </div>
                    <span className="text-xs font-semibold num text-[var(--accent-amber)] shrink-0">
                      +{formatBytes(r.delta_bytes)}
                    </span>
                  </button>
                ))}
              </div>
            </div>
          )}
        </section>
      )}

      {/* 按实际体积降序排列的占用大头 */}
      <section className="space-y-3">
        <div className="flex items-center justify-between px-1">
          <h2 className="text-xs font-medium text-[var(--text-muted)]">
            按可释放体积排序
          </h2>
          <span className="text-[11px] text-[var(--text-muted)] num">
            {activeModules.length} 个分类待处理
          </span>
        </div>

        {activeModules.length === 0 ? (
          <div className="glass-card rounded-2xl p-10 text-center space-y-2">
            <CheckCircle2 className="w-7 h-7 text-[var(--accent-green)] mx-auto" />
            <div className="text-sm font-medium text-[var(--text-primary)]">
              当前扫描范围内很干净
            </div>
            <p className="text-xs text-[var(--text-muted)]">
              没有发现达到阈值的可清理缓存或残留。
            </p>
          </div>
        ) : (
          <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3.5">
            {activeModules.map((mod) => {
              const Icon = mod.icon;
              const ratio = Math.max(4, Math.min(100, (mod.displayBytes / maxBytes) * 100));
              return (
                <button
                  key={mod.section}
                  type="button"
                  onClick={() => onNavigate(mod.section)}
                  className="glass-card glass-card-interactive rounded-2xl p-4 text-left flex flex-col justify-between gap-4 cursor-pointer group"
                >
                  <div className="flex items-start justify-between gap-3">
                    <div className="flex items-center gap-2.5 min-w-0">
                      <div
                        className="w-8 h-8 rounded-xl flex items-center justify-center shrink-0"
                        style={{ background: mod.bg, color: mod.tone }}
                      >
                        <Icon className="w-4 h-4" />
                      </div>
                      <div className="min-w-0">
                        <div className="text-[13.5px] font-semibold text-[var(--text-primary)] truncate">
                          {mod.title}
                        </div>
                        <div className="text-[11px] text-[var(--text-muted)] truncate">
                          {mod.subtitle}
                        </div>
                      </div>
                    </div>
                    <ArrowRight className="w-3.5 h-3.5 text-[var(--text-muted)] opacity-0 group-hover:opacity-100 group-hover:translate-x-0.5 transition-all shrink-0 mt-1" />
                  </div>

                  <div className="space-y-2">
                    <div className="flex items-baseline justify-between gap-2">
                      <span className="flex items-baseline gap-1.5">
                        <span className="text-lg font-semibold num text-[var(--text-primary)]">
                          {formatBytes(mod.displayBytes)}
                        </span>
                        {mod.guideOnly && (
                          <span className="text-[10.5px] text-[var(--text-muted)]">
                            占用 · 仅指引
                          </span>
                        )}
                      </span>
                      <span className="text-[11px] text-[var(--text-muted)] num">
                        {mod.itemCount} 项
                      </span>
                    </div>
                    <div className="h-1 rounded-full bg-[var(--glass-inset)] overflow-hidden">
                      <div
                        className="h-full rounded-full transition-all duration-500"
                        style={{
                          width: `${ratio}%`,
                          background: mod.tone,
                          opacity: mod.guideOnly ? 0.45 : 0.78,
                        }}
                      />
                    </div>
                  </div>
                </button>
              );
            })}
          </div>
        )}
      </section>

      {/* 空模块收拢为一行轻胶囊，不再铺成空白大卡 */}
      {cleanModules.length > 0 && (
        <section className="flex flex-wrap items-center gap-2 px-1">
          <span className="text-[11px] text-[var(--text-muted)] mr-1">已干净</span>
          {cleanModules.map((mod) => {
            const Icon = mod.icon;
            return (
              <button
                key={mod.section}
                type="button"
                onClick={() => onNavigate(mod.section)}
                className="glass-pill px-3 py-1 rounded-full text-[11.5px] text-[var(--text-muted)] hover:text-[var(--text-primary)] inline-flex items-center gap-1.5 cursor-pointer"
              >
                <Icon className="w-3 h-3 opacity-75" />
                <span>{mod.title}</span>
              </button>
            );
          })}
        </section>
      )}
    </div>
  );
}
