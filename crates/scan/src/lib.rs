//! 扫描：发现项目、识别产物、算清能腾出多少。
//!
//! 这一层的核心不是"找文件"，是**给每个结论配证据**。报告里每一项都必须能回答
//! 「凭什么认为它可以删」——`reason` 是给人看的原文，不是套话。
//!
//! ## 预选的三个条件
//!
//! ```text
//! preselected = strong && sleeping && no_recent_warning && estimate >= 1MB
//! ```
//!
//! - `strong`：规则有强判据（`inner` 命中 + 锁文件存在），不是光靠目录名
//! - `sleeping`：30 天没人动过
//! - 没有近期改动警告：7 天内写过的不预选
//! - 至少 1 MB：几百 KB 的目录删了没意义，只会污染清单
//!
//! ## 为什么量产物必须传空 stop_names
//!
//! `node_modules` 里可能有 `.git` 子目录（依赖里带了 git 仓库信息）。
//! 用全局 STOP_NAMES 遍历会把那些子树剪掉，273 MB 只量到 4.7 MB。

pub mod rules;

use std::collections::{HashMap, HashSet};

mod agenthome;
mod browser;
mod caches;
mod combo;
mod custom_rules;
mod duplicates;
mod frames;
mod heavy;
mod models;
mod overrides;
mod plugins;
mod tempdir;
mod vhdx;
mod worktrees;

pub use agenthome::{parse_timestamp_name, scan_agent_home};
pub use browser::scan_browser;
pub use caches::{scan_global_caches, scan_global_caches_with_progress};
pub use combo::{
    MIN_ORPHAN_VENV_BYTES, is_venv_dir, refine_shared_things, scan_orphan_venvs,
    venv_restore_hint,
};
pub use custom_rules::{
    CustomRuleAudit, CustomRulePack, audit_custom_rules, default_custom_rules_dir,
    default_custom_rules_path, ensure_rules_dir, ensure_sample_rules_file, import_custom_rule_pack,
    list_custom_rule_packs, scan_custom_rules, toggle_custom_rule_pack,
};
pub use duplicates::{
    DEFAULT_DUPLICATE_MIN_BYTES, DuplicateFile, DuplicateGroup, DuplicateReport,
    scan_duplicate_files,
};
pub use frames::scan_frames;
pub use heavy::{
    DEFAULT_HEAVY_BUDGET, DEFAULT_HEAVY_MIN_BYTES, HeavyNode, HeavyReport, draft_rule_pack_toml,
    scan_heavy_uncovered,
};
pub use models::scan_models;
pub use overrides::{
    CONFIG_VERSION as OVERRIDES_CONFIG_VERSION, OverridesConfig, OverridesSummary, RuleOverride,
    apply_overrides, default_overrides_path, ensure_sample_overrides_file, load_overrides_summary,
    parse_overrides_toml, save_overrides_content,
};
pub use plugins::{
    PLUGIN_API_VERSION, PluginManifest, PluginRunAudit, PluginSummary, default_plugins_dir,
    ensure_plugins_dir, install_plugin_from_dir, list_plugins, scan_plugins, test_single_plugin,
    toggle_plugin,
};
pub use tempdir::{default_temp_dir, scan_temp_dir};
pub use vhdx::{MIN_VHDX_BYTES, parse_lxss_registry, scan_vhdx};
pub use worktrees::{Class, classify_branch, scan_worktrees};

use agentsweep_core::{
    Action, Confidence, ReclaimItem, Report, Thing, ThingKind, Tier,
};
use agentsweep_fs::{self as wfs, WalkOptions};

use crate::rules::{ArtifactRule, Ecosystem, detect_project, detect_restore, rules_by_dir};

/// 7 天内有写入算"近期改动"。
pub const RECENT_SECONDS: f64 = 7.0 * 86400.0;
/// 30 天没动过算"沉睡"。
pub const SLEEP_DAYS: f64 = 30.0;
/// 小于这个体积不列出来——列了只是噪音。
pub const MIN_LIST_BYTES: u64 = 1_000_000;
/// 项目里可回收总量小于这个就不列。
pub const MIN_PROJECT_RECLAIM: u64 = 5_000_000;
/// 共享记账的参与门槛。
///
/// `collect_files` 要为每个文件多开一次句柄问 inode，实测 137k 文件要 27 秒。
/// 所以只让够大的项参与。
pub const SHARED_MIN_BYTES: u64 = 50_000_000;
/// 组合项要比分开删多腾出这么多才值得单列。
pub const COMBO_MIN_GAIN: u64 = 1_000_000_000;

/// 扫描配置。
#[derive(Debug, Clone)]
pub struct ScanConfig {
    pub roots: Vec<String>,
    /// 当前时间（Unix 秒）。测试可注入。
    pub now: f64,
    /// 遍历单个子树的条目上限。
    pub budget: Option<u64>,
    /// 共享记账的参与门槛，测试可调小。
    pub shared_min_bytes: u64,
    /// 组合项增益门槛，测试可调小。
    pub combo_min_gain: u64,
    /// 项目里可回收量的列出门槛，测试可调小。
    pub min_project_reclaim: u64,
    /// 孤儿虚拟环境最小列出体积，测试可调小。
    pub min_orphan_venv_bytes: u64,
    /// 纳入全局开发缓存。
    pub include_caches: bool,
    /// 纳入本地模型。
    pub include_models: bool,
    /// 纳入渲染帧。
    pub include_frames: bool,
    /// 纳入浏览器痕迹。
    pub include_browser: bool,
    /// 纳入 git worktree。
    pub include_worktrees: bool,
    /// 纳入系统 Temp 目录残留。
    pub include_temp: bool,
    /// 纳入 WSL2 / Docker Desktop 虚拟磁盘只读体检（Tier::Guide）。
    pub include_vhdx: bool,
    /// 自定义 Temp 目录路径（测试注入用，`None` 用系统默认）。
    pub temp_dir: Option<String>,
    /// Temp 条目最小列出体积，测试可调小。
    pub min_temp_bytes: u64,
    /// 虚拟磁盘最小列出体积，测试可调小。
    pub min_vhdx_bytes: u64,
    /// 模型权重最小列出体积，测试可调小。
    pub min_model_bytes: u64,
    /// 渲染帧候选目录图片字节门槛，测试可调小。
    pub min_frame_image_bytes: u64,
    /// 渲染帧序列最小体积门槛，测试可调小。
    pub min_frame_sequence_bytes: u64,
    /// 只扫 agent 数据目录。
    pub agent_home: bool,
    /// 用户配置的排除目录（白名单），命中及其子目录均跳过扫描与展示。
    pub exclude_paths: Vec<String>,
    /// 用户在设置中追加的自定义本地模型目录。
    pub custom_model_dirs: Vec<String>,
    /// 自定义外部规则文件路径（`None` 时读取默认 `%LOCALAPPDATA%\Dustpan\rules.toml`）。
    pub custom_rules_path: Option<String>,
    /// 模块化规则目录路径（`None` 时读取默认 `%LOCALAPPDATA%\Dustpan\rules.d`）。
    pub custom_rules_dir: Option<String>,
    /// 外部自定义规则最小列出体积，测试可调小。
    pub min_custom_rule_bytes: u64,
    /// 内置规则覆写文件路径（`None` 时读取 `%LOCALAPPDATA%\Dustpan\overrides.toml`）。
    pub overrides_path: Option<String>,
    /// L2 只读插件根目录（`None` 时读取 `%LOCALAPPDATA%\Dustpan\plugins`）。
    pub plugins_dir: Option<String>,
    /// 是否执行已启用的 L2 插件。
    pub include_plugins: bool,
}

impl ScanConfig {
    #[must_use]
    pub fn new(roots: Vec<String>) -> Self {
        Self {
            roots,
            now: wfs::now(),
            budget: Some(400_000),
            shared_min_bytes: SHARED_MIN_BYTES,
            combo_min_gain: COMBO_MIN_GAIN,
            min_project_reclaim: MIN_PROJECT_RECLAIM,
            min_orphan_venv_bytes: MIN_ORPHAN_VENV_BYTES,
            include_caches: false,
            include_models: false,
            include_frames: false,
            include_browser: false,
            include_worktrees: false,
            include_temp: false,
            include_vhdx: false,
            temp_dir: None,
            min_temp_bytes: MIN_LIST_BYTES,
            min_vhdx_bytes: vhdx::MIN_VHDX_BYTES,
            min_model_bytes: models::MIN_MODEL_BYTES,
            min_frame_image_bytes: frames::MIN_IMAGE_BYTES,
            min_frame_sequence_bytes: frames::MIN_SEQUENCE_BYTES,
            agent_home: false,
            exclude_paths: Vec::new(),
            custom_model_dirs: Vec::new(),
            custom_rules_path: None,
            custom_rules_dir: None,
            min_custom_rule_bytes: custom_rules::MIN_CUSTOM_RULE_BYTES,
            overrides_path: None,
            plugins_dir: None,
            include_plugins: true,
        }
    }
}

/// 一个项目目录。
#[derive(Debug, Clone)]
pub struct Project {
    pub path: String,
    /// 命中的项目标记文件。
    pub markers: Vec<String>,
    /// 从锁文件推出的恢复命令。
    pub restore: Option<&'static str>,
    /// 认出的产物。
    pub artifacts: Vec<Artifact>,
}

/// 一个识别出的产物目录。
#[derive(Debug, Clone)]
pub struct Artifact {
    pub path: String,
    pub rule: &'static ArtifactRule,
    pub bytes: u64,
    pub newest: Option<f64>,
    /// 判据强度：`inner` 命中 + 有锁文件才算强。
    pub strong: bool,
    pub restore: Option<String>,
    /// 硬链接记账后修正的"实际能腾出"。
    ///
    /// `None` 表示还没记账，或这个产物没有共享数据——两种情况的处理不同：
    /// 前者说明还没算，用 `bytes`；后者说明算过了确实没共享，也用 `bytes`。
    /// 用 `Some(0)` 区分不了这两种，所以用 `Option` 保持语义清楚。
    pub own_estimate: Option<u64>,
    /// 被别处持有、删了也腾不出来的字节。
    pub trapped: u64,
}

/// 项目扫描结果。
#[derive(Debug, Default)]
pub struct ProjectScan {
    pub things: Vec<Thing>,
    pub projects: Vec<Project>,
    pub scanned_dirs: u64,
    pub scanned_files: u64,
}

/// 扫这些根下的项目。
#[must_use]
pub fn scan_projects(cfg: &ScanConfig) -> ProjectScan {
    let mut out = scan_projects_raw(cfg);
    // 独立调用 scan_projects 时也在项目产物间做共享记账
    refine_shared_things(&mut out.things, cfg);
    out.things
        .sort_by_key(|x| std::cmp::Reverse(x.reclaimable()));
    out
}

/// 在已命中外层项目根（如 Tauri / Monorepo）后，允许继续下钻发现嵌套子项目（如 `desktop/src-tauri`）的最大相对目录层数。
const MAX_NESTED_PROJECT_DEPTH: u8 = 3;

fn scan_projects_raw(cfg: &ScanConfig) -> ProjectScan {
    let mut out = ProjectScan::default();
    let by_dir = rules_by_dir();
    let exclude_keys = wfs::prepare_exclude_keys(&cfg.exclude_paths);

    for root in &cfg.roots {
        if !wfs::is_dir(root) || wfs::is_excluded(root, &exclude_keys) {
            continue;
        }
        // `(目录路径, 相对外层项目根的嵌套深度)`：`None` 表示尚未进入任何项目根
        let mut stack: Vec<(String, Option<u8>)> = vec![(root.clone(), None)];
        let mut visited: HashSet<String> = HashSet::new();

        while let Some((dir, depth_in_project)) = stack.pop() {
            if wfs::is_excluded(&dir, &exclude_keys) {
                continue;
            }
            let key = dir.to_lowercase();
            if !visited.insert(key) {
                continue;
            }
            out.scanned_dirs += 1;
            let children = wfs::dir_children(&dir);
            let markers = detect_project(&children);

            let child_depth = if markers.is_empty() {
                depth_in_project.map(|d| d.saturating_add(1))
            } else {
                let project = scan_one_project(&dir, &children, &markers, cfg, &by_dir);
                out.scanned_files += project.artifacts.len() as u64;
                // 顶层项目即使暂无产物也保留记录（兼容既有契约）；嵌套子项目仅在存在实际产物时收录，避免工作区子 crate 刷屏
                if depth_in_project.is_none() || !project.artifacts.is_empty() {
                    out.projects.push(project);
                }
                Some(depth_in_project.map_or(1, |d| d.saturating_add(1)))
            };

            if child_depth.is_some_and(|d| d > MAX_NESTED_PROJECT_DEPTH) {
                continue;
            }

            // 继续向下发现独立项目或嵌套子项目（如 Tauri 的 `desktop/src-tauri/target`、Monorepo 子包），
            // 但跳过产物目录、隐藏目录（含 `.git`）与重解析点，避免无效遍历。
            for name in &children {
                if by_dir.contains_key(name.as_str()) {
                    continue;
                }
                if name.starts_with('.') {
                    continue;
                }
                let child = join(&dir, name);
                if wfs::is_reparse_point(&child) || wfs::is_excluded(&child, &exclude_keys) {
                    continue;
                }
                if !wfs::is_dir(&child) {
                    continue;
                }
                stack.push((child, child_depth));
            }
        }
    }

    for project in &out.projects {
        if let Some(thing) = project_to_thing(project, cfg) {
            out.things.push(thing);
        }
    }
    out
}

fn scan_one_project(
    dir: &str,
    children: &[String],
    markers: &[(String, Ecosystem)],
    cfg: &ScanConfig,
    by_dir: &HashMap<&'static str, Vec<&'static ArtifactRule>>,
) -> Project {
    let restore = detect_restore(children);
    let has_lockfile = restore.is_some();
    let mut artifacts = Vec::new();

    for name in children {
        let candidates = match by_dir.get(name.as_str()) {
            Some(c) => c,
            None => continue,
        };
        let full = join(dir, name);
        if !wfs::is_dir(&full) || wfs::is_reparse_point(&full) {
            continue;
        }
        // 哪个规则能认领这个目录。
        //
        // 判据分两种，缺一不可：
        // - `inner`：产物目录**里面**要有这个东西（`.venv/pyvenv.cfg`）
        // - `parent_marker`：项目根（也就是当前 dir）里要有这个文件
        //   （`target` 旁边得有 `Cargo.toml`）
        //
        // 只查 inner 会漏掉 target 这类「判据在父目录」的产物；
        // 只查 parent_marker 会让同一个项目里的 `build` 被 Maven 和 CMake 抢。
        let mut matched: Option<&'static ArtifactRule> = None;
        for rule in candidates {
            if !rule.inner.is_empty()
                && wfs::file_info(&join(&full, rule.inner)).is_none()
            {
                continue;
            }
            if !rule.parent_marker.is_empty()
                && !rules::parent_has(rule.parent_marker, children)
            {
                continue;
            }
            matched = Some(rule);
            break;
        }
        let Some(rule) = matched else {
            continue;
        };

        // 量产物：**必须传空 stop_names**，否则内部有 .git 会被截断
        let opts = WalkOptions {
            stop_names: HashSet::new(),
            budget: cfg.budget,
            ..Default::default()
        };
        let (res, _) = wfs::walk_tree(&full, &opts);
        if res.bytes < MIN_LIST_BYTES {
            continue;
        }

        artifacts.push(Artifact {
            path: full,
            rule,
            bytes: res.bytes,
            newest: res.newest,
            // 强判据：规则本身高置信，且有锁文件能给出恢复方式
            strong: rule.high && has_lockfile,
            restore: restore.map(str::to_string),
            own_estimate: None,
            trapped: 0,
        });
    }

    artifacts.sort_by_key(|x| std::cmp::Reverse(x.bytes));
    Project {
        path: dir.to_string(),
        markers: markers.iter().map(|(m, _)| m.clone()).collect(),
        restore,
        artifacts,
    }
}

fn project_to_thing(project: &Project, cfg: &ScanConfig) -> Option<Thing> {
    let mut items: Vec<ReclaimItem> = Vec::new();
    let mut newest_overall: Option<f64> = None;

    for art in &project.artifacts {
        let recent = art.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
        if art.newest > newest_overall {
            newest_overall = art.newest;
        }

        // 记账算过了就用修正值，没算过用目录占用
        let estimate = art.own_estimate.unwrap_or(art.bytes);

        let mut item = ReclaimItem {
            id: format!("art:{}", art.path),
            label: art.rule.label.to_string(),
            tier: Tier::Regenerable,
            bytes: art.bytes,
            estimate,
            estimate_is_lower_bound: art.own_estimate.is_some(),
            path: Some(art.path.clone()),
            action: Action::Delete {
                paths: vec![art.path.clone()],
            },
            restore: art.restore.clone(),
            reason: reason_for(art),
            preselected: false,
            confidence: if art.strong {
                Confidence::High
            } else {
                Confidence::Medium
            },
            rule_id: art.rule.id.to_string(),
            warnings: Vec::new(),
            covers: Vec::new(),
        };

        if art.trapped > 0 {
            item.warnings.push(format!(
                "另有 {} 是硬链接，和别处共享，单删这一项腾不出来",
                agentsweep_core::human(art.trapped)
            ));
        }
        if recent {
            item.warnings
                .push("7 天内有写入，所以不预选".to_string());
        }
        if !art.strong {
            item.warnings.push(
                "没找到锁文件，恢复命令不确定，所以不预选".to_string(),
            );
        }
        if art.rule.high && !art.strong {
            if let Some(hint) = rules::ecosystem_hint(art.rule.ecosystem) {
                item.warnings
                    .push(format!("没有锁文件；一般用 `{hint}` 重建"));
            }
        }
        // 硬链接陷阱到顶时即使预选也没意义：删了腾不出字节
        item.preselected = art.strong
            && !recent
            && item.estimate >= MIN_LIST_BYTES
            && item.estimate > 0;

        items.push(item);
    }

    if items.is_empty() {
        return None;
    }
    let total: u64 = items.iter().map(|i| i.estimate).sum();
    if total < cfg.min_project_reclaim {
        return None;
    }

    let age_days = newest_overall.map(|t| ((cfg.now - t) / 86400.0).max(0.0));
    Some(Thing {
        id: format!("project:{}", project.path),
        kind: ThingKind::Project,
        title: basename(&project.path),
        path: project.path.clone(),
        bytes: items.iter().map(|i| i.bytes).sum(),
        last_active: None,
        activity_source: "文件改动".to_string(),
        age_days,
        detail: Some(format!("{} 个产物", items.len())),
        markers: project.markers.clone(),
        items,
    })
}

fn reason_for(art: &Artifact) -> String {
    let mut parts = vec![format!(
        "{}（生态：{:?}）",
        art.rule.label, art.rule.ecosystem
    )];
    match &art.restore {
        Some(cmd) => parts.push(format!("恢复：{cmd}")),
        None => parts.push("没有锁文件，恢复命令不确定".to_string()),
    }
    parts.join("；")
}

pub(crate) fn join(dir: &str, name: &str) -> String {
    let sep = if dir.ends_with('\\') || dir.ends_with('/') {
        ""
    } else {
        "\\"
    };
    format!("{dir}{sep}{name}")
}

pub(crate) fn basename(path: &str) -> String {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .to_string()
}

/// 统一按白名单排除目录过滤扫描结果（既过滤顶层 Thing，也过滤内部子 ReclaimItem）。
#[must_use]
pub fn filter_excluded_things(things: Vec<Thing>, exclude_paths: &[String]) -> Vec<Thing> {
    if exclude_paths.is_empty() {
        return things;
    }
    let keys = wfs::prepare_exclude_keys(exclude_paths);
    if keys.is_empty() {
        return things;
    }
    let mut kept = Vec::with_capacity(things.len());
    for mut thing in things {
        if wfs::is_excluded(&thing.path, &keys) {
            continue;
        }
        thing.items.retain(|item| {
            item.path
                .as_deref()
                .is_none_or(|p| !wfs::is_excluded(p, &keys))
        });
        if !thing.items.is_empty() {
            kept.push(thing);
        }
    }
    kept
}

/// 顶层入口（并行调度各独立扫描器）。
#[must_use]
pub fn scan(cfg: &ScanConfig) -> Report {
    let started = cfg.now;
    let mut report = Report::new(cfg.roots.clone(), format!("@{started}"));

    // 第一批并行：项目/孤儿 venv + 全局开发缓存
    let (proj_opt, orphan_opt, caches_opt) = std::thread::scope(|s| {
        let proj_h = (!cfg.agent_home).then(|| s.spawn(|| scan_projects_raw(cfg)));
        let orphan_h = (!cfg.agent_home).then(|| s.spawn(|| scan_orphan_venvs(cfg)));
        let caches_h = cfg.include_caches.then(|| s.spawn(|| scan_global_caches(cfg)));

        (
            proj_h.and_then(|h| h.join().ok()),
            orphan_h.and_then(|h| h.join().ok()),
            caches_h.and_then(|h| h.join().ok()),
        )
    });

    if let Some(result) = proj_opt {
        report.things = result.things;
        report.scanned_dirs = result.scanned_dirs;
        report.scanned_files = result.scanned_files;
    }
    if let Some(orphans) = orphan_opt {
        report.things.extend(orphans);
    }
    if let Some((things, issues)) = caches_opt {
        report.things.extend(things);
        report.issues.extend(issues);
    }

    // 跨项目、孤儿 venv 与全局缓存做统一硬链接共享记账，并生成组合项
    if !cfg.agent_home {
        refine_shared_things(&mut report.things, cfg);
    }

    // 第二批并行：模型 / 渲染帧 / 浏览器 / worktrees / temp / vhdx / custom_rules / plugins / agent_home 彼此无依赖
    let (extras, plugins_opt) = std::thread::scope(|s| {
        let m_h = cfg.include_models.then(|| s.spawn(|| scan_models(cfg)));
        let f_h = cfg.include_frames.then(|| s.spawn(|| scan_frames(cfg)));
        let b_h = cfg.include_browser.then(|| s.spawn(|| scan_browser(cfg)));
        let w_h = cfg.include_worktrees.then(|| s.spawn(|| scan_worktrees(cfg)));
        let t_h = cfg.include_temp.then(|| s.spawn(|| scan_temp_dir(cfg)));
        let v_h = cfg.include_vhdx.then(|| s.spawn(|| scan_vhdx(cfg)));
        let c_h = s.spawn(|| scan_custom_rules(cfg));
        let a_h = cfg.agent_home.then(|| s.spawn(|| scan_agent_home(cfg)));
        let p_h = cfg.include_plugins.then(|| s.spawn(|| scan_plugins(cfg)));

        (
            [
                m_h.and_then(|h| h.join().ok()),
                f_h.and_then(|h| h.join().ok()),
                b_h.and_then(|h| h.join().ok()),
                w_h.and_then(|h| h.join().ok()),
                t_h.and_then(|h| h.join().ok()),
                v_h.and_then(|h| h.join().ok()),
                c_h.join().ok(),
                a_h.and_then(|h| h.join().ok()),
            ],
            p_h.and_then(|h| h.join().ok()),
        )
    });

    for (things, issues) in extras.into_iter().flatten() {
        report.things.extend(things);
        report.issues.extend(issues);
    }
    if let Some((p_things, p_issues, _audits)) = plugins_opt {
        report.things.extend(p_things);
        report.issues.extend(p_issues);
    }

    // 应用内置规则可覆写层（overrides.toml）
    apply_overrides(
        &mut report.things,
        &mut report.issues,
        cfg.overrides_path.as_deref(),
        cfg.now,
        cfg.min_custom_rule_bytes,
    );

    report.things = filter_excluded_things(report.things, &cfg.exclude_paths);
    report
        .things
        .sort_by_key(|x| std::cmp::Reverse(x.reclaimable()));
    report
}