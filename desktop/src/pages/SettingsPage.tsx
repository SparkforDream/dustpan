import {
  Bookmark,
  Box,
  Check,
  CheckCircle2,
  Copy,
  Download,
  ExternalLink,
  EyeOff,
  FileCode2,
  FolderOpen,
  FolderPlus,
  Loader2,
  Monitor,
  Moon,
  Play,
  RefreshCw,
  ShieldAlert,
  Sun,
  Terminal,
  Trash2,
  Upload,
  UserCheck,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import {
  checkLatestRelease,
  downloadAndApplyUpdate,
  getCustomRulesDir,
  getCustomRulesPath,
  importCustomRulePack,
  listCustomRulePacks,
  openCustomRulesDir,
  openCustomRulesFile,
  openExternalUrl,
  pickDirectory,
  subscribeUpdateProgress,
  toggleCustomRulePack,
} from "../api/engine";
import { formatBytes } from "../utils/format";
import { V1SettingsCards } from "../components/V1SettingsCards";
import type {
  ColorSchemePref,
  CustomRulePack,
  ExportedConfig,
  ReleaseCheckResult,
  RuntimeInfo,
  ScanPreset,
  ScanRequest,
  UpdateProgressEvent,
} from "../types";

const AUTO_UPDATE_STORAGE_KEY = "dustpan-auto-check-update";

interface SettingsPageProps {
  scanReq: ScanRequest;
  onChangeScanReq: (next: ScanRequest) => void;
  presets: ScanPreset[];
  onSavePreset: (name: string) => void;
  onDeletePreset: (id: string) => void;
  onApplyPreset: (preset: ScanPreset, runImmediately: boolean) => void;
  theme: ColorSchemePref;
  onChangeTheme: (pref: ColorSchemePref) => void;
  runtimeInfo: RuntimeInfo | null;
  onExportConfig: () => void;
  onImportConfig: (cfg: ExportedConfig) => { presetsAdded: number };
  initialUpdateInfo?: ReleaseCheckResult | null;
  onUpdateDetected?: (info: ReleaseCheckResult) => void;
}

export function SettingsPage({
  scanReq,
  onChangeScanReq,
  presets,
  onSavePreset,
  onDeletePreset,
  onApplyPreset,
  theme,
  onChangeTheme,
  runtimeInfo,
  onExportConfig,
  onImportConfig,
  initialUpdateInfo,
  onUpdateDetected,
}: SettingsPageProps) {
  const [rootInput, setRootInput] = useState("");
  const [excludeInput, setExcludeInput] = useState("");
  const [modelDirInput, setModelDirInput] = useState("");
  const [presetName, setPresetName] = useState("");
  const [rulesPath, setRulesPath] = useState<string>("");
  const [rulesDir, setRulesDir] = useState<string>("");
  const [rulesFeedback, setRulesFeedback] = useState<{ ok: boolean; text: string } | null>(null);
  const [rulePacks, setRulePacks] = useState<CustomRulePack[]>([]);
  const [auditingRules, setAuditingRules] = useState(false);
  const [togglingPack, setTogglingPack] = useState<string | null>(null);
  const [mcpCopied, setMcpCopied] = useState(false);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateResult, setUpdateResult] = useState<ReleaseCheckResult | null>(
    initialUpdateInfo ?? null
  );
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [autoCheckUpdate, setAutoCheckUpdate] = useState<boolean>(() => {
    try {
      return localStorage.getItem(AUTO_UPDATE_STORAGE_KEY) !== "false";
    } catch {
      return true;
    }
  });
  const [preferMirror, setPreferMirror] = useState(false);
  const [updatingNow, setUpdatingNow] = useState(false);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgressEvent | null>(null);
  const [updateApplyMsg, setUpdateApplyMsg] = useState<string | null>(null);
  const [lanzouCopied, setLanzouCopied] = useState(false);

  useEffect(() => {
    if (initialUpdateInfo && !updateResult) {
      setUpdateResult(initialUpdateInfo);
    }
  }, [initialUpdateInfo, updateResult]);
  const [configFeedback, setConfigFeedback] = useState<{
    ok: boolean;
    text: string;
  } | null>(null);
  const importInputRef = useRef<HTMLInputElement>(null);
  const rulePackInputRef = useRef<HTMLInputElement>(null);

  const handleExportClick = () => {
    try {
      onExportConfig();
      setConfigFeedback({
        ok: true,
        text: "已导出本地配置 JSON，可直接用于换机或重装恢复。",
      });
    } catch (e) {
      setConfigFeedback({ ok: false, text: `导出失败：${String(e)}` });
    }
  };

  const handleImportFileChange = async (
    e: React.ChangeEvent<HTMLInputElement>
  ) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    try {
      const raw = await file.text();
      const parsed = JSON.parse(raw) as Partial<ExportedConfig>;
      if (
        !parsed ||
        parsed.schema !== "dustpan-config/v1" ||
        !parsed.scan_req ||
        typeof parsed.scan_req !== "object"
      ) {
        setConfigFeedback({
          ok: false,
          text: "配置格式无效：需要 schema 为 dustpan-config/v1 的 JSON 文件。",
        });
        return;
      }
      const validTheme: ColorSchemePref =
        parsed.theme === "light" ||
        parsed.theme === "dark" ||
        parsed.theme === "system"
          ? parsed.theme
          : theme;
      const sr = parsed.scan_req;
      const toStrList = (val: unknown): string[] =>
        Array.isArray(val)
          ? Array.from(
              new Set(
                val
                  .filter((x): x is string => typeof x === "string")
                  .map((s) => s.trim())
                  .filter(Boolean)
              )
            )
          : [];
      const sanitizedReq: ScanRequest = {
        roots: toStrList(sr.roots).length > 0 ? toStrList(sr.roots) : scanReq.roots,
        exclude_paths: toStrList(sr.exclude_paths),
        custom_model_dirs: toStrList(sr.custom_model_dirs),
        include_caches:
          typeof sr.include_caches === "boolean"
            ? sr.include_caches
            : scanReq.include_caches,
        include_models:
          typeof sr.include_models === "boolean"
            ? sr.include_models
            : scanReq.include_models,
        include_frames:
          typeof sr.include_frames === "boolean"
            ? sr.include_frames
            : scanReq.include_frames,
        include_browser:
          typeof sr.include_browser === "boolean"
            ? sr.include_browser
            : scanReq.include_browser,
        include_worktrees:
          typeof sr.include_worktrees === "boolean"
            ? sr.include_worktrees
            : scanReq.include_worktrees,
        include_temp:
          typeof sr.include_temp === "boolean"
            ? sr.include_temp
            : scanReq.include_temp,
        include_vhdx:
          typeof sr.include_vhdx === "boolean"
            ? sr.include_vhdx
            : scanReq.include_vhdx,
        include_agent_home:
          typeof sr.include_agent_home === "boolean"
            ? sr.include_agent_home
            : scanReq.include_agent_home,
        combo_min_gain:
          typeof sr.combo_min_gain === "number" &&
          Number.isFinite(sr.combo_min_gain) &&
          sr.combo_min_gain >= 0
            ? sr.combo_min_gain
            : scanReq.combo_min_gain,
      };
      const rawPresets = Array.isArray(parsed.custom_presets)
        ? parsed.custom_presets
        : [];
      const sanitizedPresets: ScanPreset[] = rawPresets
        .filter(
          (p): p is ScanPreset =>
            Boolean(p) &&
            typeof p === "object" &&
            typeof p.name === "string" &&
            p.name.trim().length > 0
        )
        .map((p, idx) => ({
          id:
            typeof p.id === "string" && p.id.startsWith("custom-")
              ? p.id
              : `custom-import-${Date.now()}-${idx}`,
          name: p.name.trim(),
          roots: toStrList(p.roots),
          include_caches: Boolean(p.include_caches),
          include_models: Boolean(p.include_models),
          include_frames: Boolean(p.include_frames),
          include_browser: Boolean(p.include_browser),
          include_worktrees: Boolean(p.include_worktrees),
          include_temp: Boolean(p.include_temp),
          include_vhdx: Boolean(p.include_vhdx),
          include_agent_home: Boolean(p.include_agent_home),
        }));
      const { presetsAdded } = onImportConfig({
        schema: "dustpan-config/v1",
        exported_at:
          typeof parsed.exported_at === "string"
            ? parsed.exported_at
            : new Date().toISOString(),
        theme: validTheme,
        scan_req: sanitizedReq,
        custom_presets: sanitizedPresets,
      });
      setConfigFeedback({
        ok: true,
        text:
          presetsAdded > 0
            ? `已导入配置，生效扫描设置并新增 ${presetsAdded} 个自定义预设。`
            : "已导入配置，扫描设置与主题已同步生效。",
      });
    } catch (err) {
      setConfigFeedback({
        ok: false,
        text: `解析 JSON 失败：${err instanceof Error ? err.message : String(err)}`,
      });
    }
  };

  const refreshRulePacks = async () => {
    setAuditingRules(true);
    try {
      const list = await listCustomRulePacks();
      setRulePacks(list);
    } catch {
      /* ignore */
    } finally {
      setAuditingRules(false);
    }
  };

  useEffect(() => {
    getCustomRulesPath()
      .then(setRulesPath)
      .catch(() => {});
    getCustomRulesDir()
      .then(setRulesDir)
      .catch(() => {});
    void refreshRulePacks();
  }, []);

  const handleOpenRules = async () => {
    setRulesFeedback(null);
    try {
      const p = await openCustomRulesFile();
      setRulesPath(p);
      setRulesFeedback({ ok: true, text: "已打开外部规则模板 rules.toml，保存后刷新校验即可生效。" });
    } catch (e) {
      setRulesFeedback({ ok: false, text: String(e) });
    }
  };

  const handleOpenRulesDir = async () => {
    setRulesFeedback(null);
    try {
      const d = await openCustomRulesDir();
      setRulesDir(d);
      setRulesFeedback({ ok: true, text: "已打开模块化规则目录 rules.d/。" });
    } catch (e) {
      setRulesFeedback({ ok: false, text: String(e) });
    }
  };

  const handleImportRulePackChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    setRulesFeedback(null);
    try {
      const content = await file.text();
      const pack = await importCustomRulePack(file.name, content);
      await refreshRulePacks();
      setRulesFeedback({
        ok: true,
        text: `已导入规则包 ${pack.file_name}（含 ${pack.rule_count} 条规则，就绪 ${pack.ready_count} 条）。`,
      });
    } catch (err) {
      setRulesFeedback({
        ok: false,
        text: `导入规则包失败：${err instanceof Error ? err.message : String(err)}`,
      });
    }
  };

  const handleToggleRulePack = async (pack: CustomRulePack) => {
    if (pack.is_legacy_root) return;
    setTogglingPack(pack.file_name);
    setRulesFeedback(null);
    try {
      const next = await toggleCustomRulePack(pack.file_name, !pack.enabled);
      await refreshRulePacks();
      setRulesFeedback({
        ok: true,
        text: `${next.file_name} 已${next.enabled ? "启用" : "停用"}。`,
      });
    } catch (err) {
      setRulesFeedback({
        ok: false,
        text: `切换失败：${err instanceof Error ? err.message : String(err)}`,
      });
    } finally {
      setTogglingPack(null);
    }
  };

  const mcpSnippet = JSON.stringify(
    {
      mcpServers: {
        dustpan: {
          command: "agentsweep.exe",
          args: ["mcp"],
        },
      },
    },
    null,
    2
  );

  const handleCopyMcpSnippet = async () => {
    try {
      await navigator.clipboard.writeText(mcpSnippet);
      setMcpCopied(true);
      setTimeout(() => setMcpCopied(false), 1800);
    } catch {
      /* ignore */
    }
  };

  const addRoot = (raw: string) => {
    const clean = raw.trim();
    if (!clean || scanReq.roots.includes(clean)) return;
    onChangeScanReq({ ...scanReq, roots: [...scanReq.roots, clean] });
    setRootInput("");
  };

  const handleBrowse = async () => {
    const picked = await pickDirectory();
    if (picked) addRoot(picked);
  };

  const addExclude = (raw: string) => {
    const clean = raw.trim();
    if (!clean) return;
    const norm = clean.toLowerCase();
    if (scanReq.exclude_paths.some((p) => p.toLowerCase() === norm)) return;
    onChangeScanReq({
      ...scanReq,
      exclude_paths: [...scanReq.exclude_paths, clean],
    });
    setExcludeInput("");
  };

  const handleBrowseExclude = async () => {
    const picked = await pickDirectory();
    if (picked) addExclude(picked);
  };

  const removeExclude = (path: string) => {
    onChangeScanReq({
      ...scanReq,
      exclude_paths: scanReq.exclude_paths.filter((p) => p !== path),
    });
  };

  const addModelDir = (raw: string) => {
    const clean = raw.trim();
    if (!clean) return;
    const norm = clean.toLowerCase();
    if (scanReq.custom_model_dirs.some((p) => p.toLowerCase() === norm)) return;
    onChangeScanReq({
      ...scanReq,
      custom_model_dirs: [...scanReq.custom_model_dirs, clean],
    });
    setModelDirInput("");
  };

  const handleBrowseModelDir = async () => {
    const picked = await pickDirectory();
    if (picked) addModelDir(picked);
  };

  const removeModelDir = (path: string) => {
    onChangeScanReq({
      ...scanReq,
      custom_model_dirs: scanReq.custom_model_dirs.filter((p) => p !== path),
    });
  };

  const handleCheckUpdate = async () => {
    setCheckingUpdate(true);
    setUpdateError(null);
    setUpdateApplyMsg(null);
    try {
      const current = runtimeInfo?.version ?? "1.0.0";
      const res = await checkLatestRelease(current);
      setUpdateResult(res);
      onUpdateDetected?.(res);
    } catch (e) {
      setUpdateError(e instanceof Error ? e.message : String(e));
    } finally {
      setCheckingUpdate(false);
    }
  };

  const handleToggleAutoCheck = (enabled: boolean) => {
    setAutoCheckUpdate(enabled);
    try {
      localStorage.setItem(AUTO_UPDATE_STORAGE_KEY, enabled ? "true" : "false");
    } catch {
      /* ignore */
    }
  };

  const handleDownloadAndInstall = async () => {
    if (!updateResult?.downloadUrl || !updateResult?.checksumsUrl || !updateResult?.assetName) {
      setUpdateError("该版本缺少自动更新包或 SHA256SUMS.txt，请使用下方手动下载入口。");
      return;
    }
    setUpdatingNow(true);
    setUpdateError(null);
    setUpdateApplyMsg(null);
    setUpdateProgress({
      stage: "checksums",
      downloaded_bytes: 0,
      total_bytes: updateResult.assetSize ?? 0,
      pct: 2,
      message: "正在准备下载与 SHA-256 校验…",
    });
    let unlisten: (() => void) | null = null;
    try {
      unlisten = await subscribeUpdateProgress((ev) => {
        setUpdateProgress(ev);
      });
      const applied = await downloadAndApplyUpdate({
        version: updateResult.latestVersion,
        assetName: updateResult.assetName,
        downloadUrl: updateResult.downloadUrl,
        checksumsUrl: updateResult.checksumsUrl,
        preferMirror,
      });
      setUpdateApplyMsg(
        `${applied.message}（SHA-256: ${applied.verified_sha256.slice(0, 12)}…）`
      );
    } catch (e) {
      setUpdateError(e instanceof Error ? e.message : String(e));
      setUpdateProgress(null);
    } finally {
      unlisten?.();
      setUpdatingNow(false);
    }
  };

  const handleCopyLanzouCode = async (code: string) => {
    try {
      await navigator.clipboard.writeText(code);
      setLanzouCopied(true);
      setTimeout(() => setLanzouCopied(false), 1800);
    } catch {
      /* ignore */
    }
  };

  const toggleFlag = (
    key: keyof Omit<
      ScanRequest,
      "roots" | "combo_min_gain" | "exclude_paths" | "custom_model_dirs"
    >
  ) => {
    onChangeScanReq({ ...scanReq, [key]: !scanReq[key] });
  };

  return (
    <div className="space-y-5 pb-16 max-w-4xl mx-auto">
      <div className="px-1">
        <h1 className="text-xl font-semibold tracking-tight text-[var(--text-primary)]">
          设置
        </h1>
        <p className="text-xs text-[var(--text-muted)] mt-1">
          全部配置仅保存在本地。
        </p>
      </div>

      {/* 外观主题 */}
      <section className="glass-card rounded-2xl p-5 space-y-3">
        <div className="text-sm font-semibold text-[var(--text-primary)]">外观</div>
        <p className="text-xs text-[var(--text-muted)]">
          默认跟随系统深浅色，也可手动固定。
        </p>
        <div className="grid grid-cols-3 gap-3 max-w-md">
          {(
            [
              ["system", "跟随系统", Monitor],
              ["light", "浅色液态", Sun],
              ["dark", "深色液态", Moon],
            ] as const
          ).map(([id, label, Icon]) => (
            <button
              key={id}
              type="button"
              onClick={() => onChangeTheme(id)}
              className={`glass-pill px-3.5 py-2.5 rounded-xl text-xs font-medium flex items-center justify-center gap-2 cursor-pointer ${
                theme === id
                  ? "glass-pill-active text-[var(--accent-blue)] font-semibold"
                  : "text-[var(--text-secondary)]"
              }`}
            >
              <Icon className="w-4 h-4" />
              <span>{label}</span>
            </button>
          ))}
        </div>
      </section>

      {/* 扫描预设（一键切换多工作区与扫描组合） */}
      <section className="glass-card rounded-2xl p-5 space-y-3">
        <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
          <Bookmark className="w-4 h-4 text-[var(--accent-blue)]" />
          <span>多工作区扫描预设</span>
        </div>
        <p className="text-xs text-[var(--text-muted)]">
          将常用扫描目录与模块开关保存为预设方案，一键切换并立即开扫。
        </p>
        <div className="grid grid-cols-1 md:grid-cols-2 gap-2.5">
          {presets.map((p) => (
            <div
              key={p.id}
              className="rounded-xl px-3.5 py-2.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] flex items-center justify-between gap-2"
            >
              <div className="min-w-0">
                <div className="text-xs font-semibold text-[var(--text-primary)] truncate">
                  {p.name}
                  {p.builtin && (
                    <span className="ml-1.5 text-[10px] font-normal text-[var(--text-muted)]">
                      内置
                    </span>
                  )}
                </div>
                <div className="text-[10.5px] mono text-[var(--text-muted)] truncate">
                  {p.roots.length > 0 ? p.roots.join(" · ") : "使用当前项目根目录"}
                </div>
              </div>
              <div className="flex items-center gap-1.5 shrink-0">
                <button
                  type="button"
                  onClick={() => onApplyPreset(p, false)}
                  className="glass-pill px-2.5 py-1 rounded-lg text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
                >
                  应用
                </button>
                <button
                  type="button"
                  onClick={() => onApplyPreset(p, true)}
                  className="glass-pill px-2.5 py-1 rounded-lg text-[11px] font-medium text-[var(--accent-blue)] inline-flex items-center gap-1 cursor-pointer"
                >
                  <Play className="w-2.5 h-2.5" />
                  <span>开扫</span>
                </button>
                {!p.builtin && (
                  <button
                    type="button"
                    onClick={() => onDeletePreset(p.id)}
                    aria-label={`删除预设 ${p.name}`}
                    className="text-[var(--text-muted)] hover:text-[var(--accent-rose)] p-1 cursor-pointer"
                  >
                    <Trash2 className="w-3 h-3" />
                  </button>
                )}
              </div>
            </div>
          ))}
        </div>
        <div className="flex items-center gap-2 max-w-xl pt-1">
          <input
            type="text"
            value={presetName}
            onChange={(e) => setPresetName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && presetName.trim()) {
                onSavePreset(presetName.trim());
                setPresetName("");
              }
            }}
            placeholder="将当前目录与模块开关存为新预设，例如：周五常规大扫除"
            className="glass-pill px-3.5 py-2 rounded-xl text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] flex-1 outline-none"
          />
          <button
            type="button"
            disabled={!presetName.trim()}
            onClick={() => {
              if (!presetName.trim()) return;
              onSavePreset(presetName.trim());
              setPresetName("");
            }}
            className="glass-pill px-3.5 py-2 rounded-xl text-xs font-medium text-[var(--accent-blue)] cursor-pointer disabled:opacity-45"
          >
            保存当前预设
          </button>
        </div>
      </section>

      {/* 扫描根目录 */}
      <section className="glass-card rounded-2xl p-5 space-y-3">
        <div className="text-sm font-semibold text-[var(--text-primary)]">项目与 Worktree 扫描根目录</div>
        <div className="flex flex-wrap gap-2">
          {scanReq.roots.map((r) => (
            <span
              key={r}
              className="glass-pill px-3 py-1.5 rounded-full text-xs mono flex items-center gap-2 text-[var(--text-primary)]"
            >
              <span>{r}</span>
              {scanReq.roots.length > 1 && (
                <button
                  type="button"
                  onClick={() =>
                    onChangeScanReq({
                      ...scanReq,
                      roots: scanReq.roots.filter((x) => x !== r),
                    })
                  }
                  aria-label={`移除 ${r}`}
                  className="text-[var(--text-muted)] hover:text-[var(--accent-rose)] cursor-pointer"
                >
                  <Trash2 className="w-3 h-3" />
                </button>
              )}
            </span>
          ))}
        </div>
        <div className="flex items-center gap-2 max-w-xl">
          <input
            type="text"
            value={rootInput}
            onChange={(e) => setRootInput(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && addRoot(rootInput)}
            placeholder="输入目录路径，例如 E:\projects"
            className="glass-pill px-3.5 py-2 rounded-xl text-xs mono text-[var(--text-primary)] placeholder:text-[var(--text-muted)] flex-1 outline-none"
          />
          <button
            type="button"
            onClick={() => addRoot(rootInput)}
            className="glass-pill px-3.5 py-2 rounded-xl text-xs font-medium text-[var(--text-primary)] cursor-pointer"
          >
            添加
          </button>
          <button
            type="button"
            onClick={handleBrowse}
            className="glass-pill px-3.5 py-2 rounded-xl text-xs font-medium text-[var(--accent-blue)] flex items-center gap-1.5 cursor-pointer"
          >
            <FolderPlus className="w-3.5 h-3.5" />
            <span>浏览…</span>
          </button>
        </div>
      </section>

      {/* 排除目录（白名单 / 忽略列表） */}
      <section className="glass-card rounded-2xl p-5 space-y-3">
        <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
          <EyeOff className="w-4 h-4 text-[var(--accent-blue)]" />
          <span>排除目录（忽略列表）</span>
        </div>
        <p className="text-xs text-[var(--text-muted)]">
          加入忽略列表的目录及其子目录会被扫描引擎直接跳过，永远不会出现在清理清单中。你也可以在右侧证据抽屉中一键加入。
        </p>
        {scanReq.exclude_paths.length === 0 ? (
          <div className="text-xs text-[var(--text-muted)] py-1">
            当前尚未配置排除目录。
          </div>
        ) : (
          <div className="flex flex-wrap gap-2">
            {scanReq.exclude_paths.map((p) => (
              <span
                key={p}
                className="glass-pill px-3 py-1.5 rounded-full text-xs mono text-[var(--text-primary)] flex items-center gap-2"
              >
                <span>{p}</span>
                <button
                  type="button"
                  onClick={() => removeExclude(p)}
                  aria-label={`移除排除目录 ${p}`}
                  className="text-[var(--text-muted)] hover:text-[var(--accent-rose)] cursor-pointer"
                >
                  <Trash2 className="w-3 h-3" />
                </button>
              </span>
            ))}
          </div>
        )}
        <div className="flex items-center gap-2 max-w-xl">
          <input
            type="text"
            value={excludeInput}
            onChange={(e) => setExcludeInput(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && addExclude(excludeInput)}
            placeholder="输入要保护的目录，例如 D:\models\important"
            className="glass-pill px-3.5 py-2 rounded-xl text-xs mono text-[var(--text-primary)] placeholder:text-[var(--text-muted)] flex-1 outline-none"
          />
          <button
            type="button"
            onClick={() => addExclude(excludeInput)}
            className="glass-pill px-3.5 py-2 rounded-xl text-xs font-medium text-[var(--text-primary)] cursor-pointer"
          >
            添加
          </button>
          <button
            type="button"
            onClick={handleBrowseExclude}
            className="glass-pill px-3.5 py-2 rounded-xl text-xs font-medium text-[var(--accent-blue)] flex items-center gap-1.5 cursor-pointer"
          >
            <FolderPlus className="w-3.5 h-3.5" />
            <span>浏览…</span>
          </button>
        </div>
      </section>

      {/* 自定义本地模型仓 */}
      <section className="glass-card rounded-2xl p-5 space-y-3">
        <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
          <Box className="w-4 h-4 text-[var(--accent-violet)]" />
          <span>自定义模型目录（如 ComfyUI / SD / 自定义盘权重）</span>
        </div>
        <p className="text-xs text-[var(--text-muted)]">
          除 Ollama / HuggingFace / ModelScope / LM Studio / Torch Hub 之外，可在此追加外置或自定义本地权重目录。模型项永远默认不预选。
        </p>
        {scanReq.custom_model_dirs.length === 0 ? (
          <div className="text-xs text-[var(--text-muted)] py-1">
            当前未添加额外模型目录。
          </div>
        ) : (
          <div className="flex flex-wrap gap-2">
            {scanReq.custom_model_dirs.map((p) => (
              <span
                key={p}
                className="glass-pill px-3 py-1.5 rounded-full text-xs mono text-[var(--text-primary)] flex items-center gap-2"
              >
                <span>{p}</span>
                <button
                  type="button"
                  onClick={() => removeModelDir(p)}
                  aria-label={`移除自定义模型目录 ${p}`}
                  className="text-[var(--text-muted)] hover:text-[var(--accent-rose)] cursor-pointer"
                >
                  <Trash2 className="w-3 h-3" />
                </button>
              </span>
            ))}
          </div>
        )}
        <div className="flex items-center gap-2 max-w-xl">
          <input
            type="text"
            value={modelDirInput}
            onChange={(e) => setModelDirInput(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && addModelDir(modelDirInput)}
            placeholder="例如 D:\ComfyUI\models\checkpoints"
            className="glass-pill px-3.5 py-2 rounded-xl text-xs mono text-[var(--text-primary)] placeholder:text-[var(--text-muted)] flex-1 outline-none"
          />
          <button
            type="button"
            onClick={() => addModelDir(modelDirInput)}
            className="glass-pill px-3.5 py-2 rounded-xl text-xs font-medium text-[var(--text-primary)] cursor-pointer"
          >
            添加
          </button>
          <button
            type="button"
            onClick={handleBrowseModelDir}
            className="glass-pill px-3.5 py-2 rounded-xl text-xs font-medium text-[var(--accent-blue)] flex items-center gap-1.5 cursor-pointer"
          >
            <FolderPlus className="w-3.5 h-3.5" />
            <span>浏览…</span>
          </button>
        </div>
      </section>

      {/* 扫描模块开关 */}
      <section className="glass-card rounded-2xl p-5 space-y-3">
        <div className="text-sm font-semibold text-[var(--text-primary)]">启用的扫描器模块</div>
        <div className="grid grid-cols-1 md:grid-cols-2 gap-2.5">
          {(
            [
              ["include_agent_home", "Agent 与 AI IDE 缓存 (.claude / Cursor / VS Code / Windsurf / Trae)"],
              ["include_vhdx", "WSL2 / Docker Desktop 虚拟磁盘体检（仅只读指引）"],
              ["include_temp", "系统 Temp 目录残留（重复产物与安装包）"],
              ["include_caches", "全局开发缓存（含 Cargo / Rustup / sccache / Conda / Gradle / Go Mod）"],
              ["include_frames", "渲染帧序列（ffprobe + 内置 MP4 帧数核验）"],
              ["include_models", "本地模型权重（含自定义目录，永不预选）"],
              ["include_worktrees", "Git Worktree 与已合并分支"],
              ["include_browser", "浏览器痕迹（隐私用途，永不预选）"],
            ] as const
          ).map(([key, label]) => (
            <label
              key={key}
              className="rounded-xl px-3.5 py-2.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] flex items-center justify-between gap-3 cursor-pointer text-xs text-[var(--text-primary)]"
            >
              <span>{label}</span>
              <input
                type="checkbox"
                checked={scanReq[key]}
                onChange={() => toggleFlag(key)}
                className="accent-[var(--accent-blue)] w-4 h-4 cursor-pointer"
              />
            </label>
          ))}
        </div>
      </section>

      {/* 声明式外部规则扩展（rules.toml + rules.d/*.toml 模块化目录） */}
      <section data-testid="rules-d-card" className="glass-card rounded-2xl p-5 space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
            <FileCode2 className="w-4 h-4 text-[var(--accent-green)]" />
            <span>模块化规则目录（rules.d/*.toml）</span>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <input
              ref={rulePackInputRef}
              data-testid="rule-pack-import-input"
              type="file"
              accept=".toml,.txt"
              onChange={handleImportRulePackChange}
              className="hidden"
            />
            <button
              type="button"
              onClick={() => rulePackInputRef.current?.click()}
              className="glass-pill px-3 py-1.5 rounded-full text-xs font-medium text-[var(--accent-green)] inline-flex items-center gap-1 cursor-pointer"
            >
              <Upload className="w-3 h-3" />
              <span>导入 .toml 包</span>
            </button>
            <button
              type="button"
              onClick={handleOpenRulesDir}
              className="glass-pill px-3 py-1.5 rounded-full text-xs text-[var(--text-secondary)] hover:text-[var(--text-primary)] inline-flex items-center gap-1 cursor-pointer"
            >
              <FolderOpen className="w-3 h-3" />
              <span>打开 rules.d/</span>
            </button>
            <button
              type="button"
              onClick={handleOpenRules}
              className="glass-pill px-3 py-1.5 rounded-full text-xs text-[var(--accent-blue)] cursor-pointer"
            >
              编辑 rules.toml
            </button>
            <button
              type="button"
              disabled={auditingRules}
              onClick={refreshRulePacks}
              className="glass-pill px-3 py-1.5 rounded-full text-xs text-[var(--text-secondary)] hover:text-[var(--text-primary)] inline-flex items-center gap-1 cursor-pointer disabled:opacity-50"
            >
              <RefreshCw className={`w-3 h-3 ${auditingRules ? "animate-spin" : ""}`} />
              <span>校验</span>
            </button>
          </div>
        </div>
        <p className="text-xs text-[var(--text-muted)]">
          向下兼容根 <span className="mono">rules.toml</span>，同时支持把社区分享的单工具规则放入 <span className="mono">rules.d/*.toml</span> 按包独立启停。所有外部规则强制永不预选，受保护系统目录与凭据目录一律自动拦截。
        </p>
        <div className="grid grid-cols-1 md:grid-cols-2 gap-2">
          {rulesDir && (
            <div className="rounded-xl px-3.5 py-2 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] text-[11px] mono text-[var(--text-secondary)] break-all">
              <span className="text-[var(--text-muted)] mr-1.5">rules.d:</span>
              {rulesDir}
            </div>
          )}
          {rulesPath && (
            <div className="rounded-xl px-3.5 py-2 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] text-[11px] mono text-[var(--text-secondary)] break-all">
              <span className="text-[var(--text-muted)] mr-1.5">legacy:</span>
              {rulesPath}
            </div>
          )}
        </div>
        {rulePacks.length > 0 ? (
          <div className="space-y-2.5">
            {rulePacks.map((pack) => (
              <div
                key={pack.path}
                data-testid="rule-pack-item"
                className="rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] space-y-2"
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2 min-w-0">
                    <span className="mono text-xs font-semibold text-[var(--text-primary)] truncate">
                      {pack.file_name}
                    </span>
                    <span
                      className={`badge ${
                        pack.is_legacy_root
                          ? "badge-blue"
                          : pack.enabled
                            ? "badge-green"
                            : "badge-neutral"
                      }`}
                    >
                      {pack.is_legacy_root ? "兼容主文件" : pack.enabled ? "已启用" : "已停用"}
                    </span>
                    <span className="text-[11px] text-[var(--text-muted)]">
                      {pack.rule_count} 条规则 · 就绪 {pack.ready_count}
                      {pack.blocked_count > 0 ? ` · 拦截 ${pack.blocked_count}` : ""}
                      {pack.total_bytes > 0 ? ` · 命中 ${formatBytes(pack.total_bytes)}` : ""}
                    </span>
                  </div>
                  {!pack.is_legacy_root && (
                    <button
                      type="button"
                      disabled={togglingPack === pack.file_name}
                      onClick={() => handleToggleRulePack(pack)}
                      className="glass-pill px-2.5 py-1 rounded-full text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer disabled:opacity-50"
                    >
                      {pack.enabled ? "停用此包" : "启用此包"}
                    </button>
                  )}
                </div>
                {pack.rules.length > 0 && (
                  <div className="space-y-1.5 pl-1">
                    {pack.rules.map((r) => (
                      <div
                        key={`${pack.file_name}:${r.id}`}
                        className="rounded-lg px-3 py-1.5 bg-[var(--surface-elevated)] border border-[var(--glass-border-subtle)] flex items-center justify-between gap-3 text-xs"
                      >
                        <div className="min-w-0">
                          <div className="font-medium text-[var(--text-primary)] truncate">
                            {r.label} <span className="mono text-[10.5px] text-[var(--text-muted)]">({r.id})</span>
                          </div>
                          <div className="text-[10.5px] mono text-[var(--text-muted)] truncate">
                            {r.resolved_path}
                          </div>
                        </div>
                        <span
                          className={`badge shrink-0 ${
                            r.status === "ready"
                              ? "badge-green"
                              : r.status === "blocked"
                                ? "badge-rose"
                                : "badge-neutral"
                          }`}
                        >
                          {r.status === "ready"
                            ? r.detail
                            : r.status === "blocked"
                              ? `已拦截：${r.detail}`
                              : "目录不存在"}
                        </span>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            ))}
          </div>
        ) : (
          <div className="text-xs text-[var(--text-muted)]">
            当前尚未添加外部规则包；点击「导入 .toml 包」或「编辑 rules.toml」即可快速扩展。
          </div>
        )}
        {rulesFeedback && (
          <div
            className={`text-xs ${
              rulesFeedback.ok ? "text-[var(--accent-green)]" : "text-[var(--accent-rose)]"
            }`}
          >
            {rulesFeedback.text}
          </div>
        )}
      </section>

      {/* v0.8 双语 & 水位哨兵 / v0.9 规则覆写层 / v1.0 L2 只读插件中心 */}
      <V1SettingsCards roots={scanReq.roots} />

      {/* AI Agent 原生只读 MCP Server 接入 */}
      <section data-testid="mcp-guide-card" className="glass-card rounded-2xl p-5 space-y-3">
        <div className="flex items-center justify-between gap-3">
          <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
            <Terminal className="w-4 h-4 text-[var(--accent-blue)]" />
            <span>AI Agent 原生只读 MCP Server（agentsweep mcp）</span>
          </div>
          <button
            type="button"
            onClick={handleCopyMcpSnippet}
            className="glass-pill px-3 py-1.5 rounded-full text-xs text-[var(--accent-blue)] inline-flex items-center gap-1 cursor-pointer"
          >
            {mcpCopied ? <Check className="w-3 h-3" /> : <Copy className="w-3 h-3" />}
            <span>{mcpCopied ? "已复制配置" : "复制 MCP JSON"}</span>
          </button>
        </div>
        <p className="text-xs text-[var(--text-muted)] leading-relaxed">
          将随包附带的 <span className="mono">agentsweep.exe mcp</span> 接入 Claude Code、Cursor、Windsurf 或任意支持 stdio MCP 的 Agent 后，AI 可调用 <span className="mono">dustpan_scan</span>、<span className="mono">dustpan_preview_plan</span>、<span className="mono">dustpan_volumes</span>、<span className="mono">dustpan_audit_rules</span>、<span className="mono">dustpan_heavy_uncovered</span>、<span className="mono">dustpan_duplicates</span>、<span className="mono">dustpan_list_plugins</span> 七个纯只读诊断工具主动体检磁盘。MCP 层物理不暴露任何删除接口，执行权始终由你本地掌控。
        </p>
        <pre className="rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] text-[11px] mono text-[var(--text-secondary)] overflow-x-auto leading-relaxed">
          {mcpSnippet}
        </pre>
      </section>

      {/* 运行环境与版本更新检查 */}
      <section className="glass-card rounded-2xl p-5 space-y-3">
        <div className="flex items-center justify-between gap-3">
          <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
            <UserCheck className="w-4 h-4 text-[var(--accent-blue)]" />
            <span>运行环境与版本检查</span>
          </div>
          <button
            type="button"
            disabled={checkingUpdate}
            onClick={handleCheckUpdate}
            className="glass-pill px-3.5 py-1.5 rounded-full text-xs font-medium text-[var(--text-primary)] flex items-center gap-1.5 cursor-pointer disabled:opacity-60"
          >
            {checkingUpdate ? (
              <Loader2 className="w-3.5 h-3.5 animate-spin" />
            ) : (
              <RefreshCw className="w-3.5 h-3.5" />
            )}
            <span>{checkingUpdate ? "正在检查…" : "检查更新"}</span>
          </button>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-2.5 text-xs">
          <div className="rounded-xl px-3.5 py-2.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] space-y-0.5">
            <div className="text-[11px] text-[var(--text-muted)]">当前版本与许可</div>
            <div className="mono text-[var(--text-primary)] font-medium">
              Dustpan v{runtimeInfo?.version ?? "1.0.0"} ({runtimeInfo?.os_arch ?? "x86_64"}) · GNU AGPL-3.0
            </div>
          </div>
          <div className="rounded-xl px-3.5 py-2.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] space-y-0.5">
            <div className="text-[11px] text-[var(--text-muted)]">当前扫描的用户主目录</div>
            <div className="mono text-[var(--text-primary)] truncate" title={runtimeInfo?.user_profile ?? ""}>
              {runtimeInfo?.user_profile || "未获取到 USERPROFILE"}
            </div>
          </div>
        </div>

        <p className="text-[11.5px] text-[var(--text-muted)] leading-relaxed">
          提示：若你的 Windows 日常账户为非管理员标准账户，在 UAC 提权切换到另一个管理员账号启动时，上方主目录可能指向管理员目录；如有需要可在「扫描根目录」手动补充你的工作目录。
        </p>

        <div className="flex items-center justify-between gap-3 flex-wrap pt-0.5">
          <label className="flex items-center gap-2 text-xs text-[var(--text-secondary)] cursor-pointer">
            <input
              type="checkbox"
              checked={autoCheckUpdate}
              onChange={(e) => handleToggleAutoCheck(e.target.checked)}
              className="accent-[var(--accent-blue)] w-3.5 h-3.5"
            />
            <span>启动时后台静默检查更新（仅顶栏徽标提醒，绝不弹窗打扰）</span>
          </label>
          <div className="flex items-center gap-2 text-[11px]">
            <button
              type="button"
              onClick={() => openExternalUrl(updateResult?.lanzouUrl ?? "https://wwblz.lanzouu.com/b01i62h0hi")}
              className="glass-pill px-2.5 py-1 rounded-full text-[var(--text-secondary)] hover:text-[var(--text-primary)] inline-flex items-center gap-1 cursor-pointer"
            >
              <span>蓝奏云分流</span>
              <ExternalLink className="w-3 h-3" />
            </button>
            <button
              type="button"
              onClick={() => void handleCopyLanzouCode(updateResult?.lanzouCode ?? "11")}
              className="glass-pill px-2.5 py-1 rounded-full text-[var(--text-muted)] hover:text-[var(--text-primary)] inline-flex items-center gap-1 cursor-pointer"
            >
              {lanzouCopied ? <Check className="w-3 h-3 text-[var(--accent-green)]" /> : <Copy className="w-3 h-3" />}
              <span>{lanzouCopied ? "已复制提取码 11" : "提取码 11"}</span>
            </button>
          </div>
        </div>

        {updateResult && (
          <div
            data-testid="update-result-panel"
            className="rounded-xl p-3.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] space-y-3 text-xs"
          >
            <div className="flex items-center justify-between gap-3 flex-wrap">
              <div className="flex items-center gap-2 text-[var(--text-primary)]">
                <CheckCircle2 className="w-4 h-4 text-[var(--accent-green)] shrink-0" />
                {updateResult.hasUpdate ? (
                  <span>
                    发现新版本 <strong className="mono">v{updateResult.latestVersion}</strong>（当前 v{updateResult.currentVersion}
                    {updateResult.installMode
                      ? ` · ${updateResult.installMode === "installer" ? "安装版" : "绿色便携版"}`
                      : ""}
                    ）
                  </span>
                ) : (
                  <span>
                    当前已是最新版本（<strong className="mono">v{updateResult.currentVersion}</strong>
                    {updateResult.installMode
                      ? ` · ${updateResult.installMode === "installer" ? "安装版" : "绿色便携版"}`
                      : ""}
                    ）
                  </span>
                )}
              </div>
              {updateResult.hasUpdate && (
                <div className="flex items-center gap-2 flex-wrap">
                  <label className="inline-flex items-center gap-1.5 text-[11px] text-[var(--text-muted)] cursor-pointer mr-1">
                    <input
                      type="checkbox"
                      checked={preferMirror}
                      disabled={updatingNow}
                      onChange={(e) => setPreferMirror(e.target.checked)}
                      className="accent-[var(--accent-blue)] w-3.5 h-3.5"
                    />
                    <span>优先国内加速源</span>
                  </label>
                  {updateResult.downloadUrl && updateResult.checksumsUrl && (
                    <button
                      type="button"
                      disabled={updatingNow}
                      onClick={() => void handleDownloadAndInstall()}
                      className="glass-cta px-3.5 py-1.5 rounded-full text-xs font-semibold flex items-center gap-1.5 cursor-pointer disabled:opacity-50"
                    >
                      {updatingNow ? (
                        <Loader2 className="w-3.5 h-3.5 animate-spin" />
                      ) : (
                        <Download className="w-3.5 h-3.5" />
                      )}
                      <span>
                        {updatingNow
                          ? "正在更新…"
                          : `一键更新并重启${updateResult.assetSize ? ` (${formatBytes(updateResult.assetSize)})` : ""}`}
                      </span>
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => openExternalUrl(updateResult.releaseUrl)}
                    className="glass-pill px-3 py-1.5 rounded-full text-xs font-medium flex items-center gap-1 cursor-pointer shrink-0"
                  >
                    <span>GitHub</span>
                    <ExternalLink className="w-3 h-3" />
                  </button>
                </div>
              )}
            </div>

            {updateResult.hasUpdate && updateResult.releaseNotes && (
              <pre className="rounded-lg p-2.5 bg-[var(--glass-surface)] border border-[var(--glass-border-subtle)] text-[11px] text-[var(--text-secondary)] whitespace-pre-wrap max-h-40 overflow-y-auto scroller leading-relaxed">
                {updateResult.releaseNotes.slice(0, 1400)}
              </pre>
            )}

            {updateProgress && (
              <div className="space-y-1.5">
                <div className="flex items-center justify-between text-[11px] text-[var(--text-secondary)]">
                  <span>{updateProgress.message}</span>
                  <span className="num">
                    {updateProgress.total_bytes > 0
                      ? `${formatBytes(updateProgress.downloaded_bytes)} / ${formatBytes(updateProgress.total_bytes)} (${Math.round(updateProgress.pct)}%)`
                      : `${Math.round(updateProgress.pct)}%`}
                  </span>
                </div>
                <div className="h-1.5 rounded-full bg-[var(--glass-surface)] overflow-hidden">
                  <div
                    className="h-full progress-bar-fill rounded-full transition-all duration-200"
                    style={{ width: `${Math.max(3, Math.min(100, updateProgress.pct))}%` }}
                  />
                </div>
              </div>
            )}

            {updateApplyMsg && (
              <div className="text-[11.5px] text-[var(--accent-green)] font-medium">
                {updateApplyMsg}
              </div>
            )}
          </div>
        )}

        {updateError && (
          <div className="rounded-xl px-3.5 py-2.5 bg-[var(--accent-amber-soft)] border border-[var(--accent-amber-border)] flex items-center gap-2 text-xs text-[var(--accent-amber)]">
            <ShieldAlert className="w-4 h-4 shrink-0" />
            <span>{updateError}</span>
          </div>
        )}
      </section>

      {/* 本地配置迁移（JSON 导出 / 导入） */}
      <section
        data-testid="config-migration-card"
        className="glass-card rounded-2xl p-5 space-y-3"
      >
        <div className="flex items-start justify-between gap-4 flex-wrap">
          <div className="space-y-1">
            <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
              <Download className="w-4 h-4 text-[var(--accent-blue)]" />
              <span>本地配置迁移（导出 / 导入 JSON）</span>
            </div>
            <p className="text-xs text-[var(--text-muted)]">
              一键备份或恢复当前扫描根目录、排除路径、自定义模型目录、自定义扫描预设及主题偏好（不包含清理日志与凭据）。
            </p>
          </div>
          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              onClick={handleExportClick}
              className="btn-glass px-3.5 py-1.5 rounded-full text-xs font-medium inline-flex items-center gap-1.5 cursor-pointer"
            >
              <Download className="w-3.5 h-3.5" />
              <span>导出配置 JSON</span>
            </button>
            <button
              type="button"
              onClick={() => importInputRef.current?.click()}
              className="btn-glass px-3.5 py-1.5 rounded-full text-xs font-medium inline-flex items-center gap-1.5 cursor-pointer"
            >
              <Upload className="w-3.5 h-3.5" />
              <span>导入配置 JSON</span>
            </button>
            <input
              ref={importInputRef}
              type="file"
              accept=".json,application/json"
              onChange={handleImportFileChange}
              className="hidden"
              data-testid="config-import-input"
            />
          </div>
        </div>
        {configFeedback && (
          <div
            data-testid="config-migration-feedback"
            className={`rounded-xl px-3.5 py-2 text-xs flex items-center gap-2 border ${
              configFeedback.ok
                ? "bg-[var(--accent-green-soft)] border-[var(--accent-green-border)] text-[var(--accent-green)]"
                : "bg-[var(--accent-amber-soft)] border-[var(--accent-amber-border)] text-[var(--accent-amber)]"
            }`}
          >
            {configFeedback.ok ? (
              <CheckCircle2 className="w-3.5 h-3.5 shrink-0" />
            ) : (
              <ShieldAlert className="w-3.5 h-3.5 shrink-0" />
            )}
            <span>{configFeedback.text}</span>
          </div>
        )}
      </section>

      {/* CLI 联动说明 */}
      <section className="glass-card rounded-2xl p-5 space-y-2">
        <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
          <Terminal className="w-4 h-4 text-[var(--accent-blue)]" />
          <span>与命令行 agentsweep 共用同一 Rust 引擎</span>
        </div>
        <p className="text-xs text-[var(--text-muted)]">
          编程 Agent 或自动化脚本可直接调用 CLI 获取结构化 JSON，先出计划再经你确认执行：
        </p>
        <pre className="mono text-xs p-3 rounded-xl bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] text-[var(--text-primary)] overflow-x-auto">
          agentsweep.exe "D:\workspace" --caches --temp --json
        </pre>
      </section>
    </div>
  );
}
