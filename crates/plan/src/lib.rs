//! 计划：把「要删什么」固化成一份可校验的文件。
//!
//! 这是「扫描」和「执行」之间唯一的一道契约。设计上有三件事必须做对，
//! 每一件都对应 Python 版踩过的坑：
//!
//! ## 一、摘要必须按**写出去的那份字节**算
//!
//! Python 版第一版：`save_plan` 返回对象序列化后的摘要（`indent=0`），
//! `load_plan` 返回文件字节的摘要（`indent=2`）。两者永远不相等，
//! 校验必然失败。这里改成只提供一个入口：写完立刻读回来算。
//!
//! ## 二、身份必须是 `dev + inode`，不能只看路径
//!
//! 路径可以指向另一个目录——用户可能在扫描和执行之间删掉目录、
//! 又建了个同名的新目录。这种情况下按路径删，删的是新目录。
//! `FolderId` 记录 vol + index，执行前核对。
//!
//! ## 三、计划会过期
//!
//! 24 小时后自动作废。理由不是安全洁癖——是磁盘状态在这段时间里
//! 会变（用户装了新依赖、IDE 重新建了缓存）。过期计划执行下去，
//! 动的是「当时认为可以删」的东西，而不是「现在可以删」的东西。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use agentsweep_core::{Action, ReclaimItem, Report, Tier};
use agentsweep_fs as wfs;

/// 计划文件格式版本。改动结构时递增，老计划会被拒绝加载。
pub const SCHEMA: &str = "agentsweep.plan.v1";

/// 计划默认有效期（小时）。
pub const DEFAULT_MAX_AGE_HOURS: f64 = 24.0;

/// 目录身份：卷序列号 + 文件索引。
///
/// **不能用路径代替。** 扫描时 `D:\tmp\a` 是个 5 GB 的 node_modules，
/// 执行时它已经是个刚建的空目录——按路径删掉的是后者。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderId {
    pub volume: u64,
    pub index: u64,
}

impl FolderId {
    /// 记下某个路径此刻的身份。路径不存在时返回 `None`。
    #[must_use]
    pub fn of(path: &str) -> Option<Self> {
        let info = wfs::file_info(path)?;
        Some(Self {
            volume: info.volume,
            index: info.index,
        })
    }

    /// 这个路径现在还是当初那个目录吗。
    #[must_use]
    pub fn still_matches(&self, path: &str) -> bool {
        Self::of(path).is_some_and(|now| now == *self)
    }
}

/// 计划里的一项。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanItem {
    pub id: String,
    pub label: String,
    pub tier: u8,
    pub estimate: u64,
    /// 动作的判别式标签。真正的动作参数放在下面的字段里。
    pub action_kind: String,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default)]
    pub members: Vec<String>,
    pub restore: Option<String>,
    pub reason: String,
    pub rule_id: String,
    /// 目录身份。`None` 表示这项不是目录级动作（命令、组合）。
    pub folder: Option<FolderId>,
    /// git 项所属的仓库路径。
    #[serde(default)]
    pub repo: String,
    /// git 项的指纹，重扫时用来确认没变。
    #[serde(default)]
    pub fingerprint: String,
    /// 被组合项 `covers` 的成员。执行器要跳过它们。
    #[serde(default)]
    pub covered_by_combo: bool,
}

impl PlanItem {
    /// 从扫描报告的一项转成计划项。
    #[must_use]
    pub fn from_item(item: &ReclaimItem, repo: &str, fingerprint: &str) -> Self {
        let (action_kind, paths, argv, members) = match &item.action {
            Action::Delete { paths } => ("delete".to_string(), paths.clone(), Vec::new(), Vec::new()),
            Action::Command { argv, targets, .. } => (
                "command".to_string(),
                targets.clone(),
                argv.clone(),
                Vec::new(),
            ),
            Action::GitWorktreeRemove { path, .. } => {
                ("git-worktree-remove".to_string(), vec![path.clone()], Vec::new(), Vec::new())
            }
            Action::GitBranchDelete { branch, .. } => (
                "git-branch-delete".to_string(),
                vec![branch.clone()],
                Vec::new(),
                Vec::new(),
            ),
            Action::Compound { members } => (
                "compound".to_string(),
                Vec::new(),
                members.clone(), // 组合项的成员放在 argv，执行器从这里展开
                members.clone(),
            ),
            Action::Erase { db, statements } => (
                "erase".to_string(),
                vec![db.clone()],
                statements.clone(),
                Vec::new(),
            ),
            Action::Guide => ("guide".to_string(), Vec::new(), Vec::new(), Vec::new()),
        };

        // 只有目录级动作才记身份。命令项跑在别处，组合项不碰磁盘。
        let folder = match item.action {
            Action::Delete { ref paths } if !paths.is_empty() => FolderId::of(&paths[0]),
            _ => None,
        };

        Self {
            id: item.id.clone(),
            label: item.label.clone(),
            tier: item.tier as u8,
            estimate: item.estimate,
            action_kind,
            paths,
            argv,
            members,
            restore: item.restore.clone(),
            reason: item.reason.clone(),
            rule_id: item.rule_id.clone(),
            folder,
            repo: repo.to_string(),
            fingerprint: fingerprint.to_string(),
            covered_by_combo: false,
        }
    }

    /// 这一项能不能执行。
    #[must_use]
    pub fn executable(&self) -> bool {
        // tier 4 是 Erase，能执行；只有 3（Guide）不能
        self.tier != Tier::Guide as u8 && self.action_kind != "guide"
    }
}

/// 一份完整的计划。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub schema: String,
    /// 生成时间（Unix 秒）。
    pub created_at: f64,
    pub roots: Vec<String>,
    pub items: Vec<PlanItem>,
    pub note: String,
    /// 生成时报告的总量，用于校验（也给人看）。
    pub totals_estimate: u64,
}

impl Plan {
    #[must_use]
    pub fn new(roots: Vec<String>, created_at: f64) -> Self {
        Self {
            schema: SCHEMA.to_string(),
            created_at,
            roots,
            items: Vec::new(),
            note: String::new(),
            totals_estimate: 0,
        }
    }

    /// 计划里的总可腾出量。
    #[must_use]
    pub fn total_estimate(&self) -> u64 {
        self.items.iter().map(|i| i.estimate).sum()
    }

    /// 生效了多久（小时）。
    #[must_use]
    pub fn age_hours(&self, now: f64) -> f64 {
        (now - self.created_at) / 3600.0
    }

    /// 过期了吗。
    #[must_use]
    pub fn expired(&self, now: f64, max_age_hours: f64) -> bool {
        self.age_hours(now) > max_age_hours
    }

    /// 序列化成 JSON 字节。**摘要只对这份字节算。**
    pub fn to_bytes(&self) -> Result<Vec<u8>, PlanError> {
        serde_json::to_vec_pretty(self).map_err(|e| PlanError::Serialize(e.to_string()))
    }

    /// 从字节解析。
    pub fn from_bytes(data: &[u8]) -> Result<Self, PlanError> {
        let plan: Self =
            serde_json::from_slice(data).map_err(|e| PlanError::Parse(e.to_string()))?;
        if plan.schema != SCHEMA {
            return Err(PlanError::SchemaMismatch {
                found: plan.schema,
                expected: SCHEMA.to_string(),
            });
        }
        Ok(plan)
    }
}

/// 从报告构建计划。
///
/// `selected` 为 `None` 表示「只要预选项」。`Guide` 永远不进计划；
/// `Erase` 只有被显式选中才进（它永不预选，靠这条拦着）。
#[must_use]
pub fn build_plan(report: &Report, selected: Option<&[String]>, note: &str) -> Plan {
    // 先扫一遍，找出被选中组合项覆盖的成员
    let mut covered: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for thing in &report.things {
        for item in &thing.items {
            if !matches!(item.action, Action::Compound { .. }) {
                continue;
            }
            let chosen = match selected {
                None => item.preselected,
                Some(ids) => ids.iter().any(|s| s == &item.id),
            };
            if chosen {
                for c in &item.covers {
                    covered.insert(c.as_str());
                }
            }
        }
    }

    let mut plan = Plan::new(report.roots.clone(), wfs::now());
    for thing in &report.things {
        for item in &thing.items {
            if item.tier == Tier::Guide {
                continue;
            }
            let chosen = match selected {
                None => item.preselected,
                Some(ids) => ids.iter().any(|s| s == &item.id),
            };
            let is_covered = covered.contains(item.id.as_str());
            if !chosen && !is_covered {
                continue;
            }
            let mut p = PlanItem::from_item(item, &thing.path, "");
            p.covered_by_combo = is_covered;
            // git 项的仓库从 thing.path 拿
            if p.action_kind.starts_with("git-") {
                p.repo = thing.path.clone();
                p.fingerprint = item
                    .warnings
                    .iter()
                    .find_map(|w| w.strip_prefix("指纹 ").map(str::to_string))
                    .unwrap_or_default();
            }
            plan.items.push(p);
        }
    }
    plan.note = if note.is_empty() {
        format!("由 agentsweep 生成，含 {} 项", plan.items.len())
    } else {
        note.to_string()
    };
    plan.totals_estimate = plan.total_estimate();
    plan
}

/// 保存计划，返回**文件字节**的摘要。
///
/// 摘要按写出去的那份字节算，因为校验时读的就是那份字节。
/// Python 版第一版按对象重新序列化算，缩进不同就永远对不上。
pub fn save(plan: &Plan, path: &Path) -> Result<String, PlanError> {
    let data = plan.to_bytes()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| PlanError::Io(e.to_string()))?;
    }
    std::fs::write(path, &data).map_err(|e| PlanError::Io(e.to_string()))?;
    Ok(digest(&data))
}

/// 加载计划，同时返回文件字节的摘要。
///
/// 返回值里的摘要就是校验时该用的那个——调用方不需要再算一遍，
/// 避免「算的对象和读的对象不一致」。
pub fn load(path: &Path) -> Result<(Plan, String), PlanError> {
    let data = std::fs::read(path).map_err(|e| PlanError::Io(e.to_string()))?;
    let plan = Plan::from_bytes(&data)?;
    Ok((plan, digest(&data)))
}

/// SHA-256 十六进制小写。
#[must_use]
pub fn digest(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let out = hasher.finalize();
    let mut s = String::with_capacity(64);
    for b in out {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// 校验摘要。`expected` 是用户从计划里抄来的那串。
#[must_use]
pub fn verify(expected: &str, actual: &str) -> bool {
    expected.trim().eq_ignore_ascii_case(actual)
}

#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    #[error("读写计划失败：{0}")]
    Io(String),
    #[error("序列化失败：{0}")]
    Serialize(String),
    #[error("解析失败：{0}")]
    Parse(String),
    #[error("计划格式版本不符：文件是 {found}，本程序认 {expected}")]
    SchemaMismatch { found: String, expected: String },
}

/// 找一个可写的默认计划路径。
#[must_use]
pub fn default_path() -> PathBuf {
    let base = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join(".agentsweep").join("plan.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_is_stable_and_lowercase_hex() {
        let d = digest(b"hello");
        assert_eq!(d.len(), 64);
        assert!(d.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_eq!(d, digest(b"hello"));
        assert_ne!(d, digest(b"hello "));
    }

    #[test]
    fn verify_is_case_insensitive_and_trims() {
        let d = digest(b"x");
        assert!(verify(&d, &d));
        assert!(verify(&format!("  {}  ", d.to_uppercase()), &d));
        assert!(!verify("deadbeef", &d));
    }

    #[test]
    fn plan_roundtrip_preserves_items() {
        let mut p = Plan::new(vec!["C:\\".into()], 1000.0);
        p.items.push(PlanItem {
            id: "a".into(),
            label: "node_modules".into(),
            tier: 1,
            estimate: 1000,
            action_kind: "delete".into(),
            paths: vec!["C:\\x".into()],
            argv: vec![],
            members: vec![],
            restore: Some("npm ci".into()),
            reason: "测试".into(),
            rule_id: "node-modules".into(),
            folder: Some(FolderId { volume: 1, index: 2 }),
            repo: String::new(),
            fingerprint: String::new(),
            covered_by_combo: false,
        });
        let bytes = p.to_bytes().unwrap();
        let back = Plan::from_bytes(&bytes).unwrap();
        assert_eq!(back.items.len(), 1);
        assert_eq!(back.items[0].id, "a");
        assert_eq!(back.items[0].folder, Some(FolderId { volume: 1, index: 2 }));
    }

    #[test]
    fn schema_mismatch_is_rejected() {
        let p = Plan::new(vec![], 0.0);
        let mut v: serde_json::Value =
            serde_json::from_slice(&p.to_bytes().unwrap()).unwrap();
        v["schema"] = serde_json::Value::String("agentsweep.plan.v0".into());
        let bad = serde_json::to_vec(&v).unwrap();
        match Plan::from_bytes(&bad) {
            Err(PlanError::SchemaMismatch { found, .. }) => {
                assert_eq!(found, "agentsweep.plan.v0");
            }
            other => panic!("应当报版本不符，实际 {other:?}"),
        }
    }

    #[test]
    fn expired_after_max_age() {
        let p = Plan::new(vec![], 0.0);
        assert!(!p.expired(24.0 * 3600.0, 24.0));
        assert!(p.expired(25.0 * 3600.0, 24.0));
    }

    #[test]
    fn age_hours_is_exact() {
        let p = Plan::new(vec![], 0.0);
        assert!((p.age_hours(3600.0) - 1.0).abs() < 1e-9);
        assert!((p.age_hours(7200.0) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn guide_item_is_not_executable() {
        let mut it = sample_item();
        it.tier = Tier::Guide as u8;
        assert!(!it.executable());
        it.tier = Tier::Erase as u8;
        assert!(it.executable(), "Erase 能执行，靠不预选拦着");
    }

    /// 测试用的可写目录。
    ///
    /// **不能用 `std::env::temp_dir()`。** 本机实测：cargo 拉起的测试二进制
    /// 往 `%LOCALAPPDATA%\Temp` 写文件会拿到 os error 5（拒绝访问）。
    /// 改用 `target/test-scratch`，跟着构建产物走，天然可写。
    fn scratch(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch");
        std::fs::create_dir_all(&base).unwrap();
        let base = std::fs::canonicalize(&base).unwrap();
        let p = base.join(format!("plan-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn save_and_load_agree_on_digest() {
        let dir = scratch("roundtrip");
        let path = dir.join("plan.json");
        let mut p = Plan::new(vec!["C:\\".into()], 1234.0);
        p.items.push(sample_item());

        let saved = save(&p, &path).expect("保存必须成功");
        let (loaded, loaded_digest) = load(&path).expect("加载必须成功");
        assert_eq!(saved, loaded_digest, "保存返回的摘要必须等于加载返回的摘要");
        assert_eq!(loaded.items.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tampered_file_fails_digest_check() {
        let dir = scratch("tamper");
        let path = dir.join("plan.json");
        let p = Plan::new(vec![], 1.0);
        let saved = save(&p, &path).unwrap();

        // 改一个字节
        let mut data = std::fs::read(&path).unwrap();
        let pos = data.len() / 2;
        data[pos] ^= 0x01;
        std::fs::write(&path, &data).unwrap();

        let new_digest = digest(&data);
        assert!(!verify(&saved, &new_digest), "改过的文件摘要必须变");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn sample_item() -> PlanItem {
        PlanItem {
            id: "x".into(),
            label: "x".into(),
            tier: 1,
            estimate: 1,
            action_kind: "delete".into(),
            paths: vec![],
            argv: vec![],
            members: vec![],
            restore: None,
            reason: String::new(),
            rule_id: String::new(),
            folder: None,
            repo: String::new(),
            fingerprint: String::new(),
            covered_by_combo: false,
        }
    }
}
