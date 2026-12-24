//! 物品模型：一个"东西"里有若干"可处置项"，每一项带证据。
//!
//! 这是整个工具的语义骨架，其它 crate 都依赖它。设计上有三条硬约束：
//!
//! 1. **`bytes` 与 `estimate` 必须分开。** `bytes` 是目录占用，`estimate` 是
//!    实际能腾出。硬链接让两者不等——pnpm 的 `node_modules` 每个文件都指向
//!    全局 store，删掉目录自己腾不出字节。
//!
//! 2. **`tier` 只表达"这属于谁的什么"，不表达"能不能执行"。** 早先把它当
//!    可执行性门槛，导致 `Erase` 被 `tier >= Guide` 误拦。可执行性由
//!    `preselected` 和计划构建单独管。
//!
//! 3. **`preselected` 是唯一"默认勾选"信号。** 任何识别器都只能通过它表达
//!    "我建议清这个"，不能靠 tier 暗示。

use serde::{Deserialize, Serialize};

/// 这个"东西"是什么类别。决定它出现在报告哪一段、用什么措辞。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThingKind {
    /// 一个代码项目（有 `.git` / `package.json` / `Cargo.toml` …）
    Project,
    /// 全局工具缓存（`~/.cargo`、`~/.npm`、`pnpm store` …）
    DevCache,
    /// agent 自己的数据目录（`.dsh`、`.codex`、`.claude` …）
    AgentData,
    /// git worktree 与分支
    GitWorktree,
    /// 渲染帧序列
    Media,
    /// 应用数据目录
    AppData,
    /// 本地模型权重
    Model,
    /// 系统类
    System,
    /// 大文件
    LargeFile,
    /// 虚拟磁盘（WSL2 / Docker Desktop `.vhdx`，仅指引）
    VirtualDisk,
    /// 浏览器
    Browser,
}

/// 这个项"属于谁的什么"。**不是**可执行性等级。
///
/// 排序按"这个决定的后果有多重"排，`Guide` 排最后是刻意的：
/// 它不产生字节，只是给人看的一句话。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[repr(u8)]
pub enum Tier {
    /// 删了完全无损：重复文件、空目录
    Lossless = 0,
    /// 删了能重建：构建产物、缓存、渲染帧（成片已存在时）
    Regenerable = 1,
    /// 是你的文件，删了要自己找回来：孤立 venv、没成片的帧序列
    Yours = 2,
    /// 只给一句话，不能执行
    Guide = 3,
    /// 不可逆且会影响日常：浏览器痕迹
    Erase = 4,
}

impl Tier {
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Lossless => "无损",
            Self::Regenerable => "可再生",
            Self::Yours => "你的文件",
            Self::Guide => "仅指引",
            Self::Erase => "永久清除",
        }
    }

    /// 能不能进计划被真正执行。
    ///
    /// `Erase` 能执行，但永不预选——它靠"必须显式选中"拦着，
    /// 不是靠"不可执行"。只有 `Guide` 是纯提示。
    #[must_use]
    pub fn executable(self) -> bool {
        self != Self::Guide
    }
}

/// 这一项要怎么处置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Action {
    /// 移入回收站。`paths` 是要移的目录/文件。
    Delete { paths: Vec<String> },
    /// 跑工具自带的清理命令（`npm cache clean` 这类）。
    ///
    /// 整删缓存会让所有项目下次都要重装，跑工具命令只删没人引用的部分。
    Command {
        argv: Vec<String>,
        /// 命令在哪个目录跑。`None` 表示用户主目录。
        cwd: Option<String>,
        /// 命令会清理的路径，用于安全检查与事前后对比。
        targets: Vec<String>,
    },
    /// 移除 git worktree。
    GitWorktreeRemove { repo: String, path: String },
    /// 删 git 分支。
    GitBranchDelete { repo: String, branch: String },
    /// 一起处理若干项。`members` 是成员的 id。
    ///
    /// 组内各项互相持有同一批硬链接，只有整组删那些字节才真正释放。
    Compound { members: Vec<String> },
    /// 在 sqlite 库里执行白名单语句再 VACUUM。不删文件。
    Erase { db: String, statements: Vec<String> },
    /// 只提示，不做任何事。
    Guide,
}

impl Action {
    #[must_use]
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Delete { .. } => "delete",
            Self::Command { .. } => "command",
            Self::GitWorktreeRemove { .. } => "git-worktree-remove",
            Self::GitBranchDelete { .. } => "git-branch-delete",
            Self::Compound { .. } => "compound",
            Self::Erase { .. } => "erase",
            Self::Guide => "guide",
        }
    }

    /// 这个动作会碰到的路径，供安全检查用。
    #[must_use]
    pub fn touched_paths(&self) -> Vec<&str> {
        match self {
            Self::Delete { paths } => paths.iter().map(String::as_str).collect(),
            Self::Command { targets, .. } => targets.iter().map(String::as_str).collect(),
            Self::GitWorktreeRemove { path, .. } => vec![path.as_str()],
            Self::Erase { db, .. } => vec![db.as_str()],
            Self::GitBranchDelete { .. } | Self::Compound { .. } | Self::Guide => Vec::new(),
        }
    }
}

/// 一个可处置项。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReclaimItem {
    pub id: String,
    pub label: String,
    pub tier: Tier,
    /// 目录/文件占用。可能与 `estimate` 差很多（硬链接）。
    pub bytes: u64,
    /// 实际能腾出多少字节。
    pub estimate: u64,
    /// 这个数是下界（因为有一部分被共享，单删腾不出来）。
    #[serde(default)]
    pub estimate_is_lower_bound: bool,
    /// 主路径，用于展示与撤回。
    pub path: Option<String>,
    pub action: Action,
    /// 删了之后怎么恢复。`None` 表示没法自动恢复。
    pub restore: Option<String>,
    /// 为什么建议处置它——证据原文，不是套话。
    pub reason: String,
    #[serde(default)]
    pub preselected: bool,
    #[serde(default)]
    pub confidence: Confidence,
    pub rule_id: String,
    /// 附加说明：风险、共享提示、为什么没预选。
    #[serde(default)]
    pub warnings: Vec<String>,
    /// 被这个项包含的子项 id。子项不再单独计字节。
    #[serde(default)]
    pub covers: Vec<String>,
}

/// 证据强度。决定能不能预选。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Confidence {
    Low,
    #[default]
    Medium,
    High,
}

impl ReclaimItem {
    /// 这一项能不能被自动执行。
    ///
    /// 三个条件缺一不可：tier 可执行、动作不是纯提示、字节数不是 0。
    #[must_use]
    pub fn executable(&self) -> bool {
        self.tier.executable() && self.action.kind_name() != "guide"
    }
}

/// 一个"东西"：报告里的一段，包含若干可处置项。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Thing {
    pub id: String,
    pub kind: ThingKind,
    pub title: String,
    pub path: String,
    /// 全部子项占用的简单加总。仅用于展示，"能腾出多少"看 `reclaimable`。
    pub bytes: u64,
    pub last_active: Option<String>,
    pub activity_source: String,
    pub age_days: Option<f64>,
    pub detail: Option<String>,
    #[serde(default)]
    pub markers: Vec<String>,
    pub items: Vec<ReclaimItem>,
}

impl Thing {
    /// 本 thing 最多能腾出多少。
    ///
    /// 两条排除规则，理由不同：
    /// - `Guide` 不产生字节，计入是假的
    /// - 被 `covers` 覆盖的不重复计，否则同一批字节算两遍
    ///
    /// `Erase` 要计入：清浏览器记录确实会缩小 sqlite 文件，
    /// 只是它永远不预选（预选由 `preselected` 单独控制）。
    #[must_use]
    pub fn reclaimable(&self) -> u64 {
        let covered: std::collections::HashSet<&str> = self
            .items
            .iter()
            .flat_map(|it| it.covers.iter().map(String::as_str))
            .collect();
        self.items
            .iter()
            .filter(|it| it.tier != Tier::Guide && !covered.contains(it.id.as_str()))
            .map(|it| it.estimate)
            .sum()
    }

    #[must_use]
    pub fn preselected_bytes(&self) -> u64 {
        self.items
            .iter()
            .filter(|it| it.preselected)
            .map(|it| it.estimate)
            .sum()
    }

    /// 是否"沉睡"：很久没人动过。只有沉睡的项目产物才值得预选。
    #[must_use]
    pub fn sleeping(&self) -> bool {
        self.age_days.is_some_and(|d| d >= 30.0)
    }
}

fn default_report_schema_version() -> String {
    Report::SCHEMA_VERSION.to_string()
}

/// 一次扫描的完整结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub schema: String,
    /// 面向外部脚本与自动化消费的冻结语义契约版本号。
    #[serde(default = "default_report_schema_version")]
    pub schema_version: String,
    pub as_of: String,
    pub roots: Vec<String>,
    #[serde(default)]
    pub scanned_files: u64,
    #[serde(default)]
    pub scanned_dirs: u64,
    /// 扫描过程中的降级：预算用尽、目录读不到、帧数不可信……
    #[serde(default)]
    pub issues: Vec<Issue>,
    pub things: Vec<Thing>,
}

impl Report {
    pub const SCHEMA: &'static str = "agentsweep.report.v1";
    pub const SCHEMA_VERSION: &'static str = "1.0.0";

    #[must_use]
    pub fn new(roots: Vec<String>, as_of: String) -> Self {
        Self {
            schema: Self::SCHEMA.to_string(),
            schema_version: Self::SCHEMA_VERSION.to_string(),
            as_of,
            roots,
            scanned_files: 0,
            scanned_dirs: 0,
            issues: Vec::new(),
            things: Vec::new(),
        }
    }

    #[must_use]
    pub fn totals(&self) -> Totals {
        let covered: std::collections::HashSet<&str> = self
            .things
            .iter()
            .flat_map(|t| t.items.iter())
            .flat_map(|it| it.covers.iter().map(String::as_str))
            .collect();
        let reclaimable: u64 = self
            .things
            .iter()
            .flat_map(|t| t.items.iter())
            .filter(|it| it.tier != Tier::Guide && !covered.contains(it.id.as_str()))
            .map(|it| it.estimate)
            .sum();
        Totals {
            things: self.things.len(),
            items: self.things.iter().map(|t| t.items.len()).sum(),
            bytes: self.things.iter().map(|t| t.bytes).sum(),
            reclaimable,
            preselected: self.things.iter().map(Thing::preselected_bytes).sum(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Totals {
    pub things: usize,
    pub items: usize,
    pub bytes: u64,
    pub reclaimable: u64,
    pub preselected: u64,
}

/// 扫描过程中的一条降级记录。**必须如实上报**，不能静默吞掉。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub code: String,
    pub path: String,
    #[serde(default)]
    pub detail: String,
}

/// 人类可读的字节数。
#[must_use]
pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, tier: Tier, estimate: u64) -> ReclaimItem {
        ReclaimItem {
            id: id.to_string(),
            label: id.to_string(),
            tier,
            bytes: estimate,
            estimate,
            estimate_is_lower_bound: false,
            path: None,
            action: Action::Guide,
            restore: None,
            reason: String::new(),
            preselected: false,
            confidence: Confidence::High,
            rule_id: "test".to_string(),
            warnings: Vec::new(),
            covers: Vec::new(),
        }
    }

    fn thing(items: Vec<ReclaimItem>) -> Thing {
        Thing {
            id: "t".to_string(),
            kind: ThingKind::Project,
            title: "t".to_string(),
            path: String::new(),
            bytes: 0,
            last_active: None,
            activity_source: String::new(),
            age_days: None,
            detail: None,
            markers: Vec::new(),
            items,
        }
    }

    #[test]
    fn guide_does_not_count_as_reclaimable() {
        let t = thing(vec![item("g", Tier::Guide, 999)]);
        assert_eq!(t.reclaimable(), 0, "Guide 不产生字节");
    }

    #[test]
    fn erase_counts_but_is_not_preselected() {
        let mut it = item("e", Tier::Erase, 600);
        it.preselected = false;
        let t = thing(vec![it]);
        assert_eq!(t.reclaimable(), 600, "Erase 确实会腾出空间");
        assert_eq!(t.preselected_bytes(), 0, "但绝不预选");
    }

    #[test]
    fn covered_item_is_not_double_counted() {
        let mut parent = item("p", Tier::Regenerable, 1000);
        parent.covers = vec!["c".to_string()];
        let child = item("c", Tier::Regenerable, 800);
        let t = thing(vec![parent, child]);
        assert_eq!(t.reclaimable(), 1000, "子项已被父项覆盖，不能重复计");
    }

    #[test]
    fn tier_ordering_is_intentional() {
        assert!(Tier::Lossless < Tier::Regenerable);
        assert!(Tier::Regenerable < Tier::Yours);
        assert!(Tier::Yours < Tier::Guide);
        assert!(Tier::Guide < Tier::Erase, "Erase 排在 Guide 之后是刻意的");
    }

    #[test]
    fn erase_is_executable_guide_is_not() {
        assert!(Tier::Erase.executable(), "Erase 能执行，靠不预选拦着");
        assert!(!Tier::Guide.executable());
        assert!(Tier::Regenerable.executable());
    }

    #[test]
    fn sleeping_requires_age() {
        let mut t = thing(vec![]);
        t.age_days = Some(31.0);
        assert!(t.sleeping());
        t.age_days = Some(29.0);
        assert!(!t.sleeping());
        t.age_days = None;
        assert!(!t.sleeping());
    }

    #[test]
    fn human_formats_bytes() {
        assert_eq!(human(512), "512 B");
        assert_eq!(human(1024), "1.0 KB");
        assert_eq!(human(1024 * 1024), "1.0 MB");
        assert_eq!(human(3 * 1024 * 1024 * 1024), "3.0 GB");
        assert_eq!(human(512 * 1024 * 1024 * 1024), "512 GB");
    }

    #[test]
    fn action_kind_names_are_stable() {
        assert_eq!(Action::Guide.kind_name(), "guide");
        assert_eq!(
            Action::Delete { paths: vec![] }.kind_name(),
            "delete"
        );
        assert_eq!(
            Action::Erase { db: String::new(), statements: vec![] }.kind_name(),
            "erase"
        );
    }

    #[test]
    fn report_totals_aggregate() {
        let mut r = Report::new(vec!["C:\\".to_string()], "now".to_string());
        r.things = vec![
            thing(vec![item("a", Tier::Regenerable, 100)]),
            thing(vec![item("b", Tier::Regenerable, 200)]),
        ];
        let t = r.totals();
        assert_eq!(t.things, 2);
        assert_eq!(t.items, 2);
        assert_eq!(t.reclaimable, 300);
    }
}
