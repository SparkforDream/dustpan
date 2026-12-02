import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronRight,
  Info,
  Link2,
  Search,
  ShieldAlert,
} from "lucide-react";
import { useMemo, useState } from "react";
import type { NavSection, ReclaimItem, Report, Thing } from "../types";
import {
  collectCoveredIds,
  formatAge,
  formatBytes,
  isExecutableItem,
  sectionForKind,
  thingReclaimable,
  tierMeta,
} from "../utils/format";

interface CategoryPageProps {
  section: NavSection;
  title: string;
  description: string;
  report: Report;
  selectedIds: Set<string>;
  activeItemId: string | null;
  onToggleItem: (item: ReclaimItem) => void;
  onToggleThing: (thing: Thing) => void;
  onInspect: (thing: Thing, item: ReclaimItem) => void;
}

export function CategoryPage({
  section,
  title,
  description,
  report,
  selectedIds,
  activeItemId,
  onToggleItem,
  onToggleThing,
  onInspect,
}: CategoryPageProps) {
  const [query, setQuery] = useState("");
  const [filterMode, setFilterMode] = useState<"all" | "selected" | "warnings">("all");
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});

  const allCovered = useMemo(() => collectCoveredIds(report), [report]);
  const selectedCovered = useMemo(
    () => collectCoveredIds(report, selectedIds),
    [report, selectedIds]
  );

  const things = useMemo(() => {
    const q = query.trim().toLowerCase();
    return report.things
      .filter((t) => sectionForKind(t.kind) === section)
      .map((t) => {
        const items = t.items.filter((it) => {
          if (filterMode === "selected" && !selectedIds.has(it.id)) return false;
          if (filterMode === "warnings" && it.warnings.length === 0) return false;
          if (!q) return true;
          return (
            t.title.toLowerCase().includes(q) ||
            it.label.toLowerCase().includes(q) ||
            it.reason.toLowerCase().includes(q) ||
            (it.path?.toLowerCase().includes(q) ?? false)
          );
        });
        return { ...t, items };
      })
      .filter((t) => t.items.length > 0);
  }, [report.things, section, query, filterMode, selectedIds]);

  const totalReclaim = useMemo(
    () => things.reduce((acc, t) => acc + thingReclaimable(t, allCovered), 0),
    [things, allCovered]
  );

  return (
    <div className="space-y-5 pb-28 max-w-5xl mx-auto">
      {/* 干净的一体化页眉与搜索筛选 */}
      <div className="flex flex-wrap items-end justify-between gap-4 px-1">
        <div>
          <div className="flex items-baseline gap-3">
            <h1 className="text-xl font-semibold tracking-tight text-[var(--text-primary)]">
              {title}
            </h1>
            <span className="text-lg font-semibold num text-[var(--accent-blue)]">
              {formatBytes(totalReclaim)}
            </span>
          </div>
          <p className="text-xs text-[var(--text-muted)] mt-1">{description}</p>
        </div>

        <div className="flex items-center gap-2">
          <div className="glass-pill px-3 py-1.5 rounded-full flex items-center gap-2 w-52">
            <Search className="w-3.5 h-3.5 text-[var(--text-muted)] shrink-0" />
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="搜索名称或路径…"
              aria-label="过滤列表"
              className="bg-transparent border-none outline-none text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] w-full"
            />
          </div>

          {(
            [
              ["all", "全部"],
              ["selected", "已勾"],
              ["warnings", "含提醒"],
            ] as const
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              onClick={() => setFilterMode(id)}
              className={`glass-pill px-3 py-1.5 rounded-full text-xs cursor-pointer ${
                filterMode === id
                  ? "glass-pill-active text-[var(--accent-blue)] font-semibold"
                  : "text-[var(--text-secondary)]"
              }`}
            >
              {label}
            </button>
          ))}
        </div>
      </div>

      {/* 浏览器隐私专项红线提示 */}
      {section === "browser" && (
        <div
          className="rounded-2xl px-4 py-3 text-xs flex items-start gap-2.5 border"
          style={{
            background: "var(--accent-rose-bg)",
            borderColor: "var(--accent-rose-border)",
          }}
        >
          <ShieldAlert className="w-4 h-4 text-[var(--accent-rose)] shrink-0 mt-0.5" />
          <div className="text-[var(--text-primary)] leading-relaxed">
            浏览器痕迹属于隐私清理而非空间回收，<strong>默认永不预选</strong>。仅当浏览器关闭时才开放{" "}
            <code className="mono">History</code> 白名单表擦除；<code className="mono">Cookies</code>{" "}
            与含信用卡表的 <code className="mono">Web Data</code> 锁定为「仅指引」。
          </div>
        </div>
      )}

      {things.length === 0 ? (
        <div className="glass-card rounded-2xl p-10 text-center text-sm text-[var(--text-muted)]">
          当前分类下没有匹配条目。
        </div>
      ) : (
        <div className="space-y-3">
          {things.map((thing) => {
            const isCollapsed = !!collapsed[thing.id];
            const execItems = thing.items.filter(
              (i) => isExecutableItem(i) && !selectedCovered.has(i.id)
            );
            const allChecked =
              execItems.length > 0 && execItems.every((i) => selectedIds.has(i.id));
            const someChecked = execItems.some((i) => selectedIds.has(i.id));

            return (
              <section key={thing.id} className="glass-card rounded-2xl overflow-hidden">
                {/* 分组头 */}
                <div className="px-4 py-3 flex items-center justify-between gap-3 border-b border-[var(--glass-border-subtle)]">
                  <div className="flex items-center gap-2.5 min-w-0">
                    <button
                      type="button"
                      onClick={() =>
                        setCollapsed((prev) => ({ ...prev, [thing.id]: !prev[thing.id] }))
                      }
                      aria-label="折叠或展开分组"
                      className="text-[var(--text-muted)] hover:text-[var(--text-primary)] cursor-pointer"
                    >
                      {isCollapsed ? (
                        <ChevronRight className="w-4 h-4" />
                      ) : (
                        <ChevronDown className="w-4 h-4" />
                      )}
                    </button>

                    {execItems.length > 0 && (
                      <button
                        type="button"
                        onClick={() => onToggleThing(thing)}
                        aria-label={`全选或取消 ${thing.title}`}
                        className={`w-4.5 h-4.5 rounded-md border flex items-center justify-center cursor-pointer transition-colors ${
                          allChecked || someChecked
                            ? "bg-[var(--accent-blue)] border-[var(--accent-blue)] text-white"
                            : "border-[var(--text-muted)]/45 bg-transparent"
                        }`}
                      >
                        {allChecked && <Check className="w-3 h-3 stroke-[3]" />}
                        {!allChecked && someChecked && (
                          <span className="w-2 h-0.5 bg-white rounded-full" />
                        )}
                      </button>
                    )}

                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="text-sm font-semibold text-[var(--text-primary)] truncate">
                          {thing.title}
                        </span>
                        <span className="text-[11px] text-[var(--text-muted)]">
                          {formatAge(thing.age_days)} · {thing.activity_source}
                        </span>
                      </div>
                      <div className="text-[11px] text-[var(--text-muted)] mono truncate">
                        {thing.path}
                      </div>
                    </div>
                  </div>

                  <div className="text-right shrink-0">
                    <div className="text-sm font-bold num text-[var(--text-primary)]">
                      {formatBytes(thingReclaimable(thing, allCovered))}
                    </div>
                    <div className="text-[11px] text-[var(--text-muted)] num">
                      占用 {formatBytes(thing.bytes)}
                    </div>
                  </div>
                </div>

                {/* 条目列表 */}
                {!isCollapsed && (
                  <div className="p-2.5 space-y-1.5">
                    {thing.items.map((item) => {
                      const meta = tierMeta(item.tier);
                      const executable = isExecutableItem(item);
                      const isCoveredBySelectedCombo = selectedCovered.has(item.id);
                      const isCombo = item.action.kind === "compound";
                      const checked = selectedIds.has(item.id) && !isCoveredBySelectedCombo;
                      const isActive = activeItemId === item.id;
                      const hasSharedWarning = item.warnings.some(
                        (w) => w.includes("硬链接") || w.includes("共享")
                      );

                      return (
                        <div
                          key={item.id}
                          onClick={() => onInspect(thing, item)}
                          className={`rounded-xl px-3.5 py-2.5 flex items-start justify-between gap-3 cursor-pointer transition-all ${
                            isCombo
                              ? "combo-highlight"
                              : isActive
                                ? "glass-pill-active"
                                : "hover:bg-[var(--glass-inset)] border border-transparent"
                          } ${isCoveredBySelectedCombo ? "opacity-60" : ""}`}
                        >
                          <div className="flex items-start gap-3 min-w-0">
                            <button
                              type="button"
                              disabled={!executable || isCoveredBySelectedCombo}
                              onClick={(e) => {
                                e.stopPropagation();
                                onToggleItem(item);
                              }}
                              aria-label={`选择 ${item.label}`}
                              className={`mt-0.5 w-4.5 h-4.5 rounded-md border flex items-center justify-center shrink-0 transition-colors ${
                                !executable || isCoveredBySelectedCombo
                                  ? "border-[var(--text-muted)]/25 bg-[var(--glass-inset)] cursor-not-allowed"
                                  : checked
                                    ? "bg-[var(--accent-blue)] border-[var(--accent-blue)] text-white cursor-pointer"
                                    : "border-[var(--text-muted)]/45 bg-transparent cursor-pointer hover:border-[var(--accent-blue)]"
                              }`}
                            >
                              {checked && <Check className="w-3 h-3 stroke-[3]" />}
                            </button>

                            <div className="min-w-0 space-y-1">
                              <div className="flex flex-wrap items-center gap-1.5">
                                {isCombo && (
                                  <span className="badge badge-amber">
                                    <Link2 className="w-3 h-3" />
                                    硬链接联组
                                  </span>
                                )}
                                <span className="text-[13px] font-medium text-[var(--text-primary)]">
                                  {item.label}
                                </span>
                                <span className={`badge badge-${meta.tone}`}>{meta.label}</span>
                                {isCoveredBySelectedCombo && (
                                  <span className="badge badge-neutral">已并入组合</span>
                                )}
                              </div>

                              <p className="text-xs text-[var(--text-secondary)] leading-relaxed line-clamp-2">
                                {item.reason}
                              </p>

                              {hasSharedWarning && (
                                <div className="text-[11px] text-[var(--accent-amber)] flex items-center gap-1">
                                  <AlertTriangle className="w-3 h-3 shrink-0" />
                                  <span className="truncate">
                                    {item.warnings.find(
                                      (w) => w.includes("硬链接") || w.includes("共享")
                                    )}
                                  </span>
                                </div>
                              )}
                            </div>
                          </div>

                          <div className="flex items-center gap-2.5 shrink-0">
                            <div className="text-right">
                              <div
                                className={`text-sm font-semibold num ${
                                  item.tier === "guide"
                                    ? "text-[var(--text-muted)]"
                                    : "text-[var(--text-primary)]"
                                }`}
                              >
                                {item.tier === "guide"
                                  ? `${formatBytes(item.bytes)} (占用)`
                                  : `${formatBytes(item.estimate)}${
                                      item.estimate_is_lower_bound ? "+" : ""
                                    }`}
                              </div>
                              {item.restore && (
                                <div className="text-[10px] text-[var(--text-muted)] mono max-w-[160px] truncate">
                                  恢复：{item.restore}
                                </div>
                              )}
                            </div>
                            <Info className="w-3.5 h-3.5 text-[var(--text-muted)]" />
                          </div>
                        </div>
                      );
                    })}
                  </div>
                )}
              </section>
            );
          })}
        </div>
      )}
    </div>
  );
}
