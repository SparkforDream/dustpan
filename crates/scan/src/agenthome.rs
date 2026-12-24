//! agent 数据目录：DSH / Codex / Gemini / Claude Code / Cursor 的残留。
//!
//! 这是这个工具真正的存在理由——通用的磁盘清理工具不认识这些目录，
//! 而它们能到几十 GB。
//!
//! # 判断依据只有两条
//!
//! **一、名字。** 只认已知的、可再生的子目录（日志、缓存、快照、
//! 更新包）。不认识的子目录一律不碰——那些可能是用户的会话历史、
//! 附件、凭据。
//!
//! **二、时间戳。** 目录里的文件名或 mtime 能看出最后一次活动。
//! 但从名字里解出时间戳要非常小心：先确认它是**看上去像秒/毫秒的
//! 大整数**，再确认换算出来的日期落在合理区间。一个名字叫
//! `task-2024` 的目录，`2024` 不是时间戳。
//!
//! # 保护清单优先
//!
//! `sessions`、`attachments`、`vault`、`credentials` 这些名字在
//! 任何层级出现都直接跳过，不管规则怎么说。规则可以写错，
//! 这道闸不能。


use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs as wfs;

use crate::{RECENT_SECONDS, SLEEP_DAYS, ScanConfig};

/// 任何层级出现都不碰的目录名。
///
/// 这些里面装的是**不可再生的东西**：会话记录、附件、凭据。
/// 删了之后没有任何办法恢复，也不在任何备份里。
const PROTECTED: &[&str] = &[
    "sessions",
    "session",
    "attachments",
    "vault",
    "credentials",
    "keys",
    "profiles",
    "meme-packs",
    "workspace",
    "storages",
    "projects",
    "skills",
    "agents",
    "brain",
    "config",
    "globalstorage",
    "workspacestorage",
    "models",
    "blobs",
    "manifests",
];

/// 一条规则。
///
/// `path` 是**相对 agent 根的多级路径**，用 `/` 分层。
/// 早期版本只认一级目录名，结果本机 DSH 最大的一块（3.34 GB 的
/// `dsh-purge-community/install-recovery`）完全没被发现——它在第二层。
struct Rule {
    path: &'static str,
    label: &'static str,
    reason: &'static str,
    tier: Tier,
}

const RULES: &[Rule] = &[
    // ---- 一层 ----
    Rule {
        path: "install-recovery",
        label: "安装回滚包",
        reason: "升级时留的旧版本，回滚用完就没用了",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "cache",
        label: "缓存",
        reason: "可以重建的缓存",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "rewind-snapshots",
        label: "回溯快照",
        reason: "编辑器自动留的撤销快照",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "log",
        label: "日志",
        reason: "滚动日志",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "logs",
        label: "日志",
        reason: "滚动日志",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "debug",
        label: "调试输出",
        reason: "调试用的中间产物",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "shell-snapshots",
        label: "shell 快照",
        reason: "agent 执行 shell 时留的快照",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "paste-cache",
        label: "粘贴缓存",
        reason: "粘贴内容的临时副本",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "file-history",
        label: "文件历史",
        reason: "编辑前的文件快照",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "tmp",
        label: "临时目录",
        reason: "工具自己的临时文件",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "electron",
        label: "Electron 运行时",
        reason: "打包的运行时，重装会带回来",
        tier: Tier::Regenerable,
    },
    // ---- 二层：早期版本漏掉的大块 ----
    Rule {
        path: "dsh-purge-community/install-recovery",
        label: "安装回滚包（社区清理）",
        reason: "升级时留下的旧安装包，回滚用完即可删",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "dsh-update-checker-backups/plugins",
        label: "更新前的插件备份",
        reason: "更新器在动插件前拍的快照",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "dshm/cache",
        label: "插件市场缓存",
        reason: "市场索引与包的本地缓存",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "dsh-runtimes/dsh-primary-runtime",
        label: "运行时副本",
        reason: "内置运行时；删了会在下次启动时重新落地",
        tier: Tier::Regenerable,
    },
    Rule {
        path: ".token-monitor/rpc-cache/v1",
        label: "Token 监控 RPC 缓存",
        reason: "Gemini CLI / Antigravity 监控层的只读 RPC 缓存，删后自动重建",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "mcp-browser-profile",
        label: "浏览器自动化配置",
        reason: "MCP 用的独立浏览器配置；删了要重设登录",
        tier: Tier::Yours,
    },
];

/// 已知的 agent 数据根。
const AGENTS: &[(&str, &str)] = &[
    (".dsh", "DSH"),
    (".codex", "Codex"),
    (".gemini", "Gemini CLI"),
    (".claude", "Claude Code"),
    (".cursor", "Cursor"),
    (".continue", "Continue"),
    (".aider", "Aider"),
    (".opencode", "OpenCode"),
    (".goose", "Goose"),
    (".roo", "Roo Code"),
    (".cline", "Cline"),
    (".lmstudio", "LM Studio"),
];

/// Electron / AI IDE 在 AppData 下严格可重建的缓存与日志子目录。
///
/// 铁律：绝不列入 `User`（配置/快捷键/globalStorage/workspaceStorage）、
/// `Local Storage`、`Session Storage`、`IndexedDB`、`Cookies`、`Network`、`extensions`。
const IDE_SAFE_SUBDIRS: &[(&str, &str, &str)] = &[
    (
        "CachedExtensionVSIXs",
        "插件安装包缓存",
        "IDE 下载并解压后的旧版 .vsix 插件安装包缓存，已安装插件不受影响",
    ),
    (
        "Cache",
        "Chromium 页面缓存",
        "IDE 内置浏览器渲染缓存，下次打开界面自动重建",
    ),
    (
        "Code Cache",
        "JS / WASM 编译缓存",
        "IDE 前端脚本字节码编译缓存，下次启动自动重新生成",
    ),
    (
        "GPUCache",
        "GPU 着色器缓存",
        "图形管线着色器缓存，删后下次启动自动重建",
    ),
    (
        "DawnGraphiteCache",
        "WebGPU 图形缓存",
        "Chromium Dawn Graphite 图形缓存，可安全重建",
    ),
    (
        "DawnWebGPUCache",
        "WebGPU 着色器缓存",
        "Chromium Dawn WebGPU 着色器缓存，可安全重建",
    ),
    (
        "logs",
        "运行日志",
        "IDE 历史窗口与扩展宿主日志，不影响配置与项目状态",
    ),
    (
        "Crashpad/reports",
        "崩溃转储报告",
        "历史崩溃产生的 .dmp 转储文件，排查完即可安全清理",
    ),
];

/// 已知的 AI IDE / 编辑器 AppData 根目录（Roaming）与可选更新包目录（Local）。
struct IdeAppSpec {
    id: &'static str,
    name: &'static str,
    roaming_dir: &'static str,
    local_updater_rel: Option<&'static str>,
}

const IDE_APPS: &[IdeAppSpec] = &[
    IdeAppSpec {
        id: "cursor-ide",
        name: "Cursor IDE",
        roaming_dir: "Cursor",
        local_updater_rel: Some(r"cursor-updater\pending"),
    },
    IdeAppSpec {
        id: "vscode-ide",
        name: "VS Code",
        roaming_dir: "Code",
        local_updater_rel: None,
    },
    IdeAppSpec {
        id: "windsurf-ide",
        name: "Windsurf IDE",
        roaming_dir: "Windsurf",
        local_updater_rel: Some(r"windsurf-updater\pending"),
    },
    IdeAppSpec {
        id: "trae-ide",
        name: "Trae IDE",
        roaming_dir: "Trae",
        local_updater_rel: None,
    },
    IdeAppSpec {
        id: "trae-cn-ide",
        name: "Trae CN IDE",
        roaming_dir: "Trae CN",
        local_updater_rel: None,
    },
    IdeAppSpec {
        id: "kiro-ide",
        name: "Kiro IDE",
        roaming_dir: "Kiro",
        local_updater_rel: None,
    },
    IdeAppSpec {
        id: "antigravity-ide",
        name: "Antigravity IDE",
        roaming_dir: "Antigravity",
        local_updater_rel: None,
    },
];

/// agent 数据里低于这个体积不值得列。
const MIN_AGENT_BYTES: u64 = 5_000_000;

/// 扫所有已知 agent 数据目录与 AI IDE AppData 缓存残留。
#[must_use]
pub fn scan_agent_home(cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let home = crate::caches::home_dir();
    let exclude_keys = wfs::prepare_exclude_keys(&cfg.exclude_paths);
    let mut things = Vec::new();
    let issues = Vec::new();

    for (rel, name) in AGENTS {
        let root = format!("{home}\\{rel}");
        if !wfs::is_dir(&root) || wfs::is_excluded(&root, &exclude_keys) {
            continue;
        }

        // 先算总量
        let opts = wfs::WalkOptions {
            budget: cfg.budget,
            ..Default::default()
        };
        let (total, _) = wfs::walk_tree(&root, &opts);

        let mut items = Vec::new();
        for rule in RULES {
            // 规则里的多级路径用 `/` 分隔，转成 Windows 形式
            let path = format!("{root}\\{}", rule.path.replace('/', "\\"));
            if !wfs::is_dir(&path) || wfs::is_excluded(&path, &exclude_keys) {
                continue;
            }
            // 保护清单按最后一段判断：`a/sessions` 也要拦
            if let Some(last) = rule.path.rsplit('/').next() {
                if PROTECTED.contains(&last) {
                    continue;
                }
            }

            let (res, _) = wfs::walk_tree(&path, &opts);
            if res.bytes < MIN_AGENT_BYTES {
                continue;
            }
            let age_days = res.newest.map(|t| (((cfg.now - t) / 86400.0).max(0.0)).max(0.0));
            let sleeping = age_days.is_some_and(|d| d >= SLEEP_DAYS);
            let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);

            let mut item = ReclaimItem {
                id: format!("agent:{rel}:{}", rule.path.replace('/', "-")),
                label: rule.label.to_string(),
                tier: rule.tier,
                bytes: res.bytes,
                estimate: res.bytes,
                estimate_is_lower_bound: false,
                path: Some(path.clone()),
                action: Action::Delete {
                    paths: vec![path.clone()],
                },
                restore: Some("工具下次运行时自动重建".to_string()),
                reason: rule.reason.to_string(),
                // 「你的文件」级别的不预选——那不是能自动重建的东西
                preselected: rule.tier == Tier::Regenerable && !recent && sleeping,
                confidence: Confidence::High,
                rule_id: format!("agent-{}", rule.path.replace('/', "-")),
                warnings: Vec::new(),
                covers: Vec::new(),
            };
            if recent {
                item.warnings.push("7 天内有写入".to_string());
            } else if !sleeping {
                item.warnings.push(format!(
                    "最近 {} 天内有活动，所以不预选",
                    age_days.unwrap_or(0.0).round() as u64
                ));
            }
            items.push(item);
        }

        // 再看「带时间戳的子目录」：更新器备份常按时间戳命名
        for child in wfs::dir_children(&root) {
            if PROTECTED.contains(&child.as_str()) {
                continue;
            }
            if RULES.iter().any(|r| r.path == child) {
                continue;
            }
            let Some(ts) = parse_timestamp_name(&child) else {
                continue;
            };
            let age_days = (cfg.now - ts) / 86400.0;
            if age_days < SLEEP_DAYS {
                continue;
            }
            let path = format!("{root}\\{child}");
            if !wfs::is_dir(&path) {
                continue;
            }
            let (res, _) = wfs::walk_tree(&path, &opts);
            if res.bytes < MIN_AGENT_BYTES {
                continue;
            }
            items.push(ReclaimItem {
                id: format!("agent:{rel}:ts:{child}"),
                label: format!("按时间命名的旧目录（{age_days:.0} 天前）"),
                tier: Tier::Regenerable,
                bytes: res.bytes,
                estimate: res.bytes,
                estimate_is_lower_bound: false,
                path: Some(path.clone()),
                action: Action::Delete {
                    paths: vec![path.clone()],
                },
                restore: Some("工具下次运行时自动重建".to_string()),
                reason: format!("目录名里的时间戳是 {age_days:.0} 天前"),
                preselected: false, // 名字推断的，不预选
                confidence: Confidence::Medium,
                rule_id: "agent-timestamped".to_string(),
                warnings: vec!["按目录名推断时间，没验证内容".to_string()],
                covers: Vec::new(),
            });
        }

        if items.is_empty() {
            continue;
        }

        things.push(Thing {
            id: format!("agent:{rel}"),
            kind: ThingKind::AgentData,
            title: name.to_string(),
            path: root,
            bytes: total.bytes,
            last_active: None,
            activity_source: "文件改动".to_string(),
            age_days: total.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
            detail: Some(format!("{} 类可清数据", items.len())),
            markers: Vec::new(),
            items,
        });
    }

    // 扫描 Cursor / VS Code / Windsurf / Trae / Kiro 在 AppData 下的纯缓存与更新残留
    scan_ide_appdata(cfg, &exclude_keys, &mut things);

    // 扫描 JetBrains IDE 旧版 LocalAppData 缓存与日志（绝不触碰 Roaming 配置目录）
    scan_jetbrains_caches(cfg, &exclude_keys, &mut things);

    // 扫描 Cursor / VS Code / Windsurf / Trae / Antigravity 官方 `.obsolete` 标记的旧版扩展残留
    scan_ide_obsolete_extensions(&home, cfg, &exclude_keys, &mut things);

    things.sort_by_key(|x| std::cmp::Reverse(x.reclaimable()));
    (things, issues)
}

/// 解析 VS Code / Cursor 系 `extensions/.obsolete` JSON，仅返回安全无路径穿越的旧扩展目录名。
#[must_use]
pub fn parse_obsolete_extensions(json_text: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_text) else {
        return Vec::new();
    };
    let Some(obj) = val.as_object() else {
        return Vec::new();
    };
    obj.iter()
        .filter_map(|(k, v)| {
            if v.as_bool() != Some(true) {
                return None;
            }
            if k.is_empty()
                || k.contains(['/', '\\'])
                || k.contains("..")
                || k.starts_with('.')
            {
                return None;
            }
            Some(k.clone())
        })
        .collect()
}

fn scan_ide_obsolete_extensions(
    home: &str,
    cfg: &ScanConfig,
    exclude_keys: &[String],
    things: &mut Vec<Thing>,
) {
    const EXT_ROOTS: &[(&str, &str, &str)] = &[
        ("cursor", "Cursor 扩展旧版残留", r".cursor\extensions"),
        ("vscode", "VS Code 扩展旧版残留", r".vscode\extensions"),
        ("windsurf", "Windsurf 扩展旧版残留", r".windsurf\extensions"),
        ("trae", "Trae 扩展旧版残留", r".trae\extensions"),
        ("trae-cn", "Trae CN 扩展旧版残留", r".trae-cn\extensions"),
        ("antigravity", "Antigravity 扩展旧版残留", r".antigravity\extensions"),
    ];

    let opts = wfs::WalkOptions {
        budget: cfg.budget,
        ..Default::default()
    };

    for &(slug, title, rel) in EXT_ROOTS {
        let ext_root = format!("{home}\\{rel}");
        if !wfs::is_dir(&ext_root) || wfs::is_excluded(&ext_root, exclude_keys) {
            continue;
        }
        let obsolete_file = format!("{ext_root}\\.obsolete");
        let Ok(raw) = std::fs::read_to_string(wfs::long_path(&obsolete_file)) else {
            continue;
        };
        let names = parse_obsolete_extensions(&raw);
        if names.is_empty() {
            continue;
        }

        let mut paths = Vec::new();
        let mut total_bytes = 0u64;
        let mut newest: Option<f64> = None;
        for name in names {
            let full = format!("{ext_root}\\{name}");
            if !wfs::is_dir(&full) || wfs::is_excluded(&full, exclude_keys) {
                continue;
            }
            let (res, _) = wfs::walk_tree(&full, &opts);
            total_bytes = total_bytes.saturating_add(res.bytes);
            if let Some(t) = res.newest {
                newest = Some(newest.map_or(t, |cur| cur.max(t)));
            }
            paths.push(full);
        }
        if paths.is_empty() || total_bytes < MIN_AGENT_BYTES {
            continue;
        }
        let recent = newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
        let mut warnings = vec![format!(
            "仅清理 IDE 官方 .obsolete 清单中标记废弃的 {} 个旧版目录",
            paths.len()
        )];
        if recent {
            warnings.push("7 天内有扩展更新，建议重启 IDE 后再清理".to_string());
        }
        let item = ReclaimItem {
            id: format!("ide:{slug}:obsolete-extensions"),
            label: format!("已废弃旧版扩展目录（{} 个）", paths.len()),
            tier: Tier::Lossless,
            bytes: total_bytes,
            estimate: total_bytes,
            estimate_is_lower_bound: false,
            path: paths.first().cloned(),
            action: Action::Delete { paths },
            restore: Some("属于已升级或已卸载扩展的废弃副本，不影响当前已安装扩展".to_string()),
            reason: "依据编辑器自动写入的 extensions\\.obsolete 精确匹配，零误删风险".to_string(),
            preselected: !recent,
            confidence: Confidence::High,
            rule_id: "ide-obsolete-extensions".to_string(),
            warnings,
            covers: Vec::new(),
        };

        things.push(Thing {
            id: format!("ide:{slug}:obsolete"),
            kind: ThingKind::AgentData,
            title: title.to_string(),
            path: ext_root,
            bytes: total_bytes,
            last_active: None,
            activity_source: ".obsolete 清单".to_string(),
            age_days: newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
            detail: Some("IDE 标记废弃扩展残留 · 当前扩展 100% 保护".to_string()),
            markers: vec!["AI IDE".to_string()],
            items: vec![item],
        });
    }
}

/// 解析 JetBrains 目录名（如 `PyCharm2024.3` -> `("PyCharm", [2024, 3])`）。
#[must_use]
pub fn parse_jetbrains_version(name: &str) -> Option<(String, Vec<u32>)> {
    let idx = name.find(|c: char| c.is_ascii_digit())?;
    if idx == 0 {
        return None;
    }
    let product = &name[..idx];
    let ver_str = &name[idx..];
    let parts: Option<Vec<u32>> = ver_str
        .split('.')
        .map(|s| s.parse::<u32>().ok())
        .collect();
    let ver = parts?;
    if ver.is_empty() || ver[0] < 2015 || ver[0] > 2100 {
        return None;
    }
    Some((product.to_string(), ver))
}

fn scan_jetbrains_caches(cfg: &ScanConfig, exclude_keys: &[String], things: &mut Vec<Thing>) {
    let Ok(local_app) = std::env::var("LOCALAPPDATA") else {
        return;
    };
    let jb_root = format!("{}\\JetBrains", local_app.trim_end_matches(['\\', '/']));
    if !wfs::is_dir(&jb_root) || wfs::is_excluded(&jb_root, exclude_keys) {
        return;
    }

    let mut by_product: std::collections::HashMap<String, Vec<(Vec<u32>, String)>> =
        std::collections::HashMap::new();
    for child in wfs::dir_children(&jb_root) {
        if let Some((prod, ver)) = parse_jetbrains_version(&child) {
            by_product.entry(prod).or_default().push((ver, child));
        }
    }

    let opts = wfs::WalkOptions {
        budget: cfg.budget,
        ..Default::default()
    };

    for (prod, mut entries) in by_product {
        entries.sort_by(|a, b| b.0.cmp(&a.0));
        let mut items = Vec::new();
        let mut total_bytes: u64 = 0;
        let mut newest: Option<f64> = None;

        // 1. 已被新版本取代的旧版 LocalAppData 缓存目录
        for (_ver, old_dir) in entries.iter().skip(1) {
            let full = format!("{jb_root}\\{old_dir}");
            if !wfs::is_dir(&full) || wfs::is_excluded(&full, exclude_keys) {
                continue;
            }
            let (res, _) = wfs::walk_tree(&full, &opts);
            if res.bytes < MIN_AGENT_BYTES {
                continue;
            }
            total_bytes = total_bytes.saturating_add(res.bytes);
            if let Some(t) = res.newest {
                newest = Some(newest.map_or(t, |cur| cur.max(t)));
            }
            let age_days = res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0));
            let sleeping = age_days.is_some_and(|d| d >= SLEEP_DAYS);
            let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
            let mut item = ReclaimItem {
                id: format!("ide:jetbrains:{}:old:{old_dir}", prod.to_lowercase()),
                label: format!("旧版本地缓存目录（{old_dir}）"),
                tier: Tier::Regenerable,
                bytes: res.bytes,
                estimate: res.bytes,
                estimate_is_lower_bound: false,
                path: Some(full.clone()),
                action: Action::Delete { paths: vec![full] },
                restore: Some("若仍需启动旧版 IDE，下次启动会自动重建索引与缓存".to_string()),
                reason: format!(
                    "已检测到更新版本 {}，该目录为旧版 LocalAppData 索引与缓存残留（不含 Roaming 配置）",
                    entries[0].1
                ),
                preselected: !recent && sleeping,
                confidence: Confidence::High,
                rule_id: "ide-jetbrains-old-cache".to_string(),
                warnings: Vec::new(),
                covers: Vec::new(),
            };
            if recent {
                item.warnings
                    .push("7 天内有写入，你可能仍在并行使用该旧版本".to_string());
            }
            items.push(item);
        }

        // 2. 当前最新版本的纯日志目录（安全无副作用，不触发重新索引）
        if let Some((_, latest_dir)) = entries.first() {
            let log_path = format!("{jb_root}\\{latest_dir}\\log");
            if wfs::is_dir(&log_path) && !wfs::is_excluded(&log_path, exclude_keys) {
                let (res, _) = wfs::walk_tree(&log_path, &opts);
                if res.bytes >= MIN_AGENT_BYTES {
                    total_bytes = total_bytes.saturating_add(res.bytes);
                    if let Some(t) = res.newest {
                        newest = Some(newest.map_or(t, |cur| cur.max(t)));
                    }
                    let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
                    let mut item = ReclaimItem {
                        id: format!("ide:jetbrains:{}:log", prod.to_lowercase()),
                        label: format!("当前版运行日志（{latest_dir}\\log）"),
                        tier: Tier::Regenerable,
                        bytes: res.bytes,
                        estimate: res.bytes,
                        estimate_is_lower_bound: false,
                        path: Some(log_path.clone()),
                        action: Action::Delete {
                            paths: vec![log_path],
                        },
                        restore: Some("IDE 下次启动自动创建新日志".to_string()),
                        reason: "JetBrains IDE 历史运行与线程转储日志，不影响索引和配置".to_string(),
                        preselected: !recent,
                        confidence: Confidence::High,
                        rule_id: "ide-jetbrains-log".to_string(),
                        warnings: Vec::new(),
                        covers: Vec::new(),
                    };
                    if recent {
                        item.warnings
                            .push("7 天内有写入，建议先关闭 IDE 再清理".to_string());
                    }
                    items.push(item);
                }
            }
        }

        if items.is_empty() {
            continue;
        }
        items.sort_by_key(|i| std::cmp::Reverse(i.estimate));
        things.push(Thing {
            id: format!("ide:jetbrains:{}", prod.to_lowercase()),
            kind: ThingKind::AgentData,
            title: format!("JetBrains {prod}（本地缓存）"),
            path: jb_root.clone(),
            bytes: total_bytes,
            last_active: None,
            activity_source: "LocalAppData 缓存".to_string(),
            age_days: newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
            detail: Some(format!("{} 项可清缓存 · Roaming 配置已隔离", items.len())),
            markers: vec!["JetBrains IDE".to_string()],
            items,
        });
    }
}

fn scan_ide_appdata(cfg: &ScanConfig, exclude_keys: &[String], things: &mut Vec<Thing>) {
    let roaming = std::env::var("APPDATA")
        .ok()
        .map(|s| s.trim_end_matches(['\\', '/']).to_string());
    let local = std::env::var("LOCALAPPDATA")
        .ok()
        .map(|s| s.trim_end_matches(['\\', '/']).to_string());

    let opts = wfs::WalkOptions {
        budget: cfg.budget,
        ..Default::default()
    };

    for spec in IDE_APPS {
        let mut items = Vec::new();
        let mut total_bytes: u64 = 0;
        let mut newest: Option<f64> = None;
        let mut display_root: Option<String> = None;

        if let Some(ref appdata) = roaming {
            let ide_root = format!("{appdata}\\{}", spec.roaming_dir);
            if wfs::is_dir(&ide_root) && !wfs::is_excluded(&ide_root, exclude_keys) {
                display_root = Some(ide_root.clone());
                for &(sub_rel, label, reason) in IDE_SAFE_SUBDIRS {
                    let sub_path = format!("{ide_root}\\{}", sub_rel.replace('/', "\\"));
                    if !wfs::is_dir(&sub_path) || wfs::is_excluded(&sub_path, exclude_keys) {
                        continue;
                    }
                    let (res, _) = wfs::walk_tree(&sub_path, &opts);
                    if res.bytes < MIN_AGENT_BYTES {
                        continue;
                    }
                    total_bytes = total_bytes.saturating_add(res.bytes);
                    if let Some(t) = res.newest {
                        newest = Some(newest.map_or(t, |cur| cur.max(t)));
                    }
                    let age_days = res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0));
                    let sleeping = age_days.is_some_and(|d| d >= SLEEP_DAYS);
                    let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);

                    let slug = sub_rel.replace(['/', ' '], "-").to_lowercase();
                    let mut item = ReclaimItem {
                        id: format!("ide:{}:{slug}", spec.id),
                        label: label.to_string(),
                        tier: Tier::Regenerable,
                        bytes: res.bytes,
                        estimate: res.bytes,
                        estimate_is_lower_bound: false,
                        path: Some(sub_path.clone()),
                        action: Action::Delete {
                            paths: vec![sub_path],
                        },
                        restore: Some("IDE 下次启动或需要时自动重建".to_string()),
                        reason: reason.to_string(),
                        preselected: !recent && sleeping,
                        confidence: Confidence::High,
                        rule_id: format!("ide-{slug}"),
                        warnings: Vec::new(),
                        covers: Vec::new(),
                    };
                    if recent {
                        item.warnings
                            .push("7 天内有写入，清理前建议先关闭对应编辑器".to_string());
                    }
                    items.push(item);
                }
            }
        }

        if let (Some(local_dir), Some(updater_rel)) = (local.as_ref(), spec.local_updater_rel) {
            let upd_path = format!("{local_dir}\\{updater_rel}");
            if wfs::is_dir(&upd_path) && !wfs::is_excluded(&upd_path, exclude_keys) {
                let (res, _) = wfs::walk_tree(&upd_path, &opts);
                if res.bytes >= MIN_AGENT_BYTES {
                    total_bytes = total_bytes.saturating_add(res.bytes);
                    if let Some(t) = res.newest {
                        newest = Some(newest.map_or(t, |cur| cur.max(t)));
                    }
                    let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
                    let mut item = ReclaimItem {
                        id: format!("ide:{}:updater-pending", spec.id),
                        label: "待安装更新包残留".to_string(),
                        tier: Tier::Regenerable,
                        bytes: res.bytes,
                        estimate: res.bytes,
                        estimate_is_lower_bound: false,
                        path: Some(upd_path.clone()),
                        action: Action::Delete {
                            paths: vec![upd_path.clone()],
                        },
                        restore: Some("IDE 下次检查更新时会重新拉取".to_string()),
                        reason: "自动更新器下载的安装包缓存，不影响当前已安装版本".to_string(),
                        preselected: !recent,
                        confidence: Confidence::High,
                        rule_id: "ide-updater-pending".to_string(),
                        warnings: Vec::new(),
                        covers: Vec::new(),
                    };
                    if recent {
                        item.warnings
                            .push("7 天内刚下载，可能正等待下次重启更新".to_string());
                    }
                    items.push(item);
                    if display_root.is_none() {
                        display_root = Some(upd_path);
                    }
                }
            }
        }

        if items.is_empty() {
            continue;
        }
        items.sort_by_key(|i| std::cmp::Reverse(i.estimate));
        let root_path = display_root.unwrap_or_default();
        things.push(Thing {
            id: format!("ide:{}", spec.id),
            kind: ThingKind::AgentData,
            title: format!("{}（AppData 缓存）", spec.name),
            path: root_path,
            bytes: total_bytes,
            last_active: None,
            activity_source: "AppData 缓存".to_string(),
            age_days: newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
            detail: Some(format!("{} 类安全缓存 · 配置与会话已隔离", items.len())),
            markers: vec!["AI IDE".to_string()],
            items,
        });
    }
}

/// 从目录名里解时间戳。解不出返回 `None`。
///
/// 只在**整个名字就是一个大整数**或 `前缀-大整数` 时才认。
/// 这是刻意的保守：目录名里带数字的情况太多了，
/// `task-2024` 的 2024 不是时间戳。
#[must_use]
pub fn parse_timestamp_name(name: &str) -> Option<f64> {
    let digits = name
        .rsplit(['-', '_'])
        .next()
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))?;
    if digits.len() < 9 {
        return None;
    }
    let raw: i64 = digits.parse().ok()?;

    // 秒级 10 位（约 2001-2286），毫秒级 13 位
    let secs = match digits.len() {
        10 => raw,
        13 => raw / 1000,
        _ => return None,
    };

    // 合理性检查：落在 2001-01-01 到 2100-01-01 之间
    const LO: i64 = 978_307_200;
    const HI: i64 = 4_102_444_800;
    if !(LO..HI).contains(&secs) {
        return None;
    }
    Some(secs as f64)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_names_cover_dangerous_dirs() {
        for name in ["sessions", "attachments", "vault", "credentials"] {
            assert!(PROTECTED.contains(&name), "{name} 必须在保护清单里");
        }
    }

    #[test]
    fn rules_are_not_protected() {
        for r in RULES {
            let last = r.path.rsplit('/').next().unwrap_or(r.path);
            assert!(
                !PROTECTED.contains(&last),
                "规则 {} 撞上保护清单",
                r.path
            );
        }
    }

    #[test]
    fn parse_seconds_timestamp() {
        // 2026-12-01 00:00:00
        assert_eq!(parse_timestamp_name("1774569600"), Some(1_774_569_600.0));
    }

    #[test]
    fn parse_millis_timestamp() {
        assert_eq!(
            parse_timestamp_name("1774569600000"),
            Some(1_774_569_600.0)
        );
    }

    #[test]
    fn parse_prefixed_timestamp() {
        assert_eq!(parse_timestamp_name("backup-1774569600"), Some(1_774_569_600.0));
        assert_eq!(parse_timestamp_name("run_1774569600"), Some(1_774_569_600.0));
    }

    #[test]
    fn reject_short_numbers() {
        // 2024 不是时间戳
        assert_eq!(parse_timestamp_name("task-2024"), None);
        assert_eq!(parse_timestamp_name("2024"), None);
        assert_eq!(parse_timestamp_name("12345678"), None, "8 位不够");
    }

    #[test]
    fn reject_out_of_range() {
        // 10 位但换算出来是 1970 年
        assert_eq!(parse_timestamp_name("0000000100"), None);
        // 超出 2100 年
        assert_eq!(parse_timestamp_name("9999999999"), None);
    }

    #[test]
    fn reject_non_numeric() {
        assert_eq!(parse_timestamp_name("cache"), None);
        assert_eq!(parse_timestamp_name("v1.2.3"), None);
    }

    #[test]
    fn ide_rules_never_touch_user_state() {
        let forbidden = [
            "user",
            "globalstorage",
            "workspacestorage",
            "local storage",
            "session storage",
            "indexeddb",
            "cookies",
            "network",
            "extensions",
        ];
        for &(sub, _, _) in IDE_SAFE_SUBDIRS {
            let lower = sub.to_lowercase();
            for bad in forbidden {
                assert!(
                    !lower.contains(bad),
                    "IDE 规则绝不能触碰用户状态目录：{sub}"
                );
            }
        }
    }

    #[test]
    fn parses_jetbrains_product_versions() {
        assert_eq!(
            parse_jetbrains_version("PyCharm2024.3"),
            Some(("PyCharm".to_string(), vec![2024, 3]))
        );
        assert_eq!(
            parse_jetbrains_version("IntelliJIdea2025.1"),
            Some(("IntelliJIdea".to_string(), vec![2025, 1]))
        );
        assert_eq!(parse_jetbrains_version("Toolbox"), None);
        assert_eq!(parse_jetbrains_version("consentOptions"), None);
    }

    #[test]
    fn parses_ide_obsolete_extensions_json_safely() {
        let json = r#"{
            "ms-python.python-2024.1.0": true,
            "active.ext-1.0.0": false,
            "..\\escape": true,
            "nested/bad": true
        }"#;
        let parsed = parse_obsolete_extensions(json);
        assert_eq!(parsed, vec!["ms-python.python-2024.1.0".to_string()]);
    }
}