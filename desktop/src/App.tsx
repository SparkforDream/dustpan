import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Bookmark,
  Bot,
  Box,
  Check,
  ChevronDown,
  Copy,
  CopyCheck,
  Film,
  Folder,
  FolderGit2,
  Globe,
  GlobeLock,
  HardDrive,
  History,
  Layers,
  LayoutDashboard,
  Loader2,
  Minus,
  Moon,
  Radar,
  RefreshCw,
  RotateCcw,
  Search,
  Settings,
  ShieldCheck,
  Square,
  Sun,
  Trash2,
  X,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  checkLatestRelease,
  getDefaultRoots,
  getLastScanDiff,
  getRuntimeInfo,
  getScanHistory,
  getVolumeUsage,
  isTauriRuntime,
  loadJournal,
  openCustomRulesFile,
  openRecycleBin,
  previewPlan,
  runScan,
  subscribeScanProgress,
} from "./api/engine";
import { CommandPalette } from "./components/CommandPalette";
import { EvidenceDrawer } from "./components/EvidenceDrawer";
import { PlanExecuteModal } from "./components/PlanExecuteModal";
import { ScanLaunchView } from "./components/ScanLaunchView";
import { VhdxCompactModal } from "./components/VhdxCompactModal";
import {
  buildSanitizedAuditMarkdown,
  downloadMarkdownFile,
} from "./utils/exportReport";
import { APP_NAME, PROTECTED_GUARDRAILS } from "./config/brand";
import { PREVIEW_REPORT } from "./data/demoReport";
import { useSmoothProgress } from "./hooks/useSmoothProgress";
import { useI18n } from "./i18n";
import { CategoryPage } from "./pages/CategoryPage";
import { DuplicatesPage } from "./pages/DuplicatesPage";
import { HeavyPage } from "./pages/HeavyPage";
import { JournalPage } from "./pages/JournalPage";
import { OverviewPage } from "./pages/OverviewPage";
import { SettingsPage } from "./pages/SettingsPage";
import type {
  ColorSchemePref,
  ExportedConfig,
  JournalEntry,
  NavSection,
  Outcome,
  PlanPreview,
  ReclaimItem,
  ReleaseCheckResult,
  Report,
  RuntimeInfo,
  ScanDiff,
  ScanPreset,
  ScanProgress,
  ScanRequest,
  SnapshotPoint,
  Thing,
  VolumeUsage,
} from "./types";
import {
  collectCoveredIds,
  computeReportStats,
  formatBytes,
  isExecutableItem,
  sectionForKind,
  thingReclaimable,
} from "./utils/format";

const CATEGORY_META: Record<
  Exclude<NavSection, "overview" | "heavy" | "duplicates" | "journal" | "settings">,
  { title: string; description: string; icon: typeof Box }
> = {
  projects: {
    title: "项目缓存",
    description: "沉睡项目的构建产物与依赖目录，源码与 .git 始终受保护；孤儿虚拟环境需手动确认。",
    icon: Box,
  },
  agent: {
    title: "Agent 与 IDE",
    description: "Claude Code、Codex、Cursor、VS Code、Windsurf、Trae 等缓存与更新备份，配置、会话与凭据自动隔离。",
    icon: Bot,
  },
  temp: {
    title: "临时文件",
    description: "系统 Temp 下的精确重复副本、安装包与长期未访问文件，占用中文件自动跳过。",
    icon: Trash2,
  },
  caches: {
    title: "开发缓存",
    description: "全局包管理器缓存（含 Conda / Gradle / Maven / Go Mod）与同卷 NTFS 硬链接共享核算。",
    icon: Layers,
  },
  vhdx: {
    title: "虚拟磁盘",
    description: "WSL2 与 Docker Desktop 动态虚拟磁盘 (.vhdx) 占用体检，仅只读指引与一键复制瘦身命令。",
    icon: HardDrive,
  },
  media: {
    title: "渲染与模型",
    description: "AI 视频渲染中间帧（按成片帧数核验）与本地大模型权重，权重默认不预选。",
    icon: Film,
  },
  worktrees: {
    title: "Worktrees",
    description: "孤立或已合并的 Git 工作树；含未提交改动时自动保存快照后清理。",
    icon: FolderGit2,
  },
  browser: {
    title: "浏览器",
    description: "浏览器关闭时可清理历史记录白名单表，书签、密码、银行卡与 Cookie 永不触碰。",
    icon: GlobeLock,
  },
};

const NAV_CATEGORIES: Array<
  Exclude<NavSection, "overview" | "heavy" | "duplicates" | "journal" | "settings">
> = [
  "projects",
  "caches",
  "vhdx",
  "agent",
  "temp",
  "media",
  "worktrees",
  "browser",
];

const EXCLUDE_STORAGE_KEY = "dustpan-exclude-paths";
const CUSTOM_MODELS_STORAGE_KEY = "dustpan-custom-model-dirs";
const PRESETS_STORAGE_KEY = "dustpan-scan-presets";

const BUILTIN_PRESETS: ScanPreset[] = [
  {
    id: "builtin-agent",
    name: "AI Agent 专项体检",
    builtin: true,
    roots: [],
    include_caches: true,
    include_models: true,
    include_frames: false,
    include_browser: false,
    include_worktrees: true,
    include_temp: false,
    include_vhdx: true,
    include_agent_home: true,
  },
  {
    id: "builtin-full",
    name: "全域开发大扫除",
    builtin: true,
    roots: [],
    include_caches: true,
    include_models: true,
    include_frames: true,
    include_browser: true,
    include_worktrees: true,
    include_temp: true,
    include_vhdx: true,
    include_agent_home: true,
  },
  {
    id: "builtin-vhdx-models",
    name: "仅查虚拟盘与模型仓",
    builtin: true,
    roots: [],
    include_caches: false,
    include_models: true,
    include_frames: false,
    include_browser: false,
    include_worktrees: false,
    include_temp: false,
    include_vhdx: true,
    include_agent_home: false,
  },
];

function loadSavedPresets(): ScanPreset[] {
  try {
    const raw = localStorage.getItem(PRESETS_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) return parsed;
  } catch {
    /* ignore */
  }
  return [];
}

function loadSavedStringList(key: string): string[] {
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      return parsed.filter((x): x is string => typeof x === "string" && x.trim().length > 0);
    }
  } catch {
    /* ignore */
  }
  return [];
}

function loadSavedExcludes(): string[] {
  return loadSavedStringList(EXCLUDE_STORAGE_KEY);
}

function loadSavedModelDirs(): string[] {
  return loadSavedStringList(CUSTOM_MODELS_STORAGE_KEY);
}

function normMatchPath(p: string): string {
  return p.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
}

function pathMatchesExclude(target: string, exclude: string): boolean {
  const t = normMatchPath(target);
  const e = normMatchPath(exclude);
  if (!t || !e) return false;
  return t === e || (t.startsWith(e) && t[e.length] === "\\");
}

const DEFAULT_SCAN_REQ: ScanRequest = {
  roots: ["D:\\projects"],
  include_caches: true,
  include_models: true,
  include_frames: true,
  include_browser: true,
  include_worktrees: true,
  include_temp: true,
  include_vhdx: true,
  include_agent_home: true,
  combo_min_gain: 1_000_000_000,
  exclude_paths: [],
  custom_model_dirs: [],
};

function BrandMark() {
  return (
    <svg
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      className="shrink-0"
    >
      <defs>
        <linearGradient id="lg-brand-bg" x1="2" y1="2" x2="22" y2="22" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#60a5fa" stopOpacity="0.95" />
          <stop offset="100%" stopColor="#2563eb" stopOpacity="0.88" />
        </linearGradient>
        <linearGradient id="lg-brand-shine" x1="4" y1="3" x2="18" y2="17" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#ffffff" stopOpacity="0.65" />
          <stop offset="100%" stopColor="#ffffff" stopOpacity="0.06" />
        </linearGradient>
      </defs>
      <rect x="2" y="2" width="20" height="20" rx="6.5" fill="url(#lg-brand-bg)" />
      <rect
        x="2.5"
        y="2.5"
        width="19"
        height="19"
        rx="6"
        stroke="url(#lg-brand-shine)"
        strokeWidth="1"
      />
      <path
        d="M7.5 14.5C7.5 11.4 9.6 8.5 12 7C14.4 8.5 16.5 11.4 16.5 14.5C16.5 16.4 14.5 17.6 12 17.6C9.5 17.6 7.5 16.4 7.5 14.5Z"
        fill="#ffffff"
        fillOpacity="0.92"
      />
      <path
        d="M10.2 14.4C10.2 13.1 11 11.9 12 11.1C13 11.9 13.8 13.1 13.8 14.4"
        stroke="#2563eb"
        strokeWidth="1.4"
        strokeLinecap="round"
        strokeOpacity="0.65"
      />
    </svg>
  );
}

function getInitialTheme(): ColorSchemePref {
  try {
    const saved = localStorage.getItem("color-scheme");
    if (saved === "light" || saved === "dark") return saved;
  } catch {
    /* ignore */
  }
  return "system";
}

function applyTheme(pref: ColorSchemePref) {
  const meta = document.querySelector<HTMLMetaElement>('meta[name="color-scheme"]');
  if (meta) {
    meta.content = pref === "system" ? "light dark" : pref;
  }
  try {
    if (pref === "system") {
      localStorage.removeItem("color-scheme");
    } else {
      localStorage.setItem("color-scheme", pref);
    }
  } catch {
    /* ignore */
  }
}

export default function App() {
  const nativeMode = isTauriRuntime();
  const { locale, setPref, t, isEn } = useI18n();
  const [theme, setTheme] = useState<ColorSchemePref>(getInitialTheme);
  const [scanReq, setScanReq] = useState<ScanRequest>(() => ({
    ...DEFAULT_SCAN_REQ,
    exclude_paths: loadSavedExcludes(),
    custom_model_dirs: loadSavedModelDirs(),
  }));
  const [runtimeInfo, setRuntimeInfo] = useState<RuntimeInfo | null>(null);
  const [lastScanMs, setLastScanMs] = useState<number | null>(null);
  const [scanDiff, setScanDiff] = useState<ScanDiff | null>(null);
  const [scanHistory, setScanHistory] = useState<SnapshotPoint[]>([]);
  const [volumes, setVolumes] = useState<VolumeUsage[]>([]);
  const [customPresets, setCustomPresets] = useState<ScanPreset[]>(loadSavedPresets);
  const [presetMenuOpen, setPresetMenuOpen] = useState(false);
  const presetRef = useRef<HTMLDivElement>(null);
  const [cmdOpen, setCmdOpen] = useState(false);
  const [vhdxCompactTarget, setVhdxCompactTarget] = useState<{
    path: string;
    title: string;
  } | null>(null);
  const [report, setReport] = useState<Report | null>(() =>
    nativeMode ? null : PREVIEW_REPORT
  );
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => {
    if (nativeMode) return new Set<string>();
    const s = new Set<string>();
    for (const t of PREVIEW_REPORT.things) {
      for (const it of t.items) {
        if (it.preselected && isExecutableItem(it)) s.add(it.id);
      }
    }
    return s;
  });
  const [section, setSection] = useState<NavSection>("overview");
  const [inspected, setInspected] = useState<{ thing: Thing; item: ReclaimItem } | null>(null);
  const [scanning, setScanning] = useState(false);
  const [scanFinishing, setScanFinishing] = useState(false);
  const [scanProgress, setScanProgress] = useState<ScanProgress | null>(null);
  const smoothScanPct = useSmoothProgress(scanning, scanFinishing, scanProgress);
  const [scanError, setScanError] = useState<string | null>(null);
  const [journal, setJournal] = useState<JournalEntry[]>([]);
  const [preview, setPreview] = useState<PlanPreview | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [shieldOpen, setShieldOpen] = useState(false);
  const [isMaximized, setIsMaximized] = useState(false);
  const [availableUpdate, setAvailableUpdate] = useState<ReleaseCheckResult | null>(null);
  const shieldRef = useRef<HTMLDivElement>(null);

  // 启动 3 秒后静默检查一次新版本（仅在有更新时顶栏亮起温和提示，绝不弹窗打扰）
  useEffect(() => {
    if (!nativeMode) return;
    let enabled = true;
    try {
      if (localStorage.getItem("dustpan-auto-check-update") === "false") {
        enabled = false;
      }
    } catch {
      /* ignore */
    }
    if (!enabled) return;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void checkLatestRelease(runtimeInfo?.version ?? "1.0.0")
        .then((res) => {
          if (!cancelled && res.hasUpdate) {
            setAvailableUpdate(res);
          }
        })
        .catch(() => {
          /* 离线或限流时静默忽略 */
        });
    }, 3000);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [nativeMode, runtimeInfo?.version]);

  const handleThemeChange = useCallback((pref: ColorSchemePref) => {
    setTheme(pref);
    applyTheme(pref);
  }, []);

  const quickToggleTheme = () => {
    if (theme === "system") {
      const prefersDark = window.matchMedia("(prefers-color-scheme: dark)").matches;
      handleThemeChange(prefersDark ? "light" : "dark");
    } else {
      handleThemeChange(theme === "dark" ? "light" : "dark");
    }
  };

  useEffect(() => {
    if (!nativeMode) return;
    const win = getCurrentWindow();
    let unlisten: (() => void) | undefined;
    win.isMaximized().then(setIsMaximized).catch(() => {});
    win
      .onResized(() => {
        win.isMaximized().then(setIsMaximized).catch(() => {});
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      unlisten?.();
    };
  }, [nativeMode]);

  useEffect(() => {
    const onGlobalKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setCmdOpen((v) => !v);
      }
    };
    window.addEventListener("keydown", onGlobalKey);
    return () => window.removeEventListener("keydown", onGlobalKey);
  }, []);

  useEffect(() => {
    if (!shieldOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (shieldRef.current && !shieldRef.current.contains(e.target as Node)) {
        setShieldOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setShieldOpen(false);
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [shieldOpen]);

  const selectPreselectedFromReport = useCallback((rep: Report) => {
    const next = new Set<string>();
    for (const t of rep.things) {
      for (const it of t.items) {
        if (it.preselected && isExecutableItem(it)) next.add(it.id);
      }
    }
    setSelectedIds(next);
  }, []);

  const handleChangeScanReq = useCallback((next: ScanRequest) => {
    setScanReq(next);
    try {
      localStorage.setItem(EXCLUDE_STORAGE_KEY, JSON.stringify(next.exclude_paths));
      localStorage.setItem(
        CUSTOM_MODELS_STORAGE_KEY,
        JSON.stringify(next.custom_model_dirs)
      );
    } catch {
      /* ignore */
    }
  }, []);

  const handleExcludePath = useCallback(
    (rawPath: string) => {
      const clean = rawPath.trim();
      if (!clean) return;
      setScanReq((prev) => {
        const exists = prev.exclude_paths.some(
          (p) => normMatchPath(p) === normMatchPath(clean)
        );
        const nextExcludes = exists ? prev.exclude_paths : [...prev.exclude_paths, clean];
        try {
          localStorage.setItem(EXCLUDE_STORAGE_KEY, JSON.stringify(nextExcludes));
        } catch {
          /* ignore */
        }
        return { ...prev, exclude_paths: nextExcludes };
      });
      setReport((prev) => {
        if (!prev) return prev;
        const removedItemIds = new Set<string>();
        const nextThings = prev.things
          .filter((t) => {
            if (pathMatchesExclude(t.path, clean)) {
              for (const it of t.items) removedItemIds.add(it.id);
              return false;
            }
            return true;
          })
          .map((t) => {
            const keptItems = t.items.filter((it) => {
              if (it.path && pathMatchesExclude(it.path, clean)) {
                removedItemIds.add(it.id);
                return false;
              }
              return true;
            });
            return keptItems.length === t.items.length ? t : { ...t, items: keptItems };
          })
          .filter((t) => t.items.length > 0);
        if (removedItemIds.size > 0) {
          setSelectedIds((sel) => {
            const nextSel = new Set(sel);
            for (const id of removedItemIds) nextSel.delete(id);
            return nextSel;
          });
        }
        return { ...prev, things: nextThings };
      });
      setInspected((cur) => {
        if (!cur) return null;
        if (
          pathMatchesExclude(cur.thing.path, clean) ||
          (cur.item.path && pathMatchesExclude(cur.item.path, clean))
        ) {
          return null;
        }
        return cur;
      });
    },
    []
  );

  const refreshJournal = useCallback(async () => {
    try {
      const entries = await loadJournal(80);
      setJournal(entries);
    } catch {
      /* ignore */
    }
  }, []);

  const refreshVolumes = useCallback(async () => {
    try {
      const list = await getVolumeUsage();
      setVolumes(list);
    } catch {
      /* ignore */
    }
  }, []);

  const handleExecCompleted = useCallback(
    (outcomes: Outcome[]) => {
      refreshJournal();
      void refreshVolumes();
      const doneIds = new Set(
        outcomes.filter((o) => o.status === "done").map((o) => o.item_id)
      );
      if (doneIds.size === 0) return;

      setReport((prev) => {
        if (!prev) return prev;
        const coveredByDone = new Set<string>(doneIds);
        for (const t of prev.things) {
          for (const it of t.items) {
            if (doneIds.has(it.id)) {
              for (const cid of it.covers) coveredByDone.add(cid);
              if (it.action.kind === "compound") {
                for (const mid of it.action.members) coveredByDone.add(mid);
              }
            }
          }
        }
        const nextThings = prev.things
          .map((t) => {
            const keptItems = t.items.filter((it) => !coveredByDone.has(it.id));
            return keptItems.length === t.items.length ? t : { ...t, items: keptItems };
          })
          .filter((t) => t.items.length > 0);
        return { ...prev, things: nextThings };
      });

      setSelectedIds((prev) => {
        const next = new Set(prev);
        for (const id of doneIds) next.delete(id);
        return next;
      });
      setInspected((cur) => (cur && doneIds.has(cur.item.id) ? null : cur));
    },
    [refreshJournal, refreshVolumes]
  );

  const triggerScan = useCallback(
    async (req: ScanRequest) => {
      setScanning(true);
      setScanFinishing(false);
      setScanError(null);
      setScanProgress({
        stage: "init",
        message: "准备扫描…",
        done_steps: 0,
        total_steps: 3,
        start_pct: 0,
        end_pct: 18,
      });
      const startedAt = performance.now();
      try {
        const rep = await runScan(req, (p) => setScanProgress(p));
        const clientElapsed = Math.max(1, Math.round(performance.now() - startedAt));
        setScanFinishing(true);
        await new Promise((r) => setTimeout(r, 220));
        setReport(rep);
        setLastScanMs(clientElapsed);
        selectPreselectedFromReport(rep);
        setInspected(null);
        getRuntimeInfo()
          .then((info) => {
            setRuntimeInfo(info);
            if (info.last_scan_ms != null) setLastScanMs(info.last_scan_ms);
          })
          .catch(() => {});
        getLastScanDiff()
          .then(setScanDiff)
          .catch(() => {});
        getScanHistory(14)
          .then(setScanHistory)
          .catch(() => {});
      } catch (e) {
        setScanError(String(e));
      } finally {
        setScanning(false);
        setScanFinishing(false);
        setScanProgress(null);
      }
    },
    [selectPreselectedFromReport]
  );

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    subscribeScanProgress((p) => setScanProgress(p)).then((fn) => {
      unlisten = fn;
    });
    refreshJournal();
    void refreshVolumes();
    getRuntimeInfo()
      .then(setRuntimeInfo)
      .catch(() => {});
    getScanHistory(14)
      .then(setScanHistory)
      .catch(() => {});
    if (nativeMode) {
      getDefaultRoots()
        .then((roots) => {
          if (roots.length > 0) {
            setScanReq((prev) => ({ ...prev, roots }));
          }
        })
        .catch(() => {});
    }
    return () => {
      unlisten?.();
    };
  }, [nativeMode, refreshJournal, refreshVolumes]);

  const stats = useMemo(
    () =>
      report
        ? computeReportStats(report, selectedIds)
        : {
            totalReclaimable: 0,
            preselectedBytes: 0,
            userDecisionBytes: 0,
            guideBytes: 0,
            selectedBytes: 0,
            selectedCount: 0,
            sharedTrappedHintCount: 0,
          },
    [report, selectedIds]
  );

  const sectionBytes = useMemo(() => {
    const map: Record<string, number> = {};
    for (const k of NAV_CATEGORIES) map[k] = 0;
    if (!report) return map;
    const covered = collectCoveredIds(report);
    for (const t of report.things) {
      const sec = sectionForKind(t.kind);
      const rec = thingReclaimable(t, covered);
      const guideOnly =
        rec === 0
          ? t.items
              .filter((it) => it.tier === "guide")
              .reduce((s, it) => s + it.bytes, 0)
          : 0;
      map[sec] = (map[sec] || 0) + (rec > 0 ? rec : guideOnly);
    }
    return map;
  }, [report]);

  const cumulativeFreedBytes = useMemo(
    () =>
      journal
        .filter((e) => e.status === "done")
        .reduce((sum, e) => sum + (Number.isFinite(e.freed) ? e.freed : 0), 0),
    [journal]
  );

  const allPresets = useMemo(
    () => [...BUILTIN_PRESETS, ...customPresets],
    [customPresets]
  );

  const handleSavePreset = useCallback(
    (name: string) => {
      const nextPreset: ScanPreset = {
        id: `custom-${Date.now()}`,
        name,
        roots: [...scanReq.roots],
        include_caches: scanReq.include_caches,
        include_models: scanReq.include_models,
        include_frames: scanReq.include_frames,
        include_browser: scanReq.include_browser,
        include_worktrees: scanReq.include_worktrees,
        include_temp: scanReq.include_temp,
        include_vhdx: scanReq.include_vhdx,
        include_agent_home: scanReq.include_agent_home,
      };
      setCustomPresets((prev) => {
        const next = [...prev, nextPreset];
        try {
          localStorage.setItem(PRESETS_STORAGE_KEY, JSON.stringify(next));
        } catch {
          /* ignore */
        }
        return next;
      });
    },
    [scanReq]
  );

  const handleDeletePreset = useCallback((id: string) => {
    setCustomPresets((prev) => {
      const next = prev.filter((p) => p.id !== id);
      try {
        localStorage.setItem(PRESETS_STORAGE_KEY, JSON.stringify(next));
      } catch {
        /* ignore */
      }
      return next;
    });
  }, []);

  const handleApplyPreset = useCallback(
    (preset: ScanPreset, runImmediately: boolean) => {
      const nextReq: ScanRequest = {
        ...scanReq,
        roots: preset.roots.length > 0 ? [...preset.roots] : scanReq.roots,
        include_caches: preset.include_caches,
        include_models: preset.include_models,
        include_frames: preset.include_frames,
        include_browser: preset.include_browser,
        include_worktrees: preset.include_worktrees,
        include_temp: preset.include_temp,
        include_vhdx: preset.include_vhdx,
        include_agent_home: preset.include_agent_home,
      };
      handleChangeScanReq(nextReq);
      if (runImmediately) {
        setSection("overview");
        setInspected(null);
        void triggerScan(nextReq);
      }
    },
    [scanReq, handleChangeScanReq, triggerScan]
  );

  const handleExportAudit = useCallback(() => {
    if (!report) return;
    const md = buildSanitizedAuditMarkdown(
      report,
      runtimeInfo,
      scanDiff,
      lastScanMs ?? runtimeInfo?.last_scan_ms ?? null
    );
    const stamp = new Date().toISOString().slice(0, 10);
    downloadMarkdownFile(`dustpan-audit-${stamp}.md`, md);
  }, [report, runtimeInfo, scanDiff, lastScanMs]);

  const handleExportConfig = useCallback(() => {
    const payload: ExportedConfig = {
      schema: "dustpan-config/v1",
      exported_at: new Date().toISOString(),
      theme,
      scan_req: scanReq,
      custom_presets: customPresets,
    };
    const json = JSON.stringify(payload, null, 2);
    const blob = new Blob([json], { type: "application/json;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    const stamp = new Date().toISOString().slice(0, 10);
    a.href = url;
    a.download = `dustpan-config-${stamp}.json`;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }, [theme, scanReq, customPresets]);

  const handleImportConfig = useCallback(
    (cfg: ExportedConfig): { presetsAdded: number } => {
      handleThemeChange(cfg.theme);
      handleChangeScanReq(cfg.scan_req);
      let presetsAdded = 0;
      if (cfg.custom_presets.length > 0) {
        const existingNames = new Set(
          customPresets.map((p) => p.name.trim().toLowerCase())
        );
        const toAdd = cfg.custom_presets.filter(
          (p) => !existingNames.has(p.name.trim().toLowerCase())
        );
        presetsAdded = toAdd.length;
        if (toAdd.length > 0) {
          const merged = [...customPresets, ...toAdd];
          setCustomPresets(merged);
          try {
            localStorage.setItem(PRESETS_STORAGE_KEY, JSON.stringify(merged));
          } catch {
            /* ignore */
          }
        }
      }
      return { presetsAdded };
    },
    [customPresets, handleChangeScanReq, handleThemeChange]
  );

  const handleBatchSelect = useCallback((ids: string[], select: boolean) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      for (const id of ids) {
        if (select) next.add(id);
        else next.delete(id);
      }
      return next;
    });
  }, []);

  const handleToggleItem = useCallback((item: ReclaimItem) => {
    if (!isExecutableItem(item)) return;
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(item.id)) {
        next.delete(item.id);
      } else {
        next.add(item.id);
        for (const cid of item.covers) {
          next.delete(cid);
        }
      }
      return next;
    });
  }, []);

  const handleToggleThing = useCallback(
    (thing: Thing) => {
      if (!report) return;
      setSelectedIds((prev) => {
        const covered = collectCoveredIds(report, prev);
        const execItems = thing.items.filter(
          (i) => isExecutableItem(i) && !covered.has(i.id)
        );
        const allOn = execItems.length > 0 && execItems.every((i) => prev.has(i.id));
        const next = new Set(prev);
        for (const it of execItems) {
          if (allOn) {
            next.delete(it.id);
          } else {
            next.add(it.id);
            for (const cid of it.covers) next.delete(cid);
          }
        }
        return next;
      });
    },
    [report]
  );

  const handleOpenPreview = async () => {
    if (selectedIds.size === 0) return;
    setPreviewLoading(true);
    setScanError(null);
    try {
      const p = await previewPlan(Array.from(selectedIds));
      setPreview(p);
    } catch (e) {
      setScanError(String(e));
    } finally {
      setPreviewLoading(false);
    }
  };

  const handleWindowMinimize = () => {
    if (nativeMode) getCurrentWindow().minimize().catch(() => {});
  };

  const handleWindowMaximize = () => {
    if (nativeMode) getCurrentWindow().toggleMaximize().catch(() => {});
  };

  const handleWindowClose = () => {
    if (nativeMode) getCurrentWindow().close().catch(() => {});
  };

  const rootsSummary =
    scanReq.roots.length <= 1
      ? scanReq.roots[0] || "未选择目录"
      : `${scanReq.roots[0]} +${scanReq.roots.length - 1}`;

  return (
    <div className="relative h-full w-full overflow-hidden select-none">
      {/* 静谧微光背景 */}
      <div className="ambient-backdrop" aria-hidden="true" />

      {/* 一体化无边框主外壳 */}
      <div className="relative z-10 flex flex-col h-full">
        {/* 无边框液态玻璃顶栏 */}
        <header
          data-tauri-drag-region
          className="relative glass-titlebar h-11 px-3.5 flex items-center justify-between gap-3 shrink-0"
        >
          {/* 左侧：品牌标识 + 扫描根胶囊 */}
          <div className="flex items-center gap-3 min-w-0" data-tauri-drag-region>
            <div className="flex items-center gap-2 shrink-0" data-tauri-drag-region>
              <BrandMark />
              <span
                data-tauri-drag-region
                className="text-[13.5px] font-semibold tracking-tight text-[var(--text-primary)]"
              >
                {APP_NAME}
              </span>
              {!nativeMode && (
                <span className="text-[10px] font-medium px-1.5 py-0.5 rounded-md bg-[var(--glass-inset)] text-[var(--text-muted)]">
                  Preview
                </span>
              )}
            </div>

            <span className="w-px h-3.5 bg-[var(--glass-hairline)] shrink-0" />

            <button
              type="button"
              onClick={() => {
                setSection("settings");
                setInspected(null);
              }}
              title="配置扫描目录"
              className="glass-pill px-2.5 py-1 rounded-full text-[11.5px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1.5 max-w-[260px] cursor-pointer"
            >
              <Folder className="w-3 h-3 text-[var(--text-muted)] shrink-0" />
              <span className="mono truncate">{rootsSummary}</span>
            </button>

            {/* 顶栏快速预设下拉切换 */}
            <div className="relative" ref={presetRef}>
              <button
                type="button"
                onClick={() => setPresetMenuOpen((v) => !v)}
                title="快速切换扫描预设"
                className="glass-pill px-2.5 py-1 rounded-full text-[11.5px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1 cursor-pointer"
              >
                <Bookmark className="w-3 h-3 text-[var(--accent-blue)] shrink-0" />
                <span>预设</span>
                <ChevronDown className="w-3 h-3 opacity-60" />
              </button>
              {presetMenuOpen && (
                <div className="glass-floating absolute left-0 top-9 w-60 rounded-2xl p-2 z-50 animate-in space-y-1">
                  {allPresets.map((p) => (
                    <button
                      key={p.id}
                      type="button"
                      onClick={() => {
                        setPresetMenuOpen(false);
                        handleApplyPreset(p, true);
                      }}
                      className="w-full px-3 py-2 rounded-xl text-left text-xs hover:bg-[var(--glass-inset)] flex items-center justify-between gap-2 cursor-pointer"
                    >
                      <span className="font-medium text-[var(--text-primary)] truncate">
                        {p.name}
                      </span>
                      <span className="text-[10px] text-[var(--accent-blue)] shrink-0">
                        开扫
                      </span>
                    </button>
                  ))}
                </div>
              )}
            </div>

            {scanning && scanProgress && (
              <div className="glass-pill px-2.5 py-1 rounded-full text-[11px] text-[var(--accent-blue)] flex items-center gap-1.5">
                <Loader2 className="w-3 h-3 animate-spin" />
                <span className="truncate max-w-[180px]">
                  {scanFinishing ? "整理结果…" : scanProgress.message}
                </span>
                <span className="num opacity-80">
                  {scanFinishing && smoothScanPct >= 99.5
                    ? 100
                    : Math.min(96, Math.floor(smoothScanPct))}
                  %
                </span>
              </div>
            )}
          </div>

          {/* 右侧：克制动作按钮 + Windows 窗口控制 */}
          <div className="flex items-center gap-1.5 shrink-0">
            {availableUpdate?.hasUpdate && (
              <button
                type="button"
                data-testid="topbar-update-badge"
                onClick={() => {
                  setSection("settings");
                  setInspected(null);
                }}
                title={`发现新版本 v${availableUpdate.latestVersion}，点击查看更新日志并一键更新`}
                className="glass-pill-active px-2.5 py-1 rounded-full text-[11px] font-medium text-[var(--accent-blue)] flex items-center gap-1.5 cursor-pointer"
              >
                <span className="w-1.5 h-1.5 rounded-full bg-[var(--accent-blue)]" />
                <span className="mono">v{availableUpdate.latestVersion}</span>
              </button>
            )}
            <button
              type="button"
              onClick={() => setCmdOpen(true)}
              title="打开快捷命令面板 (Ctrl+K)"
              className="glass-pill px-2.5 py-1 rounded-full text-[11px] text-[var(--text-muted)] hover:text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer"
            >
              <Search className="w-3 h-3" />
              <span className="mono">Ctrl+K</span>
            </button>
            <button
              type="button"
              onClick={() => triggerScan(scanReq)}
              disabled={scanning}
              title={report ? "重新扫描" : "开始扫描"}
              className="glass-pill px-3 py-1 rounded-full text-[11.5px] font-medium text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer disabled:opacity-45"
            >
              <RefreshCw className={`w-3 h-3 ${scanning ? "animate-spin" : ""}`} />
              <span>{scanning ? "扫描中" : report ? "重新扫描" : "开始扫描"}</span>
            </button>

            {/* 保护边界收纳浮层 */}
            <div className="relative" ref={shieldRef}>
              <button
                type="button"
                onClick={() => setShieldOpen((v) => !v)}
                title="查看保护边界"
                aria-label="查看保护边界"
                aria-expanded={shieldOpen}
                className={`glass-pill w-7 h-7 rounded-full flex items-center justify-center cursor-pointer ${
                  shieldOpen
                    ? "glass-pill-active text-[var(--accent-green)]"
                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                }`}
              >
                <ShieldCheck className="w-3.5 h-3.5" />
              </button>

              {shieldOpen && (
                <div className="glass-floating absolute right-0 top-9 w-80 rounded-2xl p-4 z-50 animate-in space-y-2.5">
                  <div className="flex items-center justify-between">
                    <span className="text-xs font-semibold text-[var(--text-primary)] flex items-center gap-1.5">
                      <ShieldCheck className="w-3.5 h-3.5 text-[var(--accent-green)]" />
                      默认受保护范围
                    </span>
                    <button
                      type="button"
                      onClick={() => setShieldOpen(false)}
                      className="text-[var(--text-muted)] hover:text-[var(--text-primary)] cursor-pointer"
                    >
                      <X className="w-3.5 h-3.5" />
                    </button>
                  </div>
                  <div className="space-y-2">
                    {PROTECTED_GUARDRAILS.map((g) => (
                      <div
                        key={g.title}
                        className="rounded-xl px-3 py-2 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)]"
                      >
                        <div className="text-[11.5px] font-medium text-[var(--text-primary)] flex items-center gap-1.5">
                          <Check className="w-3 h-3 text-[var(--accent-green)] shrink-0" />
                          <span>{g.title}</span>
                        </div>
                        <p className="text-[11px] text-[var(--text-muted)] mt-0.5 leading-relaxed">
                          {g.detail}
                        </p>
                      </div>
                    ))}
                  </div>
                </div>
              )}
            </div>

            <button
              type="button"
              onClick={() => setPref(isEn ? "zh-CN" : "en-US")}
              title={isEn ? "Switch to Simplified Chinese" : "切换为 English"}
              aria-label="切换中英文界面"
              data-testid="lang-toggle-btn"
              className="glass-pill px-2 h-7 rounded-full flex items-center justify-center gap-1 text-[11px] font-semibold text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
            >
              <Globe className="w-3 h-3" />
              <span>{locale === "en-US" ? "EN" : "中"}</span>
            </button>

            <button
              type="button"
              onClick={quickToggleTheme}
              title={theme === "dark" ? "切换浅色" : "切换深色"}
              aria-label="切换深浅外观"
              className="glass-pill w-7 h-7 rounded-full flex items-center justify-center text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
            >
              {theme === "dark" ? (
                <Sun className="w-3.5 h-3.5" />
              ) : (
                <Moon className="w-3.5 h-3.5" />
              )}
            </button>

            {nativeMode && (
              <>
                <span className="w-px h-3.5 bg-[var(--glass-hairline)] mx-1" />
                <div className="flex items-center gap-0.5">
                  <button
                    type="button"
                    onClick={handleWindowMinimize}
                    aria-label="最小化"
                    className="win-ctrl-btn"
                  >
                    <Minus className="w-3.5 h-3.5" />
                  </button>
                  <button
                    type="button"
                    onClick={handleWindowMaximize}
                    aria-label={isMaximized ? "向下还原" : "最大化"}
                    className="win-ctrl-btn"
                  >
                    {isMaximized ? (
                      <Copy className="w-3 h-3" />
                    ) : (
                      <Square className="w-3 h-3" />
                    )}
                  </button>
                  <button
                    type="button"
                    onClick={handleWindowClose}
                    aria-label="关闭窗口"
                    className="win-ctrl-btn win-ctrl-close"
                  >
                    <X className="w-3.5 h-3.5" />
                  </button>
                </div>
              </>
            )}
          </div>

          {/* 重新扫描时的顶栏底部细液态进度光丝 */}
          {scanning && report && (
            <div className="pointer-events-none absolute bottom-0 inset-x-0 h-[2px] bg-transparent overflow-hidden">
              <div
                className="h-full progress-bar-fill"
                style={{ width: `${Math.max(1.5, Math.min(100, smoothScanPct))}%` }}
              />
            </div>
          )}
        </header>

        {/* 下方一体化主体：左侧通透侧栏 + 主画布 + 右侧滑出证据抽屉 */}
        <div className="flex-1 min-h-0 flex">
          <nav
            aria-label="分类导航"
            className="glass-sidebar w-[224px] shrink-0 px-2.5 py-3 flex flex-col justify-between overflow-y-auto scroller"
          >
            <div className="space-y-4">
              <button
                type="button"
                onClick={() => {
                  setSection("overview");
                  setInspected(null);
                }}
                className={`w-full px-3 py-2 rounded-xl text-[12.5px] flex items-center justify-between cursor-pointer transition-all ${
                  section === "overview"
                    ? "glass-pill-active text-[var(--accent-blue)] font-semibold"
                    : "text-[var(--text-secondary)] hover:bg-[var(--glass-inset)] hover:text-[var(--text-primary)]"
                }`}
              >
                <span className="flex items-center gap-2.5">
                  <LayoutDashboard className="w-4 h-4" />
                  <span>{t("nav.overview")}</span>
                </span>
                {report && (
                  <span className="text-[11px] num text-[var(--text-muted)]">
                    {formatBytes(stats.totalReclaimable)}
                  </span>
                )}
              </button>

              <div className="space-y-0.5">
                <div className="px-3 pb-1 text-[10.5px] font-medium tracking-wide text-[var(--text-muted)]">
                  {t("nav.group.analyze")}
                </div>
                {NAV_CATEGORIES.map((sec) => {
                  const meta = CATEGORY_META[sec];
                  const Icon = meta.icon;
                  const bytes = sectionBytes[sec] || 0;
                  const active = section === sec;
                  const empty = bytes === 0;
                  return (
                    <button
                      key={sec}
                      type="button"
                      onClick={() => {
                        setSection(sec);
                        setInspected(null);
                      }}
                      className={`w-full px-3 py-1.5 rounded-xl text-[12.5px] flex items-center justify-between gap-2 cursor-pointer transition-all ${
                        active
                          ? "glass-pill-active text-[var(--accent-blue)] font-semibold"
                          : empty
                            ? "text-[var(--text-muted)] opacity-65 hover:opacity-100 hover:bg-[var(--glass-inset)]"
                            : "text-[var(--text-secondary)] hover:bg-[var(--glass-inset)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      <span className="flex items-center gap-2.5 min-w-0">
                        <Icon className="w-3.5 h-3.5 shrink-0" />
                        <span className="truncate">{t(`nav.${sec}`)}</span>
                      </span>
                      {bytes > 0 && (
                        <span className="text-[11px] num shrink-0 opacity-85">
                          {formatBytes(bytes)}
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>

              <div className="space-y-0.5">
                <div className="px-3 pb-1 text-[10.5px] font-medium tracking-wide text-[var(--text-muted)]">
                  {t("nav.group.explore")}
                </div>
                <button
                  type="button"
                  data-testid="nav-heavy"
                  onClick={() => {
                    setSection("heavy");
                    setInspected(null);
                  }}
                  className={`w-full px-3 py-1.5 rounded-xl text-[12.5px] flex items-center gap-2.5 cursor-pointer transition-all ${
                    section === "heavy"
                      ? "glass-pill-active text-[var(--accent-blue)] font-semibold"
                      : "text-[var(--text-secondary)] hover:bg-[var(--glass-inset)] hover:text-[var(--text-primary)]"
                  }`}
                >
                  <Radar className="w-3.5 h-3.5 shrink-0" />
                  <span className="truncate">{t("nav.heavy")}</span>
                </button>
                <button
                  type="button"
                  data-testid="nav-duplicates"
                  onClick={() => {
                    setSection("duplicates");
                    setInspected(null);
                  }}
                  className={`w-full px-3 py-1.5 rounded-xl text-[12.5px] flex items-center gap-2.5 cursor-pointer transition-all ${
                    section === "duplicates"
                      ? "glass-pill-active text-[var(--accent-blue)] font-semibold"
                      : "text-[var(--text-secondary)] hover:bg-[var(--glass-inset)] hover:text-[var(--text-primary)]"
                  }`}
                >
                  <CopyCheck className="w-3.5 h-3.5 shrink-0" />
                  <span className="truncate">{t("nav.duplicates")}</span>
                </button>
              </div>
            </div>

            <div className="space-y-0.5 pt-3 border-t border-[var(--glass-hairline)]">
              <button
                type="button"
                data-testid="nav-journal"
                onClick={() => {
                  setSection("journal");
                  setInspected(null);
                  refreshJournal();
                }}
                className={`w-full px-3 py-1.5 rounded-xl text-[12.5px] flex items-center justify-between cursor-pointer transition-all ${
                  section === "journal"
                    ? "glass-pill-active text-[var(--accent-blue)] font-semibold"
                    : "text-[var(--text-secondary)] hover:bg-[var(--glass-inset)] hover:text-[var(--text-primary)]"
                }`}
              >
                <span className="flex items-center gap-2.5">
                  <History className="w-3.5 h-3.5" />
                  <span>{t("nav.journal")}</span>
                </span>
                {journal.length > 0 && (
                  <span className="text-[11px] num text-[var(--text-muted)]">
                    {journal.length}
                  </span>
                )}
              </button>

              <button
                type="button"
                data-testid="nav-settings"
                onClick={() => {
                  setSection("settings");
                  setInspected(null);
                }}
                className={`w-full px-3 py-1.5 rounded-xl text-[12.5px] flex items-center gap-2.5 cursor-pointer transition-all ${
                  section === "settings"
                    ? "glass-pill-active text-[var(--accent-blue)] font-semibold"
                    : "text-[var(--text-secondary)] hover:bg-[var(--glass-inset)] hover:text-[var(--text-primary)]"
                }`}
              >
                <Settings className="w-3.5 h-3.5" />
                <span>{t("nav.settings")}</span>
              </button>
            </div>
          </nav>

          {/* 主工作区 */}
          <main className="relative flex-1 min-w-0 h-full flex flex-col">
            <div className="flex-1 overflow-y-auto scroller px-7 py-6">
              {section !== "journal" &&
                section !== "settings" &&
                section !== "heavy" &&
                section !== "duplicates" &&
                !report && (
                  <ScanLaunchView
                    scanReq={scanReq}
                    onChangeScanReq={setScanReq}
                    scanning={scanning}
                    scanProgress={scanProgress}
                    smoothPct={smoothScanPct}
                    finishing={scanFinishing}
                    onStartScan={() => triggerScan(scanReq)}
                  />
                )}

              {section === "overview" && report && (
                <OverviewPage
                  report={report}
                  selectedIds={selectedIds}
                  lastScanMs={lastScanMs ?? runtimeInfo?.last_scan_ms ?? null}
                  cumulativeFreedBytes={cumulativeFreedBytes}
                  scanDiff={scanDiff}
                  scanHistory={scanHistory}
                  volumes={volumes}
                  onNavigate={(s) => {
                    setSection(s);
                    setInspected(null);
                  }}
                  onStartPreview={handleOpenPreview}
                  onExportAudit={handleExportAudit}
                />
              )}

              {section !== "overview" &&
                section !== "heavy" &&
                section !== "duplicates" &&
                section !== "journal" &&
                section !== "settings" &&
                report && (
                  <CategoryPage
                    section={section}
                    title={t(`nav.${section}`)}
                    description={CATEGORY_META[section].description}
                    report={report}
                    selectedIds={selectedIds}
                    activeItemId={inspected?.item.id ?? null}
                    onToggleItem={handleToggleItem}
                    onToggleThing={handleToggleThing}
                    onInspect={(thing, item) => setInspected({ thing, item })}
                    onExcludePath={handleExcludePath}
                    onBatchSelect={handleBatchSelect}
                  />
                )}

              {section === "heavy" && (
                <HeavyPage
                  defaultRoots={scanReq.roots}
                  excludePaths={scanReq.exclude_paths}
                  report={report}
                />
              )}

              {section === "duplicates" && (
                <DuplicatesPage
                  roots={scanReq.roots}
                  excludePaths={scanReq.exclude_paths}
                  onCleaned={refreshJournal}
                />
              )}

              {section === "journal" && (
                <JournalPage
                  entries={journal}
                  onRefresh={refreshJournal}
                  runtimeInfo={runtimeInfo}
                  report={report}
                />
              )}

              {section === "settings" && (
                <SettingsPage
                  scanReq={scanReq}
                  onChangeScanReq={handleChangeScanReq}
                  presets={allPresets}
                  onSavePreset={handleSavePreset}
                  onDeletePreset={handleDeletePreset}
                  onApplyPreset={handleApplyPreset}
                  theme={theme}
                  onChangeTheme={handleThemeChange}
                  runtimeInfo={runtimeInfo}
                  onExportConfig={handleExportConfig}
                  onImportConfig={handleImportConfig}
                  initialUpdateInfo={availableUpdate}
                  onUpdateDetected={(res) => setAvailableUpdate(res.hasUpdate ? res : null)}
                />
              )}
            </div>

            {/* 悬浮居中液态透镜操作岛 */}
            {stats.selectedCount > 0 &&
              section !== "journal" &&
              section !== "settings" &&
              section !== "heavy" &&
              section !== "duplicates" && (
              <div className="pointer-events-none absolute bottom-5 inset-x-0 flex justify-center px-6 z-20">
                <div className="pointer-events-auto glass-floating rounded-full pl-5 pr-2 py-2 flex items-center gap-5 animate-in">
                  <div className="flex items-center gap-2.5 text-xs">
                    <span className="w-2 h-2 rounded-full bg-[var(--accent-blue)]" />
                    <span className="text-[var(--text-secondary)]">
                      已选 <strong className="text-[var(--text-primary)] num">{stats.selectedCount}</strong> 项
                    </span>
                    <span className="text-sm font-semibold text-[var(--text-primary)] num">
                      {formatBytes(stats.selectedBytes)}
                    </span>
                  </div>

                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => report && selectPreselectedFromReport(report)}
                      title="恢复默认预选"
                      className="glass-pill px-2.5 py-1.5 rounded-full text-[11.5px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] flex items-center gap-1 cursor-pointer"
                    >
                      <RotateCcw className="w-3 h-3" />
                      <span>重置</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => setSelectedIds(new Set())}
                      className="glass-pill px-2.5 py-1.5 rounded-full text-[11.5px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
                    >
                      清空
                    </button>
                    <button
                      type="button"
                      onClick={handleOpenPreview}
                      disabled={previewLoading}
                      className="glass-cta px-4 py-1.5 rounded-full text-xs font-medium flex items-center gap-1.5 cursor-pointer"
                    >
                      {previewLoading && <Loader2 className="w-3.5 h-3.5 animate-spin" />}
                      <span>预览清理</span>
                    </button>
                  </div>
                </div>
              </div>
            )}

            {scanError && (
              <div className="absolute top-4 right-6 glass-floating rounded-xl px-4 py-2.5 text-xs text-[var(--accent-rose)] border border-[var(--accent-rose-border)] z-30 flex items-center gap-3 animate-in">
                <span>{scanError}</span>
                <button
                  type="button"
                  onClick={() => setScanError(null)}
                  className="text-[var(--text-muted)] hover:text-[var(--text-primary)] cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            )}
          </main>

          {/* 右侧无缝悬浮证据抽屉 */}
          {inspected && (
            <div className="p-3 pl-0 shrink-0 h-full">
              <EvidenceDrawer
                thing={inspected.thing}
                item={inspected.item}
                onClose={() => setInspected(null)}
                onExcludePath={handleExcludePath}
                onCompactVhdx={(path, title) => setVhdxCompactTarget({ path, title })}
              />
            </div>
          )}
        </div>
      </div>

      {/* 预演与执行原生模态框 */}
      <PlanExecuteModal
        preview={preview}
        onClose={() => setPreview(null)}
        onCompleted={handleExecCompleted}
        onJumpJournal={() => {
          setPreview(null);
          setSection("journal");
          setInspected(null);
          refreshJournal();
        }}
      />

      {/* WSL2 / Docker 虚拟磁盘无损压缩向导 */}
      {vhdxCompactTarget && (
        <VhdxCompactModal
          path={vhdxCompactTarget.path}
          title={vhdxCompactTarget.title}
          onClose={() => setVhdxCompactTarget(null)}
          onCompleted={() => {
            refreshJournal();
            void refreshVolumes();
            void triggerScan(scanReq);
          }}
        />
      )}

      {/* Ctrl+K 快捷命令面板 */}
      <CommandPalette
        open={cmdOpen}
        onClose={() => setCmdOpen(false)}
        report={report}
        presets={allPresets}
        onTriggerScan={() => void triggerScan(scanReq)}
        onApplyPreset={(p) => handleApplyPreset(p, true)}
        onExportAudit={handleExportAudit}
        onOpenRecycleBin={() => void openRecycleBin()}
        onToggleTheme={quickToggleTheme}
        onOpenCustomRules={() => void openCustomRulesFile()}
        onJumpToItem={(sec, thing, item) => {
          setSection(sec);
          setInspected({ thing, item });
        }}
      />
    </div>
  );
}
