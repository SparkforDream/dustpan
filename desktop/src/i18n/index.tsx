import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";

export type LocalePref = "auto" | "zh-CN" | "en-US";
export type ResolvedLocale = "zh-CN" | "en-US";

const STORAGE_KEY = "dustpan-locale";

const ZH_CN: Record<string, string> = {
  // Navigation & Global
  "nav.overview": "总览",
  "nav.projects": "项目缓存",
  "nav.caches": "开发缓存",
  "nav.vhdx": "虚拟磁盘",
  "nav.agent": "Agent 与 IDE",
  "nav.temp": "临时文件",
  "nav.media": "渲染与模型",
  "nav.worktrees": "Worktrees",
  "nav.browser": "浏览器",
  "nav.heavy": "大户透视",
  "nav.duplicates": "重复大文件",
  "nav.journal": "回血与记录",
  "nav.settings": "设置与扩展",
  "nav.group.analyze": "扫描分类",
  "nav.group.explore": "透视与去重",
  "nav.group.manage": "记录与扩展",
  "action.rescan": "重新扫描",
  "action.scanning": "扫描中…",
  "action.clean_selected": "清理所选",
  "action.select_recommended": "勾选建议项",
  "action.clear_selection": "清空勾选",
  "action.open_explorer": "定位",
  "action.copy": "复制",
  "action.copied": "已复制",
  "action.refresh": "刷新",
  "action.save": "保存",
  "action.cancel": "取消",
  "action.search_placeholder": "搜索规则、路径或命令 (Ctrl+K)…",
  "status.selected_summary": "已选 {count} 项 · 预计释放 {size}",
  "status.guardrail": "安全护栏已启用",

  // Heavyweights Page (v0.7)
  "heavy.title": "规则外大户透视",
  "heavy.subtitle": "只读钻取任意根目录下未命中内置规则但占用空间巨大的文件夹与文件，支持热力树图钻取与一键转为 rules.d 规则草稿。",
  "heavy.root_label": "扫描根目录",
  "heavy.min_mb": "最小阈值 (MB)",
  "heavy.run": "开始透视",
  "heavy.running": "正在计算空间分布…",
  "heavy.treemap_title": "交互式目录热力树图（点击目录继续下钻）",
  "heavy.top_dirs": "规则外 Top 大目录",
  "heavy.top_files": "规则外 Top 大文件",
  "heavy.draft_rule": "生成规则草稿",
  "heavy.drafted_ok": "已写入 rules.d/{file}（默认不预选）",
  "heavy.total_uncovered": "规则外总占用",
  "heavy.excluded_covered": "已自动跳过内置规则目录",
  "heavy.skipped_cloud": "已跳过云占位符（防回拉）",
  "heavy.empty": "选择目录并点击「开始透视」，找出内置规则之外的未知大户。",
  "heavy.breadcrumb_root": "根目录",

  // Duplicates Page (v0.7)
  "dupes.title": "跨目录重复大文件",
  "dupes.subtitle": "同体积分组 → 首尾 64KB 抽样 → 全量 SHA-256 精确校验。自动跳过云占位符与硬链接，绝不默认预选。",
  "dupes.min_mb": "最小文件体积 (MB)",
  "dupes.run": "开始三段式去重",
  "dupes.running": "正在进行三段式哈希校验…",
  "dupes.groups": "重复组数",
  "dupes.wasted": "可释放冗余",
  "dupes.scanned": "已检文件",
  "dupes.keep_badge": "推荐保留（最新）",
  "dupes.copy_badge": "冗余副本",
  "dupes.trash_selected": "将勾选的 {count} 个副本移入回收站",
  "dupes.empty": "点击「开始三段式去重」，在已配置的扫描根下查找完全相同的大权重/归档/安装包副本。",
  "dupes.none_found": "当前阈值下未发现重复大文件。",
  "dupes.warn_all_selected": "注意：您勾选了该组的全部副本，请至少保留 1 份。",

  // Locks (v0.7)
  "locks.probe_btn": "探测占锁进程",
  "locks.probing": "正在调用 Win32 探测…",
  "locks.none": "当前未检测到占用该路径的外部进程。",
  "locks.title": "Win32 占锁进程定位",

  // Reclaim Analytics (v0.8)
  "analytics.title": "空间回血成就总览",
  "analytics.total_freed": "累计释放空间",
  "analytics.total_runs": "累计清理批次",
  "analytics.total_items": "清理成功项数",
  "analytics.recycled_ratio": "安全进回收站",
  "analytics.daily_trend": "近期释放趋势",
  "analytics.by_category": "按语义大类分布",
  "analytics.milestones": "回血里程碑",
  "analytics.milestone.spark-1gb": "初露锋芒 · 1 GB",
  "analytics.milestone.hunter-10gb": "空间猎手 · 10 GB",
  "analytics.milestone.savior-50gb": "磁盘救星 · 50 GB",
  "analytics.milestone.master-100gb": "百G宗师 · 100 GB",
  "analytics.unlocked": "已解锁",

  // Settings v0.8 / v0.9 / v1.0
  "settings.lang.title": "界面语言（中 / 英双语）",
  "settings.lang.desc": "默认跟随系统语言，可随时无刷新切换中文或 English。",
  "settings.lang.auto": "跟随系统",
  "settings.sentinel.title": "可选磁盘水位哨兵（默认关闭）",
  "settings.sentinel.desc": "通过 Windows 任务计划程序每周静默只读体检，绝不常驻后台、绝不自动删除，仅超阈值发克制 Toast 提醒。",
  "settings.sentinel.enable": "启用每周只读定时体检",
  "settings.sentinel.min_free": "低余量提醒阈值 (GB)",
  "settings.sentinel.weekly_growth": "单周暴涨阈值 (GB)",
  "settings.sentinel.check_now": "立即只读试跑",
  "settings.sentinel.save": "保存并同步任务计划",
  "settings.overrides.title": "内置规则可覆写层（dustpan-config/v1）",
  "settings.overrides.desc": "通过 overrides.toml 禁用任意内置规则、覆写沉睡天数或追加受安全护栏保护的额外缓存目录。",
  "settings.overrides.open": "用记事本打开",
  "settings.overrides.save": "保存覆写配置",
  "settings.plugins.title": "L2 只读插件中心（plugin-api/v1）",
  "settings.plugins.desc": "支持任意语言 Stdio JSON 只读发现插件：默认关闭、默认不预选、强制 CREATE_NO_WINDOW 与 5s 超时，所有路径受宿主安全护栏审查。",
  "settings.plugins.import": "导入插件目录",
  "settings.plugins.open_dir": "打开 plugins/",
  "settings.plugins.test": "试跑",
  "settings.plugins.empty": "尚未安装 L2 插件。可将仓库 examples/plugins/sample-stale-logs 目录导入体验。",
};

const EN_US: Record<string, string> = {
  // Navigation & Global
  "nav.overview": "Overview",
  "nav.projects": "Projects",
  "nav.caches": "Dev Caches",
  "nav.vhdx": "Virtual Disks",
  "nav.agent": "Agents & IDEs",
  "nav.temp": "Temp Files",
  "nav.media": "Media & Models",
  "nav.worktrees": "Worktrees",
  "nav.browser": "Browsers",
  "nav.heavy": "Heavyweights",
  "nav.duplicates": "Duplicates",
  "nav.journal": "Reclaim & Log",
  "nav.settings": "Settings & Plugins",
  "nav.group.analyze": "Categories",
  "nav.group.explore": "Explore & Dedupe",
  "nav.group.manage": "History & Extensions",
  "action.rescan": "Rescan",
  "action.scanning": "Scanning…",
  "action.clean_selected": "Clean Selected",
  "action.select_recommended": "Select Recommended",
  "action.clear_selection": "Clear Selection",
  "action.open_explorer": "Reveal",
  "action.copy": "Copy",
  "action.copied": "Copied",
  "action.refresh": "Refresh",
  "action.save": "Save",
  "action.cancel": "Cancel",
  "action.search_placeholder": "Search rules, paths, or commands (Ctrl+K)…",
  "status.selected_summary": "{count} selected · est. {size}",
  "status.guardrail": "Guardrails Active",

  // Heavyweights Page (v0.7)
  "heavy.title": "Uncovered Heavyweights",
  "heavy.subtitle": "Read-only drilldown into large folders and files outside built-in rules, with interactive TreeMap and one-click rules.d draft generation.",
  "heavy.root_label": "Target Root",
  "heavy.min_mb": "Min Size (MB)",
  "heavy.run": "Inspect Space",
  "heavy.running": "Calculating directory layout…",
  "heavy.treemap_title": "Interactive Space TreeMap (click a folder to drill down)",
  "heavy.top_dirs": "Top Uncovered Directories",
  "heavy.top_files": "Top Uncovered Files",
  "heavy.draft_rule": "Draft Rule Pack",
  "heavy.drafted_ok": "Saved to rules.d/{file} (never preselected)",
  "heavy.total_uncovered": "Total Uncovered",
  "heavy.excluded_covered": "Skipped Built-in Rule Dirs",
  "heavy.skipped_cloud": "Skipped Cloud Placeholders",
  "heavy.empty": "Pick a folder and click \"Inspect Space\" to uncover unknown disk hogs.",
  "heavy.breadcrumb_root": "Root",

  // Duplicates Page (v0.7)
  "dupes.title": "Cross-Directory Duplicate Files",
  "dupes.subtitle": "Size grouping → 64KB head/tail sample → exact full SHA-256 verification. Skips cloud placeholders & hardlinks; never preselected.",
  "dupes.min_mb": "Min File Size (MB)",
  "dupes.run": "Scan Duplicates",
  "dupes.running": "Running 3-stage SHA-256 verification…",
  "dupes.groups": "Duplicate Groups",
  "dupes.wasted": "Potential Reclaim",
  "dupes.scanned": "Files Scanned",
  "dupes.keep_badge": "Keep (Newest)",
  "dupes.copy_badge": "Duplicate Copy",
  "dupes.trash_selected": "Move {count} Selected Copies to Recycle Bin",
  "dupes.empty": "Click \"Scan Duplicates\" to find identical large model weights, archives, or installers across roots.",
  "dupes.none_found": "No duplicate large files found above the current threshold.",
  "dupes.warn_all_selected": "Warning: all copies in this group are selected. Keep at least 1 copy.",

  // Locks (v0.7)
  "locks.probe_btn": "Inspect Locking Processes",
  "locks.probing": "Querying Win32 handles…",
  "locks.none": "No external process is currently locking this path.",
  "locks.title": "Win32 Locking Processes",

  // Reclaim Analytics (v0.8)
  "analytics.title": "Reclaimed Space Achievements",
  "analytics.total_freed": "Lifetime Reclaimed",
  "analytics.total_runs": "Cleanup Runs",
  "analytics.total_items": "Items Cleaned",
  "analytics.recycled_ratio": "Sent to Recycle Bin",
  "analytics.daily_trend": "Recent Cleanup Trend",
  "analytics.by_category": "By Category",
  "analytics.milestones": "Milestones",
  "analytics.milestone.spark-1gb": "First Spark · 1 GB",
  "analytics.milestone.hunter-10gb": "Space Hunter · 10 GB",
  "analytics.milestone.savior-50gb": "Disk Savior · 50 GB",
  "analytics.milestone.master-100gb": "100 GB Master",
  "analytics.unlocked": "Unlocked",

  // Settings v0.8 / v0.9 / v1.0
  "settings.lang.title": "Display Language (ZH / EN)",
  "settings.lang.desc": "Follows system language by default; switch between Simplified Chinese and English instantly.",
  "settings.lang.auto": "System Default",
  "settings.sentinel.title": "Optional Disk Watermark Sentinel (Off by Default)",
  "settings.sentinel.desc": "Uses Windows Task Scheduler for a weekly read-only check. Zero resident daemon, never auto-deletes, sends one subtle Toast only when thresholds trigger.",
  "settings.sentinel.enable": "Enable Weekly Read-Only Check",
  "settings.sentinel.min_free": "Low Free Space Alert (GB)",
  "settings.sentinel.weekly_growth": "Weekly Growth Alert (GB)",
  "settings.sentinel.check_now": "Run Read-Only Check Now",
  "settings.sentinel.save": "Save & Sync Task Scheduler",
  "settings.overrides.title": "Built-in Rule Override Layer (dustpan-config/v1)",
  "settings.overrides.desc": "Disable any built-in rule, tune stale thresholds, or append guarded extra cache paths via overrides.toml without recompiling.",
  "settings.overrides.open": "Open in Notepad",
  "settings.overrides.save": "Save Overrides",
  "settings.plugins.title": "L2 Discovery-Only Plugin Hub (plugin-api/v1)",
  "settings.plugins.desc": "Language-agnostic Stdio JSON plugins: disabled by default, never preselected, CREATE_NO_WINDOW + 5s timeout, all paths vetted by host guardrails.",
  "settings.plugins.import": "Import Plugin Folder",
  "settings.plugins.open_dir": "Open plugins/",
  "settings.plugins.test": "Dry Test",
  "settings.plugins.empty": "No L2 plugins installed yet. Import examples/plugins/sample-stale-logs to try plugin-api/v1.",
};

const DICTS: Record<ResolvedLocale, Record<string, string>> = {
  "zh-CN": ZH_CN,
  "en-US": EN_US,
};

function detectSystemLocale(): ResolvedLocale {
  if (typeof navigator !== "undefined") {
    const lang = (navigator.language || "").toLowerCase();
    if (lang.startsWith("zh")) return "zh-CN";
  }
  return "en-US";
}

function loadSavedLocalePref(): LocalePref {
  try {
    const v = localStorage.getItem(STORAGE_KEY);
    if (v === "auto" || v === "zh-CN" || v === "en-US") return v;
  } catch {
    /* ignore */
  }
  return "auto";
}

interface I18nContextValue {
  pref: LocalePref;
  locale: ResolvedLocale;
  setPref: (next: LocalePref) => void;
  t: (key: string, vars?: Record<string, string | number>) => string;
  isEn: boolean;
}

const I18nContext = createContext<I18nContextValue>({
  pref: "auto",
  locale: "zh-CN",
  setPref: () => {},
  t: (k) => ZH_CN[k] ?? k,
  isEn: false,
});

export function I18nProvider({ children }: { children: ReactNode }) {
  const [pref, setPrefState] = useState<LocalePref>(loadSavedLocalePref);

  const locale: ResolvedLocale = useMemo(
    () => (pref === "auto" ? detectSystemLocale() : pref),
    [pref]
  );

  useEffect(() => {
    document.documentElement.lang = locale;
  }, [locale]);

  const setPref = useCallback((next: LocalePref) => {
    setPrefState(next);
    try {
      localStorage.setItem(STORAGE_KEY, next);
    } catch {
      /* ignore */
    }
  }, []);

  const t = useCallback(
    (key: string, vars?: Record<string, string | number>) => {
      let text = DICTS[locale][key] ?? ZH_CN[key] ?? key;
      if (vars) {
        for (const [k, v] of Object.entries(vars)) {
          text = text.replace(new RegExp(`\\{${k}\\}`, "g"), String(v));
        }
      }
      return text;
    },
    [locale]
  );

  const value = useMemo<I18nContextValue>(
    () => ({ pref, locale, setPref, t, isEn: locale === "en-US" }),
    [pref, locale, setPref, t]
  );

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nContextValue {
  return useContext(I18nContext);
}
