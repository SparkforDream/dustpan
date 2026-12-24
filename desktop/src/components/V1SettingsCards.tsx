import {
  Bell,
  CheckCircle2,
  FileCode2,
  FolderOpen,
  FolderPlus,
  Globe,
  Loader2,
  Play,
  Plug,
  Power,
  RefreshCw,
  Save,
  ShieldAlert,
  ShieldCheck,
} from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import {
  configureSentinel,
  getOverrides,
  getPluginsDir,
  getSentinelStatus,
  installPluginFromDir,
  listPlugins,
  openOverridesFile,
  openPluginsDir,
  pickDirectory,
  runSentinelCheck,
  saveOverrides,
  testPlugin,
  togglePlugin,
} from "../api/engine";
import { useI18n, type LocalePref } from "../i18n";
import type {
  OverridesSummary,
  PluginSummary,
  PluginTestResult,
  SentinelCheckResult,
  SentinelStatus,
} from "../types";
import { formatBytes, formatTimestamp } from "../utils/format";

interface V1SettingsCardsProps {
  roots: string[];
}

export function V1SettingsCards({ roots }: V1SettingsCardsProps) {
  const { pref, setPref, t, isEn } = useI18n();

  // v0.8 Sentinel state
  const [sentinel, setSentinel] = useState<SentinelStatus | null>(null);
  const [sentinelBusy, setSentinelBusy] = useState(false);
  const [sentinelCheckRes, setSentinelCheckRes] = useState<SentinelCheckResult | null>(null);
  const [sentinelMsg, setSentinelMsg] = useState<{ ok: boolean; text: string } | null>(null);

  // v0.9 Overrides state
  const [overrides, setOverrides] = useState<OverridesSummary | null>(null);
  const [overrideDraft, setOverrideDraft] = useState("");
  const [overrideBusy, setOverrideBusy] = useState(false);
  const [overrideMsg, setOverrideMsg] = useState<{ ok: boolean; text: string } | null>(null);

  // v1.0 Plugins state
  const [plugins, setPlugins] = useState<PluginSummary[]>([]);
  const [pluginsDir, setPluginsDir] = useState("");
  const [pluginsBusy, setPluginsBusy] = useState(false);
  const [pluginTestMap, setPluginTestMap] = useState<Record<string, PluginTestResult>>({});
  const [pluginMsg, setPluginMsg] = useState<{ ok: boolean; text: string } | null>(null);

  const loadAll = useCallback(async () => {
    try {
      const [s, ov, pl, pdir] = await Promise.all([
        getSentinelStatus(),
        getOverrides(),
        listPlugins(),
        getPluginsDir(),
      ]);
      setSentinel(s);
      setOverrides(ov);
      setOverrideDraft(
        ov.raw_content ||
          'config_version = "dustpan-config/v1"\ndisabled_rules = []\n\n# [[rule_overrides]]\n# id = "rust-target"\n# stale_days = 14\n'
      );
      setPlugins(pl);
      setPluginsDir(pdir);
    } catch {
      /* ignore in mock mode */
    }
  }, []);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  const handleSaveSentinel = async () => {
    if (!sentinel) return;
    setSentinelBusy(true);
    setSentinelMsg(null);
    try {
      const updated = await configureSentinel(sentinel.config);
      setSentinel(updated);
      setSentinelMsg({
        ok: true,
        text: isEn
          ? `Sentinel saved (Task Scheduler registered: ${updated.task_registered ? "Yes" : "No"}).`
          : `哨兵配置已保存（任务计划已注册：${updated.task_registered ? "是" : "否"}）。`,
      });
    } catch (err) {
      setSentinelMsg({ ok: false, text: String(err) });
    } finally {
      setSentinelBusy(false);
    }
  };

  const handleCheckSentinelNow = async () => {
    setSentinelBusy(true);
    setSentinelMsg(null);
    try {
      const res = await runSentinelCheck(false);
      setSentinelCheckRes(res);
      const latest = await getSentinelStatus();
      setSentinel(latest);
      setSentinelMsg({
        ok: true,
        text:
          res.alerts.length === 0
            ? isEn
              ? `Checked ${res.snapshots.length} fixed volumes — all healthy.`
              : `已完成 ${res.snapshots.length} 个固定卷只读体检，全部水位健康。`
            : isEn
              ? `Triggered ${res.alerts.length} alert(s).`
              : `命中 ${res.alerts.length} 条水位提醒（仅只读报告，未改动任何文件）。`,
      });
    } catch (err) {
      setSentinelMsg({ ok: false, text: String(err) });
    } finally {
      setSentinelBusy(false);
    }
  };

  const handleSaveOverrides = async () => {
    setOverrideBusy(true);
    setOverrideMsg(null);
    try {
      const updated = await saveOverrides(overrideDraft);
      setOverrides(updated);
      setOverrideMsg({
        ok: true,
        text: isEn
          ? `Saved overrides.toml (${updated.disabled_rules.length} disabled, ${updated.rule_overrides.length} overridden).`
          : `已保存 overrides.toml（禁用 ${updated.disabled_rules.length} 条，覆写 ${updated.rule_overrides.length} 条）。`,
      });
    } catch (err) {
      setOverrideMsg({ ok: false, text: String(err) });
    } finally {
      setOverrideBusy(false);
    }
  };

  const handleImportPlugin = async () => {
    setPluginMsg(null);
    try {
      const dir = await pickDirectory();
      if (!dir) return;
      setPluginsBusy(true);
      const installed = await installPluginFromDir(dir);
      const next = await listPlugins();
      setPlugins(next);
      setPluginMsg({
        ok: true,
        text: isEn
          ? `Imported plugin "${installed.name}" (${installed.id}). Disabled by default — toggle ON to activate.`
          : `已导入插件「${installed.name}」(${installed.id})。默认停用，请核对后手动开启。`,
      });
    } catch (err) {
      setPluginMsg({ ok: false, text: String(err) });
    } finally {
      setPluginsBusy(false);
    }
  };

  const handleTogglePlugin = async (id: string, nextEnabled: boolean) => {
    setPluginsBusy(true);
    setPluginMsg(null);
    try {
      await togglePlugin(id, nextEnabled);
      setPlugins(await listPlugins());
    } catch (err) {
      setPluginMsg({ ok: false, text: String(err) });
    } finally {
      setPluginsBusy(false);
    }
  };

  const handleTestPlugin = async (id: string) => {
    setPluginsBusy(true);
    setPluginMsg(null);
    try {
      const res = await testPlugin(id, roots.length > 0 ? roots : ["."]);
      setPluginTestMap((prev) => ({ ...prev, [id]: res }));
      setPluginMsg({
        ok: res.audit.status === "ok",
        text: `[${id}] ${res.audit.status} (${res.audit.elapsed_ms} ms) — ${res.audit.detail}`,
      });
    } catch (err) {
      setPluginMsg({ ok: false, text: String(err) });
    } finally {
      setPluginsBusy(false);
    }
  };

  const langOptions: Array<{ value: LocalePref; label: string }> = [
    { value: "auto", label: t("settings.lang.auto") },
    { value: "zh-CN", label: "简体中文" },
    { value: "en-US", label: "English" },
  ];

  return (
    <div className="space-y-5">
      {/* v0.8 中英双语切换 */}
      <section data-testid="i18n-card" className="glass-card rounded-2xl p-5 space-y-3">
        <div className="flex items-center justify-between gap-3 flex-wrap">
          <div>
            <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
              <Globe className="w-4 h-4 text-[var(--accent-blue)]" />
              <span>{t("settings.lang.title")}</span>
            </div>
            <p className="text-xs text-[var(--text-muted)] mt-1">{t("settings.lang.desc")}</p>
          </div>
          <div className="flex items-center gap-1.5">
            {langOptions.map((opt) => (
              <button
                key={opt.value}
                type="button"
                onClick={() => setPref(opt.value)}
                className={`px-3 py-1.5 rounded-full text-xs font-medium cursor-pointer ${
                  pref === opt.value
                    ? "glass-pill-active text-[var(--accent-blue)]"
                    : "glass-pill text-[var(--text-secondary)]"
                }`}
              >
                {opt.label}
              </button>
            ))}
          </div>
        </div>
      </section>

      {/* v0.8 可选磁盘水位哨兵 */}
      <section data-testid="sentinel-card" className="glass-card rounded-2xl p-5 space-y-3.5">
        <div className="flex items-start justify-between gap-3 flex-wrap">
          <div>
            <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
              <Bell className="w-4 h-4 text-[var(--accent-amber)]" />
              <span>{t("settings.sentinel.title")}</span>
            </div>
            <p className="text-xs text-[var(--text-muted)] mt-1 leading-relaxed">
              {t("settings.sentinel.desc")}
            </p>
          </div>
          {sentinel && (
            <span
              className={`badge ${
                sentinel.task_registered ? "badge-green" : "badge-neutral"
              }`}
            >
              {sentinel.task_registered
                ? isEn
                  ? "Task Scheduled"
                  : "已注册周计划任务"
                : isEn
                  ? "Inactive"
                  : "未注册后台任务"}
            </span>
          )}
        </div>

        {sentinel && (
          <div className="space-y-3">
            <label className="flex items-center gap-2.5 text-xs text-[var(--text-primary)] cursor-pointer">
              <input
                type="checkbox"
                checked={sentinel.config.enabled}
                onChange={(e) =>
                  setSentinel({
                    ...sentinel,
                    config: { ...sentinel.config, enabled: e.target.checked },
                  })
                }
                className="accent-[var(--accent-blue)] w-4 h-4"
              />
              <span className="font-medium">{t("settings.sentinel.enable")}</span>
            </label>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <div className="rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)]">
                <label className="text-[11px] text-[var(--text-muted)] block mb-1">
                  {t("settings.sentinel.min_free")}
                </label>
                <input
                  type="number"
                  min={1}
                  max={2000}
                  value={sentinel.config.min_free_gb}
                  onChange={(e) =>
                    setSentinel({
                      ...sentinel,
                      config: {
                        ...sentinel.config,
                        min_free_gb: Math.max(1, Number(e.target.value) || 15),
                      },
                    })
                  }
                  className="w-full bg-transparent text-sm font-semibold num text-[var(--text-primary)] focus:outline-none"
                />
              </div>
              <div className="rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)]">
                <label className="text-[11px] text-[var(--text-muted)] block mb-1">
                  {t("settings.sentinel.weekly_growth")}
                </label>
                <input
                  type="number"
                  min={1}
                  max={2000}
                  value={sentinel.config.weekly_growth_gb}
                  onChange={(e) =>
                    setSentinel({
                      ...sentinel,
                      config: {
                        ...sentinel.config,
                        weekly_growth_gb: Math.max(1, Number(e.target.value) || 10),
                      },
                    })
                  }
                  className="w-full bg-transparent text-sm font-semibold num text-[var(--text-primary)] focus:outline-none"
                />
              </div>
            </div>

            <div className="flex items-center gap-2 flex-wrap">
              <button
                type="button"
                disabled={sentinelBusy}
                onClick={() => void handleSaveSentinel()}
                className="glass-pill px-3.5 py-1.5 rounded-full text-xs font-medium text-[var(--accent-blue)] inline-flex items-center gap-1.5 cursor-pointer disabled:opacity-50"
              >
                {sentinelBusy ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <Save className="w-3.5 h-3.5" />}
                <span>{t("settings.sentinel.save")}</span>
              </button>
              <button
                type="button"
                disabled={sentinelBusy}
                onClick={() => void handleCheckSentinelNow()}
                className="glass-pill px-3.5 py-1.5 rounded-full text-xs font-medium text-[var(--text-primary)] inline-flex items-center gap-1.5 cursor-pointer disabled:opacity-50"
              >
                <RefreshCw className="w-3.5 h-3.5" />
                <span>{t("settings.sentinel.check_now")}</span>
              </button>
              {sentinel.last_check_ts && (
                <span className="text-[11px] text-[var(--text-muted)] num">
                  {isEn ? "Last check:" : "上次体检："} {formatTimestamp(sentinel.last_check_ts)}
                </span>
              )}
            </div>

            {sentinelCheckRes && sentinelCheckRes.alerts.length > 0 && (
              <div className="rounded-xl p-3 bg-[var(--accent-amber-bg)] border border-[var(--accent-amber-border)] space-y-1 text-xs text-[var(--text-primary)]">
                {sentinelCheckRes.alerts.map((a, idx) => (
                  <div key={idx}>• {a.detail}</div>
                ))}
              </div>
            )}

            {sentinelMsg && (
              <div
                className={`text-xs ${
                  sentinelMsg.ok ? "text-[var(--accent-green)]" : "text-[var(--accent-rose)]"
                }`}
              >
                {sentinelMsg.text}
              </div>
            )}
          </div>
        )}
      </section>

      {/* v0.9 内置规则可覆写层 overrides.toml */}
      <section data-testid="overrides-card" className="glass-card rounded-2xl p-5 space-y-3">
        <div className="flex items-start justify-between gap-3 flex-wrap">
          <div>
            <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
              <FileCode2 className="w-4 h-4 text-[var(--accent-violet)]" />
              <span>{t("settings.overrides.title")}</span>
            </div>
            <p className="text-xs text-[var(--text-muted)] mt-1 leading-relaxed">
              {t("settings.overrides.desc")}
            </p>
          </div>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => void openOverridesFile()}
              className="glass-pill px-3 py-1.5 rounded-full text-xs text-[var(--text-secondary)] inline-flex items-center gap-1 cursor-pointer"
            >
              <FolderOpen className="w-3.5 h-3.5" />
              <span>{t("settings.overrides.open")}</span>
            </button>
            <button
              type="button"
              disabled={overrideBusy}
              onClick={() => void handleSaveOverrides()}
              className="glass-pill px-3 py-1.5 rounded-full text-xs font-medium text-[var(--accent-blue)] inline-flex items-center gap-1 cursor-pointer disabled:opacity-50"
            >
              {overrideBusy ? <Loader2 className="w-3.5 h-3.5 animate-spin" /> : <Save className="w-3.5 h-3.5" />}
              <span>{t("settings.overrides.save")}</span>
            </button>
          </div>
        </div>

        {overrides && (
          <div className="text-[11px] mono text-[var(--text-muted)] truncate">
            {overrides.path}
          </div>
        )}

        <textarea
          value={overrideDraft}
          onChange={(e) => setOverrideDraft(e.target.value)}
          rows={6}
          spellCheck={false}
          className="w-full rounded-xl p-3 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] text-xs mono text-[var(--text-primary)] focus:outline-none leading-relaxed"
        />

        {overrides && overrides.warnings.length > 0 && (
          <div className="text-xs text-[var(--accent-amber)] space-y-0.5">
            {overrides.warnings.map((w, i) => (
              <div key={i}>⚠ {w}</div>
            ))}
          </div>
        )}

        {overrideMsg && (
          <div
            className={`text-xs ${
              overrideMsg.ok ? "text-[var(--accent-green)]" : "text-[var(--accent-rose)]"
            }`}
          >
            {overrideMsg.text}
          </div>
        )}
      </section>

      {/* v1.0 L2 只读插件中心 (plugin-api/v1) */}
      <section data-testid="plugins-hub-card" className="glass-card rounded-2xl p-5 space-y-3.5">
        <div className="flex items-start justify-between gap-3 flex-wrap">
          <div>
            <div className="text-sm font-semibold text-[var(--text-primary)] flex items-center gap-2">
              <Plug className="w-4 h-4 text-[var(--accent-green)]" />
              <span>{t("settings.plugins.title")}</span>
            </div>
            <p className="text-xs text-[var(--text-muted)] mt-1 leading-relaxed">
              {t("settings.plugins.desc")}
            </p>
          </div>
          <div className="flex items-center gap-1.5 shrink-0">
            <button
              type="button"
              disabled={pluginsBusy}
              onClick={() => void handleImportPlugin()}
              className="glass-pill px-3 py-1.5 rounded-full text-xs font-medium text-[var(--accent-blue)] inline-flex items-center gap-1 cursor-pointer"
            >
              <FolderPlus className="w-3.5 h-3.5" />
              <span>{t("settings.plugins.import")}</span>
            </button>
            <button
              type="button"
              onClick={() => void openPluginsDir()}
              className="glass-pill px-3 py-1.5 rounded-full text-xs text-[var(--text-secondary)] inline-flex items-center gap-1 cursor-pointer"
            >
              <FolderOpen className="w-3.5 h-3.5" />
              <span>{t("settings.plugins.open_dir")}</span>
            </button>
          </div>
        </div>

        {pluginsDir && (
          <div className="text-[11px] mono text-[var(--text-muted)] truncate">{pluginsDir}</div>
        )}

        {plugins.length === 0 ? (
          <div className="text-xs text-[var(--text-muted)] rounded-xl p-4 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)]">
            {t("settings.plugins.empty")}
          </div>
        ) : (
          <div className="space-y-2.5">
            {plugins.map((p) => {
              const testRes = pluginTestMap[p.id];
              return (
                <div
                  key={p.id}
                  className="rounded-xl p-3.5 bg-[var(--glass-inset)] border border-[var(--glass-border-subtle)] space-y-2"
                >
                  <div className="flex items-start justify-between gap-3 flex-wrap">
                    <div className="min-w-0">
                      <div className="flex items-center gap-2 flex-wrap">
                        <span className="text-xs font-semibold text-[var(--text-primary)]">
                          {p.name}
                        </span>
                        <span className="badge badge-neutral mono">v{p.version}</span>
                        <span className="badge badge-blue mono">{p.api_version}</span>
                        {!p.valid && (
                          <span className="badge badge-rose">
                            {isEn ? "Invalid" : "清单无效"}
                          </span>
                        )}
                      </div>
                      <div className="text-[11px] text-[var(--text-muted)] mt-1">
                        {p.description || p.id}
                      </div>
                      <div className="text-[10.5px] mono text-[var(--text-muted)] mt-0.5 truncate">
                        {p.command} {p.args.join(" ")} · timeout {p.timeout_ms}ms
                      </div>
                      {p.error && (
                        <div className="text-[11px] text-[var(--accent-rose)] mt-1 flex items-center gap-1">
                          <ShieldAlert className="w-3.5 h-3.5 shrink-0" />
                          <span>{p.error}</span>
                        </div>
                      )}
                    </div>

                    <div className="flex items-center gap-1.5 shrink-0">
                      <button
                        type="button"
                        disabled={pluginsBusy || !p.valid}
                        onClick={() => void handleTestPlugin(p.id)}
                        className="glass-pill px-2.5 py-1 rounded-full text-[11px] text-[var(--text-secondary)] inline-flex items-center gap-1 cursor-pointer disabled:opacity-50"
                      >
                        <Play className="w-3 h-3" />
                        <span>{t("settings.plugins.test")}</span>
                      </button>
                      <button
                        type="button"
                        disabled={pluginsBusy || !p.valid}
                        onClick={() => void handleTogglePlugin(p.id, !p.enabled)}
                        className={`glass-pill px-3 py-1 rounded-full text-[11px] font-medium inline-flex items-center gap-1 cursor-pointer disabled:opacity-50 ${
                          p.enabled
                            ? "text-[var(--accent-green)]"
                            : "text-[var(--text-muted)]"
                        }`}
                      >
                        <Power className="w-3 h-3" />
                        <span>
                          {p.enabled
                            ? isEn
                              ? "Enabled"
                              : "已启用"
                            : isEn
                              ? "Disabled"
                              : "已停用"}
                        </span>
                      </button>
                    </div>
                  </div>

                  {testRes && (
                    <div className="text-[11px] px-2.5 py-1.5 rounded-lg bg-[var(--glass-surface)] border border-[var(--glass-border-subtle)] flex items-center justify-between gap-2">
                      <span className="flex items-center gap-1.5 text-[var(--text-primary)]">
                        {testRes.audit.status === "ok" ? (
                          <CheckCircle2 className="w-3.5 h-3.5 text-[var(--accent-green)] shrink-0" />
                        ) : (
                          <ShieldAlert className="w-3.5 h-3.5 text-[var(--accent-rose)] shrink-0" />
                        )}
                        <span>{testRes.audit.detail}</span>
                      </span>
                      <span className="num text-[var(--text-muted)] shrink-0">
                        {formatBytes(testRes.total_bytes)} · {testRes.audit.elapsed_ms} ms
                      </span>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}

        {pluginMsg && (
          <div
            className={`text-xs flex items-center gap-1.5 ${
              pluginMsg.ok ? "text-[var(--accent-green)]" : "text-[var(--accent-rose)]"
            }`}
          >
            <ShieldCheck className="w-3.5 h-3.5 shrink-0" />
            <span>{pluginMsg.text}</span>
          </div>
        )}
      </section>
    </div>
  );
}
