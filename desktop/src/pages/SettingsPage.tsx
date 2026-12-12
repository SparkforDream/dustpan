import {
  Bookmark,
  Box,
  CheckCircle2,
  ExternalLink,
  EyeOff,
  FileCode2,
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
  UserCheck,
} from "lucide-react";
import { useEffect, useState } from "react";
import {
  checkLatestRelease,
  getCustomRulesPath,
  openCustomRulesFile,
  openExternalUrl,
  pickDirectory,
} from "../api/engine";
import type {
  ColorSchemePref,
  ReleaseCheckResult,
  RuntimeInfo,
  ScanPreset,
  ScanRequest,
} from "../types";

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
}: SettingsPageProps) {
  const [rootInput, setRootInput] = useState("");
  const [excludeInput, setExcludeInput] = useState("");
  const [modelDirInput, setModelDirInput] = useState("");
  const [presetName, setPresetName] = useState("");
  const [rulesPath, setRulesPath] = useState<string>("");
  const [rulesFeedback, setRulesFeedback] = useState<string | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateResult, setUpdateResult] = useState<ReleaseCheckResult | null>(null);
  const [updateError, setUpdateError] = useState<string | null>(null);

  useEffect(() => {
    getCustomRulesPath()
      .then(setRulesPath)
      .catch(() => {});
  }, []);

  const handleOpenRules = async () => {
    setRulesFeedback(null);
    try {
      const p = await openCustomRulesFile();
      setRulesPath(p);
      setRulesFeedback("已打开外部规则模板，保存后重新扫描即可生效。");
    } catch (e) {
      setRulesFeedback(String(e));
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
    try {
      const current = runtimeInfo?.version ?? "0.4.0";
      const res = await checkLatestRelease(current);
      setUpdateResult(res);
    } catch (e) {
      setUpdateError(e instanceof Error ? e.message : String(e));
    } finally {
      setCheckingUpdate(false);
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
              ["include_caches", "全局开发缓存（含 Conda / Gradle / Maven / Go Mod）"],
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

      {/* 声明式外部规则扩展 rules.toml */}
      <section className="glass-card rounded-2xl p-5 space-y-3">
        <div className="flex items-center justify-between gap-3">
          <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
            <FileCode2 className="w-4 h-4 text-[var(--accent-green)]" />
            <span>声明式外部规则扩展（rules.toml）</span>
          </div>
          <button
            type="button"
            onClick={handleOpenRules}
            className="glass-pill px-3.5 py-1.5 rounded-full text-xs font-medium text-[var(--accent-blue)] cursor-pointer"
          >
            创建 / 编辑 rules.toml
          </button>
        </div>
        <p className="text-xs text-[var(--text-muted)]">
          无需重新编译，即可用 TOML 追加新 AI 工具或自定义缓存目录。所有外部规则强制默认不预选，系统目录、.git、User、sessions、credentials 与 Cookies 均会被安全护栏自动拦截。
        </p>
        {rulesPath && (
          <div className="rounded-xl px-3.5 py-2 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] text-[11px] mono text-[var(--text-secondary)] break-all">
            {rulesPath}
          </div>
        )}
        {rulesFeedback && (
          <div className="text-xs text-[var(--accent-green)]">{rulesFeedback}</div>
        )}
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
              Dustpan v{runtimeInfo?.version ?? "0.4.0"} ({runtimeInfo?.os_arch ?? "x86_64"}) · GNU AGPL-3.0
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

        {updateResult && (
          <div className="rounded-xl px-3.5 py-2.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] flex items-center justify-between gap-3 text-xs">
            <div className="flex items-center gap-2 text-[var(--text-primary)]">
              <CheckCircle2 className="w-4 h-4 text-[var(--accent-green)] shrink-0" />
              {updateResult.hasUpdate ? (
                <span>
                  发现新版本 <strong className="mono">v{updateResult.latestVersion}</strong>（当前 v{updateResult.currentVersion}）
                </span>
              ) : (
                <span>
                  当前已是最新版本（<strong className="mono">v{updateResult.currentVersion}</strong>）
                </span>
              )}
            </div>
            {updateResult.hasUpdate && (
              <button
                type="button"
                onClick={() => openExternalUrl(updateResult.releaseUrl)}
                className="btn-primary px-3 py-1 rounded-full text-xs font-medium flex items-center gap-1 cursor-pointer shrink-0"
              >
                <span>前往下载</span>
                <ExternalLink className="w-3 h-3" />
              </button>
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
