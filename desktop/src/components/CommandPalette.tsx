import {
  Bookmark,
  CornerDownLeft,
  Download,
  FileCode2,
  Moon,
  RefreshCw,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type { NavSection, ReclaimItem, Report, ScanPreset, Thing } from "../types";
import { formatBytes, sectionForKind } from "../utils/format";

export interface CommandAction {
  id: string;
  group: "action" | "preset" | "item";
  title: string;
  subtitle: string;
  badge?: string;
  run: () => void;
}

interface CommandPaletteProps {
  open: boolean;
  onClose: () => void;
  report: Report | null;
  presets: ScanPreset[];
  onTriggerScan: () => void;
  onApplyPreset: (preset: ScanPreset) => void;
  onExportAudit: () => void;
  onOpenRecycleBin: () => void;
  onToggleTheme: () => void;
  onOpenCustomRules: () => void;
  onJumpToItem: (section: NavSection, thing: Thing, item: ReclaimItem) => void;
}

export function CommandPalette({
  open,
  onClose,
  report,
  presets,
  onTriggerScan,
  onApplyPreset,
  onExportAudit,
  onOpenRecycleBin,
  onToggleTheme,
  onOpenCustomRules,
  onJumpToItem,
}: CommandPaletteProps) {
  const [query, setQuery] = useState("");
  const [activeIdx, setActiveIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (open) {
      setQuery("");
      setActiveIdx(0);
      setTimeout(() => inputRef.current?.focus(), 20);
    }
  }, [open]);

  const commands = useMemo<CommandAction[]>(() => {
    const list: CommandAction[] = [
      {
        id: "act-rescan",
        group: "action",
        title: "重新扫描当前工作区",
        subtitle: "使用当前根目录与模块开关立即运行并发扫描",
        badge: "动作",
        run: onTriggerScan,
      },
      {
        id: "act-export",
        group: "action",
        title: "导出脱敏磁盘体检报告 (.md)",
        subtitle: "自动抹除用户名与个人路径，生成 Markdown 体检摘要",
        badge: "报告",
        run: onExportAudit,
      },
      {
        id: "act-recycle",
        group: "action",
        title: "打开 Windows 回收站",
        subtitle: "查看或还原最近移入回收站的文件与缓存目录",
        badge: "系统",
        run: onOpenRecycleBin,
      },
      {
        id: "act-rules",
        group: "action",
        title: "创建 / 编辑外部规则 rules.toml",
        subtitle: "免编译追加自定义 AI 工具或目录清理规则",
        badge: "扩展",
        run: onOpenCustomRules,
      },
      {
        id: "act-theme",
        group: "action",
        title: "切换浅色 / 深色液态主题",
        subtitle: "即时切换 Liquid Glass 视觉外观",
        badge: "外观",
        run: onToggleTheme,
      },
    ];

    for (const p of presets) {
      list.push({
        id: `preset-${p.id}`,
        group: "preset",
        title: `切换预设：${p.name}`,
        subtitle: p.roots.length > 0 ? p.roots.join(" · ") : "沿用当前项目根目录并立即开扫",
        badge: "预设",
        run: () => onApplyPreset(p),
      });
    }

    if (report) {
      for (const thing of report.things) {
        const sec = sectionForKind(thing.kind);
        for (const item of thing.items) {
          const sz = item.tier === "guide" ? item.bytes : item.estimate;
          list.push({
            id: `item-${item.id}`,
            group: "item",
            title: `${thing.title} · ${item.label}`,
            subtitle: item.path || item.reason,
            badge: formatBytes(sz),
            run: () => onJumpToItem(sec, thing, item),
          });
        }
      }
    }
    return list;
  }, [
    presets,
    report,
    onTriggerScan,
    onExportAudit,
    onOpenRecycleBin,
    onOpenCustomRules,
    onToggleTheme,
    onApplyPreset,
    onJumpToItem,
  ]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return commands.slice(0, 14);
    return commands
      .filter(
        (c) =>
          c.title.toLowerCase().includes(q) ||
          c.subtitle.toLowerCase().includes(q) ||
          (c.badge?.toLowerCase().includes(q) ?? false)
      )
      .slice(0, 18);
  }, [commands, query]);

  useEffect(() => {
    setActiveIdx(0);
  }, [query]);

  if (!open) return null;

  const execAt = (idx: number) => {
    const target = filtered[idx];
    if (!target) return;
    onClose();
    target.run();
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center pt-20 px-6 bg-black/45 backdrop-blur-sm animate-in"
      role="dialog"
      aria-modal="true"
      aria-label="快捷命令面板"
      onClick={onClose}
    >
      <div
        className="glass-floating w-full max-w-2xl rounded-3xl overflow-hidden flex flex-col"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="px-5 py-3.5 flex items-center gap-3 border-b border-[var(--glass-border-subtle)]">
          <Search className="w-4 h-4 text-[var(--accent-blue)] shrink-0" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                onClose();
              } else if (e.key === "ArrowDown") {
                e.preventDefault();
                setActiveIdx((i) => Math.min(filtered.length - 1, i + 1));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setActiveIdx((i) => Math.max(0, i - 1));
              } else if (e.key === "Enter") {
                e.preventDefault();
                execAt(activeIdx);
              }
            }}
            placeholder="搜索扫描项、切换预设或执行快捷命令…"
            className="flex-1 bg-transparent border-none outline-none text-sm text-[var(--text-primary)] placeholder:text-[var(--text-muted)]"
          />
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭命令面板"
            className="glass-pill w-7 h-7 rounded-full flex items-center justify-center text-[var(--text-muted)] hover:text-[var(--text-primary)] cursor-pointer"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>

        <div className="max-h-[420px] overflow-y-auto scroller p-2 space-y-1">
          {filtered.length === 0 ? (
            <div className="py-10 text-center text-xs text-[var(--text-muted)]">
              没有匹配「{query}」的命令或扫描结果
            </div>
          ) : (
            filtered.map((cmd, idx) => {
              const active = idx === activeIdx;
              const Icon =
                cmd.group === "preset"
                  ? Bookmark
                  : cmd.id === "act-export"
                    ? Download
                    : cmd.id === "act-recycle"
                      ? Trash2
                      : cmd.id === "act-rules"
                        ? FileCode2
                        : cmd.id === "act-theme"
                          ? Moon
                          : cmd.id === "act-rescan"
                            ? RefreshCw
                            : CornerDownLeft;
              return (
                <button
                  key={cmd.id}
                  type="button"
                  onMouseEnter={() => setActiveIdx(idx)}
                  onClick={() => execAt(idx)}
                  className={`w-full px-3.5 py-2.5 rounded-xl flex items-center justify-between gap-3 text-left cursor-pointer transition-colors ${
                    active
                      ? "glass-pill-active"
                      : "hover:bg-[var(--glass-inset)]"
                  }`}
                >
                  <div className="flex items-center gap-3 min-w-0">
                    <Icon className="w-4 h-4 text-[var(--accent-blue)] shrink-0" />
                    <div className="min-w-0">
                      <div className="text-xs font-semibold text-[var(--text-primary)] truncate">
                        {cmd.title}
                      </div>
                      <div className="text-[11px] text-[var(--text-muted)] mono truncate">
                        {cmd.subtitle}
                      </div>
                    </div>
                  </div>
                  {cmd.badge && (
                    <span className="glass-pill px-2 py-0.5 rounded-full text-[10.5px] num text-[var(--text-secondary)] shrink-0">
                      {cmd.badge}
                    </span>
                  )}
                </button>
              );
            })
          )}
        </div>

        <div className="px-5 py-2.5 border-t border-[var(--glass-border-subtle)] flex items-center justify-between text-[11px] text-[var(--text-muted)]">
          <span>↑↓ 导航 · Enter 执行 · Esc 关闭</span>
          <span className="mono">Ctrl + K</span>
        </div>
      </div>
    </div>
  );
}
