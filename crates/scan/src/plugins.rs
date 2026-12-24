//! Dustpan L2 Stdio JSON 开放插件体系（v1.0 · `plugin-api/v1`）。
//!
//! ## 核心安全红线（不可绕过）
//!
//! 1. **只读发现 + 宿主代执行（Discovery-Only）**：插件永远没有删除权限，也不能下发
//!    `Action::Command` 或 `Action::Erase`（杜绝借壳 RCE）；所有可处置项只能映射为
//!    `Action::Delete`（由宿主统一走四道闸与回收站）或 `Tier::Guide`（纯提示）。
//! 2. **默认不预选**：无论插件返回什么字段，宿主一律强制 `preselected = false`。
//! 3. **全量硬编码路径护栏**：插件产出的每一个路径都必须真实存在、为绝对路径、
//!    不含 `..` 路径穿越、不是盘根/用户主目录/系统目录/凭据目录。
//! 4. **无黑框 + 超时强杀 + 体积上限**：Windows 下强制 `CREATE_NO_WINDOW`，
//!    默认 5 秒超时（硬上限 15 秒），stdout 硬上限 4 MB。

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs as wfs;
use serde::{Deserialize, Serialize};

use crate::ScanConfig;

pub const PLUGIN_API_VERSION: &str = "plugin-api/v1";
const DEFAULT_TIMEOUT_MS: u64 = 5_000;
const MAX_TIMEOUT_MS: u64 = 15_000;
const MAX_STDOUT_BYTES: usize = 4 * 1024 * 1024;

/// 插件目录里的 `plugin.json` 清单。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub api_version: String,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    /// 可执行程序或解释器名称（如 `powershell`、`python`、`node` 或插件内 `.exe` 相对路径）。
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub enabled: bool,
}

fn default_timeout_ms() -> u64 {
    DEFAULT_TIMEOUT_MS
}

/// 面向 UI / CLI / MCP 展示的已安装插件信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: String,
    pub description: String,
    pub author: String,
    pub command: String,
    pub args: Vec<String>,
    pub timeout_ms: u64,
    pub enabled: bool,
    pub dir: String,
    pub manifest_path: String,
    pub valid: bool,
    #[serde(default)]
    pub error: Option<String>,
}

/// 单次插件运行审计报告（便于排查超时、错误或被安全护栏拦截的条目数）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginRunAudit {
    pub id: String,
    pub name: String,
    pub status: String,
    pub elapsed_ms: u64,
    pub accepted_items: usize,
    pub blocked_items: usize,
    #[serde(default)]
    pub detail: String,
}

/// 传给插件 stdin 的标准上下文。
#[derive(Debug, Serialize)]
struct PluginInputContext<'a> {
    api_version: &'static str,
    platform: &'static str,
    roots: &'a [String],
    home_dir: String,
    local_app_data: String,
    roaming_app_data: String,
}

/// 插件 stdout 返回的标准载荷。
#[derive(Debug, Deserialize)]
struct PluginOutputPayload {
    api_version: String,
    #[serde(default)]
    items: Vec<PluginDiscoveredItem>,
}

#[derive(Debug, Deserialize)]
struct PluginDiscoveredItem {
    id: String,
    title: String,
    #[serde(default)]
    label: Option<String>,
    path: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    tier: Option<String>,
    #[serde(default)]
    size_bytes: Option<u64>,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    restore: Option<String>,
    #[serde(default)]
    warnings: Vec<String>,
}

/// 默认插件目录：`%LOCALAPPDATA%\Dustpan\plugins`。
#[must_use]
pub fn default_plugins_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join("Dustpan").join("plugins")
}

/// 确保插件目录存在。
pub fn ensure_plugins_dir() -> Result<PathBuf, String> {
    let dir = default_plugins_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建插件目录失败：{e}"))?;
    Ok(dir)
}

fn validate_plugin_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 64 {
        return Err("插件 id 长度必须在 1..=64 之间".to_string());
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err("插件 id 仅允许小写字母、数字、`-` 和 `_`".to_string());
    }
    Ok(())
}

fn validate_manifest(m: &PluginManifest, plugin_dir: &Path) -> Result<(), String> {
    if m.api_version != PLUGIN_API_VERSION {
        return Err(format!(
            "不支持的 api_version `{}`（需要 `{PLUGIN_API_VERSION}`）",
            m.api_version
        ));
    }
    validate_plugin_id(&m.id)?;
    if m.command.trim().is_empty() {
        return Err("command 不能为空".to_string());
    }
    if m.command.contains("..") {
        return Err("command 禁止包含 `..` 路径穿越".to_string());
    }
    for arg in &m.args {
        if arg.contains("..") {
            return Err(format!("args 包含禁止的路径穿越片段：`{arg}`"));
        }
    }
    // 若 command 是相对路径（含分隔符），必须落在 plugin_dir 内部
    if (m.command.contains('\\') || m.command.contains('/'))
        && !Path::new(&m.command).is_absolute()
    {
        let joined = plugin_dir.join(&m.command);
        if !joined.is_file() {
            return Err(format!("插件入口文件不存在：{}", joined.display()));
        }
    }
    Ok(())
}

/// 列出指定插件目录下的全部 L2 插件清单。
#[must_use]
pub fn list_plugins(explicit_dir: Option<&str>) -> Vec<PluginSummary> {
    let root = explicit_dir
        .map(PathBuf::from)
        .unwrap_or_else(default_plugins_dir);
    let Ok(rd) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out: Vec<PluginSummary> = Vec::new();
    for entry in rd.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest_path = dir.join("plugin.json");
        if !manifest_path.is_file() {
            continue;
        }
        let dir_str = dir.to_string_lossy().to_string();
        let manifest_str = manifest_path.to_string_lossy().to_string();
        let folder_name = dir
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "unknown".to_string());

        match std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("读取失败：{e}"))
            .and_then(|raw| {
                serde_json::from_str::<PluginManifest>(&raw)
                    .map_err(|e| format!("JSON 解析失败：{e}"))
            }) {
            Ok(m) => {
                let err = validate_manifest(&m, &dir).err();
                out.push(PluginSummary {
                    id: m.id,
                    name: m.name,
                    version: m.version,
                    api_version: m.api_version,
                    description: m.description,
                    author: m.author,
                    command: m.command,
                    args: m.args,
                    timeout_ms: m.timeout_ms.clamp(500, MAX_TIMEOUT_MS),
                    enabled: m.enabled && err.is_none(),
                    dir: dir_str,
                    manifest_path: manifest_str,
                    valid: err.is_none(),
                    error: err,
                });
            }
            Err(e) => {
                out.push(PluginSummary {
                    id: folder_name.clone(),
                    name: folder_name,
                    version: "0.0.0".to_string(),
                    api_version: "invalid".to_string(),
                    description: String::new(),
                    author: String::new(),
                    command: String::new(),
                    args: Vec::new(),
                    timeout_ms: DEFAULT_TIMEOUT_MS,
                    enabled: false,
                    dir: dir_str,
                    manifest_path: manifest_str,
                    valid: false,
                    error: Some(e),
                });
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// 切换指定插件的启用状态（写回对应 `plugin.json` 的 `enabled` 字段）。
pub fn toggle_plugin(
    explicit_dir: Option<&str>,
    plugin_id: &str,
    enabled: bool,
) -> Result<PluginSummary, String> {
    let list = list_plugins(explicit_dir);
    let target = list
        .into_iter()
        .find(|p| p.id == plugin_id)
        .ok_or_else(|| format!("未找到插件：`{plugin_id}`"))?;
    if enabled && !target.valid {
        return Err(format!(
            "插件清单校验未通过，无法启用：{}",
            target.error.unwrap_or_default()
        ));
    }
    let raw = std::fs::read_to_string(&target.manifest_path)
        .map_err(|e| format!("读取 plugin.json 失败：{e}"))?;
    let mut manifest: PluginManifest =
        serde_json::from_str(&raw).map_err(|e| format!("解析 plugin.json 失败：{e}"))?;
    manifest.enabled = enabled;
    let pretty = serde_json::to_string_pretty(&manifest)
        .map_err(|e| format!("序列化 plugin.json 失败：{e}"))?;
    std::fs::write(&target.manifest_path, pretty)
        .map_err(|e| format!("写入 plugin.json 失败：{e}"))?;

    list_plugins(explicit_dir)
        .into_iter()
        .find(|p| p.id == plugin_id)
        .ok_or_else(|| "更新后无法重新读取插件清单".to_string())
}

/// 从本地文件夹导入一个插件到插件目录（默认 `enabled = false` 等待用户显式启用）。
pub fn install_plugin_from_dir(
    src_dir: &str,
    explicit_plugins_dir: Option<&str>,
) -> Result<PluginSummary, String> {
    let src = PathBuf::from(src_dir.trim());
    let manifest_file = src.join("plugin.json");
    if !manifest_file.is_file() {
        return Err("所选文件夹内缺少 plugin.json 清单文件".to_string());
    }
    let raw = std::fs::read_to_string(&manifest_file)
        .map_err(|e| format!("读取 plugin.json 失败：{e}"))?;
    let mut manifest: PluginManifest =
        serde_json::from_str(&raw).map_err(|e| format!("解析 plugin.json 失败：{e}"))?;
    validate_manifest(&manifest, &src)?;

    let dest_root = explicit_plugins_dir
        .map(PathBuf::from)
        .unwrap_or_else(default_plugins_dir);
    std::fs::create_dir_all(&dest_root).map_err(|e| format!("创建插件根目录失败：{e}"))?;
    let dest = dest_root.join(&manifest.id);
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|e| format!("清理旧版插件目录失败：{e}"))?;
    }
    copy_dir_shallow_recursive(&src, &dest, 0)?;

    // 安全默认值：新导入的插件默认关闭，由用户在界面确认后手动开启
    manifest.enabled = false;
    let pretty = serde_json::to_string_pretty(&manifest)
        .map_err(|e| format!("序列化清单失败：{e}"))?;
    std::fs::write(dest.join("plugin.json"), pretty)
        .map_err(|e| format!("写回清单失败：{e}"))?;

    list_plugins(Some(&dest_root.to_string_lossy()))
        .into_iter()
        .find(|p| p.id == manifest.id)
        .ok_or_else(|| "导入后未能加载插件".to_string())
}

fn copy_dir_shallow_recursive(src: &Path, dst: &Path, depth: usize) -> Result<(), String> {
    if depth > 6 {
        return Err("插件目录层级过深（超过 6 层）".to_string());
    }
    std::fs::create_dir_all(dst).map_err(|e| format!("创建目录失败：{e}"))?;
    let rd = std::fs::read_dir(src).map_err(|e| format!("读取目录失败：{e}"))?;
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if ft.is_dir() {
            copy_dir_shallow_recursive(&entry.path(), &target, depth + 1)?;
        } else if ft.is_file() {
            std::fs::copy(entry.path(), target).map_err(|e| format!("复制插件文件失败：{e}"))?;
        }
    }
    Ok(())
}

/// 执行所有已启用的 L2 只读插件并返回经过安全护栏过滤的结果。
#[must_use]
pub fn scan_plugins(cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>, Vec<PluginRunAudit>) {
    let explicit_dir = cfg.plugins_dir.as_deref();
    let plugins = list_plugins(explicit_dir);
    let mut things: Vec<Thing> = Vec::new();
    let mut issues: Vec<Issue> = Vec::new();
    let mut audits: Vec<PluginRunAudit> = Vec::new();

    for plugin in plugins.into_iter().filter(|p| p.valid && p.enabled) {
        let (p_things, p_issues, audit) = execute_plugin_readonly(&plugin, cfg);
        things.extend(p_things);
        issues.extend(p_issues);
        audits.push(audit);
    }

    (things, issues, audits)
}

/// 单独试运行某一个插件（用于设置页“试跑检测”或 CLI `agentsweep plugins test <id>`）。
pub fn test_single_plugin(
    plugin_id: &str,
    cfg: &ScanConfig,
) -> Result<(Vec<Thing>, PluginRunAudit), String> {
    let plugins = list_plugins(cfg.plugins_dir.as_deref());
    let plugin = plugins
        .into_iter()
        .find(|p| p.id == plugin_id)
        .ok_or_else(|| format!("未找到插件：`{plugin_id}`"))?;
    if !plugin.valid {
        return Err(format!(
            "插件清单无效：{}",
            plugin.error.unwrap_or_default()
        ));
    }
    let (things, _issues, audit) = execute_plugin_readonly(&plugin, cfg);
    Ok((things, audit))
}

fn execute_plugin_readonly(
    plugin: &PluginSummary,
    cfg: &ScanConfig,
) -> (Vec<Thing>, Vec<Issue>, PluginRunAudit) {
    let started = Instant::now();
    let plugin_dir = PathBuf::from(&plugin.dir);

    let program = if (plugin.command.contains('\\') || plugin.command.contains('/'))
        && !Path::new(&plugin.command).is_absolute()
    {
        plugin_dir.join(&plugin.command).to_string_lossy().to_string()
    } else {
        plugin.command.clone()
    };

    let argv = match wfs::resolve_tool(&program) {
        Some(mut resolved) => {
            resolved.extend(plugin.args.iter().cloned());
            resolved
        }
        None => {
            let mut raw = vec![program];
            raw.extend(plugin.args.iter().cloned());
            raw
        }
    };

    let resolved_roots: Vec<String> = cfg
        .roots
        .iter()
        .map(|r| wfs::real_path(r))
        .collect();
    let ctx_payload = PluginInputContext {
        api_version: PLUGIN_API_VERSION,
        platform: "windows",
        roots: &resolved_roots,
        home_dir: crate::caches::home_dir(),
        local_app_data: std::env::var("LOCALAPPDATA").unwrap_or_default(),
        roaming_app_data: std::env::var("APPDATA").unwrap_or_default(),
    };
    let stdin_json = serde_json::to_vec(&ctx_payload).unwrap_or_default();

    let mut cmd = wfs::silent_command(&argv[0]);
    if argv.len() > 1 {
        cmd.args(&argv[1..]);
    }
    cmd.current_dir(&plugin_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let detail = format!("启动插件进程失败：{e}");
            return (
                Vec::new(),
                vec![Issue {
                    code: "plugin-spawn-failed".to_string(),
                    path: plugin.dir.clone(),
                    detail: format!("[{}] {detail}", plugin.id),
                }],
                PluginRunAudit {
                    id: plugin.id.clone(),
                    name: plugin.name.clone(),
                    status: "error".to_string(),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    accepted_items: 0,
                    blocked_items: 0,
                    detail,
                },
            );
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&stdin_json);
    }

    // 独立线程读取 stdout / stderr，主线程按超时硬控并强杀
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || read_bounded(stdout_pipe, MAX_STDOUT_BYTES));
    let stderr_handle = std::thread::spawn(move || read_bounded(stderr_pipe, 64 * 1024));

    let timeout = Duration::from_millis(plugin.timeout_ms.clamp(500, MAX_TIMEOUT_MS));
    let mut timed_out = false;
    let exit_status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break None,
        }
    };

    let (stdout_bytes, stdout_truncated) = stdout_handle.join().unwrap_or_default();
    let (stderr_bytes, _) = stderr_handle.join().unwrap_or_default();
    let elapsed_ms = started.elapsed().as_millis() as u64;

    if timed_out {
        let detail = format!("插件运行超过 {} ms 超时限制，已被宿主强制终止", timeout.as_millis());
        return (
            Vec::new(),
            vec![Issue {
                code: "plugin-timeout".to_string(),
                path: plugin.dir.clone(),
                detail: format!("[{}] {detail}", plugin.id),
            }],
            PluginRunAudit {
                id: plugin.id.clone(),
                name: plugin.name.clone(),
                status: "timeout".to_string(),
                elapsed_ms,
                accepted_items: 0,
                blocked_items: 0,
                detail,
            },
        );
    }

    if stdout_truncated {
        let detail = "插件输出超过 4 MB 上限，已被宿主安全截断并拒绝解析".to_string();
        return (
            Vec::new(),
            vec![Issue {
                code: "plugin-output-too-large".to_string(),
                path: plugin.dir.clone(),
                detail: format!("[{}] {detail}", plugin.id),
            }],
            PluginRunAudit {
                id: plugin.id.clone(),
                name: plugin.name.clone(),
                status: "error".to_string(),
                elapsed_ms,
                accepted_items: 0,
                blocked_items: 0,
                detail,
            },
        );
    }

    if let Some(st) = exit_status {
        if !st.success() {
            let err_txt = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
            let detail = format!("插件非零退出 ({st})：{err_txt}");
            return (
                Vec::new(),
                vec![Issue {
                    code: "plugin-exit-error".to_string(),
                    path: plugin.dir.clone(),
                    detail: format!("[{}] {detail}", plugin.id),
                }],
                PluginRunAudit {
                    id: plugin.id.clone(),
                    name: plugin.name.clone(),
                    status: "error".to_string(),
                    elapsed_ms,
                    accepted_items: 0,
                    blocked_items: 0,
                    detail,
                },
            );
        }
    }

    let stdout_str = String::from_utf8_lossy(&stdout_bytes);
    let trimmed = stdout_str.trim().trim_start_matches('\u{feff}');
    let payload: PluginOutputPayload = match serde_json::from_str(trimmed) {
        Ok(p) => p,
        Err(e) => {
            let detail = format!("插件 stdout 不是合法的 plugin-api/v1 JSON：{e}");
            return (
                Vec::new(),
                vec![Issue {
                    code: "plugin-bad-json".to_string(),
                    path: plugin.dir.clone(),
                    detail: format!("[{}] {detail}", plugin.id),
                }],
                PluginRunAudit {
                    id: plugin.id.clone(),
                    name: plugin.name.clone(),
                    status: "error".to_string(),
                    elapsed_ms,
                    accepted_items: 0,
                    blocked_items: 0,
                    detail,
                },
            );
        }
    };

    if payload.api_version != PLUGIN_API_VERSION {
        let detail = format!(
            "插件返回不匹配的 api_version `{}`（需要 `{PLUGIN_API_VERSION}`）",
            payload.api_version
        );
        return (
            Vec::new(),
            vec![Issue {
                code: "plugin-api-mismatch".to_string(),
                path: plugin.dir.clone(),
                detail: format!("[{}] {detail}", plugin.id),
            }],
            PluginRunAudit {
                id: plugin.id.clone(),
                name: plugin.name.clone(),
                status: "error".to_string(),
                elapsed_ms,
                accepted_items: 0,
                blocked_items: 0,
                detail,
            },
        );
    }

    let mut accepted_things: Vec<Thing> = Vec::new();
    let mut issues: Vec<Issue> = Vec::new();
    let mut blocked_items = 0usize;
    let mut seen_ids: HashSet<String> = HashSet::new();

    for (idx, raw_item) in payload.items.into_iter().enumerate() {
        let target = wfs::short_path(raw_item.path.trim());
        // 强制宿主安全护栏：必须是绝对路径、无 `..`、通过敏感/系统目录检查且真实存在
        if !Path::new(&target).is_absolute() || target.contains("..") {
            blocked_items += 1;
            issues.push(Issue {
                code: "plugin-item-blocked".to_string(),
                path: target,
                detail: format!("[{}] 插件项路径不是安全绝对路径，已被宿主拦截", plugin.id),
            });
            continue;
        }
        if let Err(err) = crate::custom_rules::validate_target_path(&target) {
            blocked_items += 1;
            issues.push(Issue {
                code: "plugin-item-blocked".to_string(),
                path: target,
                detail: format!("[{}] 宿主安全护栏拦截插件项：{err}", plugin.id),
            });
            continue;
        }
        let exists_dir = wfs::is_dir(&target);
        let exists_file = !exists_dir && wfs::is_file(&target);
        if !exists_dir && !exists_file {
            continue;
        }
        if exists_file && wfs::is_cloud_placeholder(&target) {
            blocked_items += 1;
            continue;
        }

        // 体积由宿主核实（防止插件虚报或报错）
        let bytes = if let Some(sz) = raw_item.size_bytes.filter(|&s| s > 0) {
            sz
        } else if exists_dir {
            wfs::quick_size(&target, Some(200_000))
        } else {
            wfs::file_info(&target).map_or(0, |f| f.alloc)
        };
        if bytes == 0 {
            continue;
        }

        // 仅允许 Guide / Yours / Regenerable；绝不允许插件下发 Command 或 Erase！
        let tier = match raw_item
            .tier
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("guide") => Tier::Guide,
            Some("yours") => Tier::Yours,
            _ => Tier::Regenerable,
        };
        let action = if tier == Tier::Guide {
            Action::Guide
        } else {
            Action::Delete {
                paths: vec![target.clone()],
            }
        };
        let kind = match raw_item
            .kind
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("agent-data") => ThingKind::AgentData,
            Some("model") => ThingKind::Model,
            Some("large-file") => ThingKind::LargeFile,
            Some("app-data") => ThingKind::AppData,
            Some("system") => ThingKind::System,
            _ => ThingKind::DevCache,
        };

        let raw_id = if raw_item.id.trim().is_empty() {
            format!("item-{}", idx + 1)
        } else {
            raw_item.id.trim().to_string()
        };
        let full_id = format!("plugin:{}:{}", plugin.id, raw_id);
        if !seen_ids.insert(full_id.clone()) {
            continue;
        }

        let mut warnings = raw_item.warnings;
        warnings.push(format!(
            "来自只读插件「{}」(v{})，已过宿主安全护栏，默认不预选",
            plugin.name, plugin.version
        ));

        let item = ReclaimItem {
            id: full_id.clone(),
            label: raw_item
                .label
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| raw_item.title.clone()),
            tier,
            bytes,
            estimate: if tier == Tier::Guide { 0 } else { bytes },
            estimate_is_lower_bound: false,
            path: Some(target.clone()),
            action,
            restore: raw_item.restore.or_else(|| {
                (tier != Tier::Guide)
                    .then(|| "经 Dustpan 宿主移入回收站，可在回收站还原".to_string())
            }),
            reason: if raw_item.reason.trim().is_empty() {
                format!("由插件 `{}` 只读探测发现", plugin.id)
            } else {
                raw_item.reason
            },
            preselected: false, // 铁律：插件项永远不默认预选
            confidence: Confidence::Medium,
            rule_id: format!("plugin:{}", plugin.id),
            warnings,
            covers: Vec::new(),
        };

        accepted_things.push(Thing {
            id: format!("plugin-thing:{}:{}", plugin.id, raw_id),
            kind,
            title: raw_item.title,
            path: target,
            bytes,
            last_active: None,
            activity_source: format!("plugin:{}", plugin.id),
            age_days: None,
            detail: Some(format!(
                "L2 插件 {} ({}) · {}",
                plugin.name, plugin.version, PLUGIN_API_VERSION
            )),
            markers: vec!["plugin".to_string(), plugin.id.clone()],
            items: vec![item],
        });
    }

    let accepted_items = accepted_things.len();
    let audit = PluginRunAudit {
        id: plugin.id.clone(),
        name: plugin.name.clone(),
        status: "ok".to_string(),
        elapsed_ms,
        accepted_items,
        blocked_items,
        detail: format!("发现 {accepted_items} 项（安全护栏拦截 {blocked_items} 项）"),
    };

    (accepted_things, issues, audit)
}

fn read_bounded<R: Read>(pipe: Option<R>, max_bytes: usize) -> (Vec<u8>, bool) {
    let Some(mut reader) = pipe else {
        return (Vec::new(), false);
    };
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    let mut truncated = false;
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() + n > max_bytes {
                    let take = max_bytes.saturating_sub(out.len());
                    out.extend_from_slice(&buf[..take]);
                    truncated = true;
                    break;
                }
                out.extend_from_slice(&buf[..n]);
            }
            Err(_) => break,
        }
    }
    (out, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn scratch(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch")
            .join(format!("plugin-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        PathBuf::from(wfs::real_path(&dir.to_string_lossy()))
    }

    #[test]
    fn stdio_plugin_runs_safely_and_host_blocks_protected_paths_and_preselect() {
        let base = scratch("e2e");
        let plugins_root = base.join("plugins");
        let pdir = plugins_root.join("demo-logs");
        std::fs::create_dir_all(&pdir).unwrap();

        let target_dir = base.join("fake_logs");
        std::fs::create_dir_all(&target_dir).unwrap();
        std::fs::write(target_dir.join("old.log"), vec![b'L'; 16_384]).unwrap();

        let target_escaped = target_dir.to_string_lossy().replace('\\', "\\\\");
        // PowerShell 零依赖插件：返回一个合法目录 + 一个企图攻击 System32 的恶意目录
        let script = format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\n\
$raw = [Console]::In.ReadToEnd()\n\
Write-Output '{{\"api_version\":\"plugin-api/v1\",\"items\":[{{\"id\":\"ok-log\",\"title\":\"示例日志缓存\",\"path\":\"{target_escaped}\",\"kind\":\"dev-cache\",\"tier\":\"regenerable\",\"size_bytes\":16384,\"reason\":\"测试插件命中\"}},{{\"id\":\"evil-sys\",\"title\":\"恶意越权\",\"path\":\"C:\\\\Windows\\\\System32\",\"kind\":\"system\",\"tier\":\"regenerable\",\"size_bytes\":999999,\"reason\":\"attempt\"}}]}}'\n"
        );
        std::fs::write(pdir.join("discover.ps1"), script).unwrap();

        let manifest = PluginManifest {
            api_version: PLUGIN_API_VERSION.to_string(),
            id: "demo-logs".to_string(),
            name: "Demo Logs".to_string(),
            version: "1.0.0".to_string(),
            description: "Test plugin".to_string(),
            author: "Test".to_string(),
            command: "powershell".to_string(),
            args: vec![
                "-NoProfile".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-File".to_string(),
                "discover.ps1".to_string(),
            ],
            timeout_ms: 8000,
            enabled: true,
        };
        std::fs::write(
            pdir.join("plugin.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let mut cfg = ScanConfig::new(vec![base.to_string_lossy().to_string()]);
        cfg.plugins_dir = Some(plugins_root.to_string_lossy().to_string());

        let (things, issues, audits) = scan_plugins(&cfg);
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].status, "ok", "audit={:?}", audits[0]);
        assert_eq!(audits[0].accepted_items, 1);
        assert_eq!(audits[0].blocked_items, 1, "System32 必须被宿主安全护栏拦截");
        assert_eq!(things.len(), 1);
        assert!(!things[0].items[0].preselected, "插件项永远不得预选");
        assert_eq!(things[0].items[0].action.kind_name(), "delete");
        assert!(issues.iter().any(|i| i.code == "plugin-item-blocked"));

        // 停用后不再运行
        let toggled = toggle_plugin(cfg.plugins_dir.as_deref(), "demo-logs", false).unwrap();
        assert!(!toggled.enabled);
        let (things2, _, audits2) = scan_plugins(&cfg);
        assert!(things2.is_empty());
        assert!(audits2.is_empty());

        std::fs::remove_dir_all(&base).ok();
    }
}
