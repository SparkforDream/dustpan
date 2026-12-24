//! 内置规则可覆写层（v0.9 · `dustpan-config/v1`）。
//!
//! 允许用户通过 `%LOCALAPPDATA%\Dustpan\overrides.toml`：
//! 1. `disabled_rules = ["rule-id", ...]` 禁用任意内置规则；
//! 2. `[[rule_overrides]]` 覆写任意内置规则的闲置天数阈值 (`stale_days`)、
//!    强制不预选 (`force_unselected = true`)、或追加经过安全护栏校验的探测路径 (`extra_paths`)。
//!
//! 从而确保 1.0 封板后即便第三方软件改变缓存目录或用户有定制偏好，
//! 无需重新编译程序即可灵活修正。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs as wfs;
use serde::{Deserialize, Serialize};

pub const CONFIG_VERSION: &str = "dustpan-config/v1";

/// 单条内置规则覆写声明。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuleOverride {
    pub id: String,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub stale_days: Option<f64>,
    #[serde(default)]
    pub force_unselected: bool,
    #[serde(default)]
    pub extra_paths: Vec<String>,
}

/// 完整的覆写配置文件内容。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverridesConfig {
    pub config_version: String,
    pub disabled_rules: Vec<String>,
    pub rule_overrides: Vec<RuleOverride>,
}

impl Default for OverridesConfig {
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION.to_string(),
            disabled_rules: Vec::new(),
            rule_overrides: Vec::new(),
        }
    }
}

/// 覆写文件审计摘要（供设置页与 CLI `--audit-overrides` 展示）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverridesSummary {
    pub path: String,
    pub exists: bool,
    pub config_version: String,
    pub disabled_rules: Vec<String>,
    pub rule_overrides: Vec<RuleOverride>,
    pub raw_content: String,
    pub warnings: Vec<String>,
}

/// 默认覆写文件路径：`%LOCALAPPDATA%\Dustpan\overrides.toml`。
#[must_use]
pub fn default_overrides_path() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join("Dustpan").join("overrides.toml")
}

/// 若覆写文件尚不存在则写入带注释的标准模板。
pub fn ensure_sample_overrides_file() -> Result<PathBuf, String> {
    let path = default_overrides_path();
    if path.exists() {
        return Ok(path);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    let sample = format!(
        "# Dustpan 内置规则覆写配置（{CONFIG_VERSION}）\n\
# 允许在不重新编译程序的情况下禁用任意内置规则、修改闲置天数阈值或追加自定义缓存目录。\n\
# 安全红线：extra_paths 依然受 Dustpan 路径护栏约束，且永远不默认预选。\n\n\
config_version = \"{CONFIG_VERSION}\"\n\
disabled_rules = []\n\n\
# 示例：禁用某内置规则，或放宽 Rust 产物沉睡阈值：\n\
# disabled_rules = [\"cargo-git\"]\n\
#\n\
# [[rule_overrides]]\n\
# id = \"rust-target\"\n\
# stale_days = 14\n\
# force_unselected = false\n\
# extra_paths = [\"D:\\\\custom-cache\\\\my-tool\"]\n"
    );
    std::fs::write(&path, sample).map_err(|e| format!("写入 overrides.toml 失败：{e}"))?;
    Ok(path)
}

/// 零依赖解析 `overrides.toml`。
#[must_use]
pub fn parse_overrides_toml(content: &str) -> (OverridesConfig, Vec<String>) {
    let mut cfg = OverridesConfig::default();
    let mut warnings: Vec<String> = Vec::new();
    let mut current: Option<RuleOverride> = None;

    for (line_no, raw_line) in content.lines().enumerate() {
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[rule_overrides]]" {
            if let Some(ov) = current.take() {
                if !ov.id.is_empty() {
                    cfg.rule_overrides.push(ov);
                }
            }
            current = Some(RuleOverride::default());
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();

        if let Some(ref mut ov) = current {
            match key.as_str() {
                "id" => ov.id = unquote(val),
                "disabled" => ov.disabled = parse_bool(val),
                "force_unselected" => ov.force_unselected = parse_bool(val),
                "stale_days" => match val.parse::<f64>() {
                    Ok(days) if days >= 0.0 && days.is_finite() => ov.stale_days = Some(days),
                    _ => warnings.push(format!("第 {} 行 stale_days 无效：{val}", line_no + 1)),
                },
                "extra_paths" => ov.extra_paths = parse_string_array(val),
                _ => {}
            }
        } else {
            match key.as_str() {
                "config_version" => {
                    let ver = unquote(val);
                    if !ver.is_empty() {
                        if ver != CONFIG_VERSION {
                            warnings.push(format!(
                                "config_version 为 `{ver}`，当前引擎版本为 `{CONFIG_VERSION}`"
                            ));
                        }
                        cfg.config_version = ver;
                    }
                }
                "disabled_rules" => {
                    cfg.disabled_rules = parse_string_array(val);
                }
                _ => {}
            }
        }
    }
    if let Some(ov) = current {
        if !ov.id.is_empty() {
            cfg.rule_overrides.push(ov);
        }
    }

    (cfg, warnings)
}

/// 读取并审计覆写配置。
#[must_use]
pub fn load_overrides_summary(explicit_path: Option<&str>) -> OverridesSummary {
    let path = explicit_path
        .map(PathBuf::from)
        .unwrap_or_else(default_overrides_path);
    let path_str = path.to_string_lossy().to_string();
    let Ok(raw_content) = std::fs::read_to_string(&path) else {
        return OverridesSummary {
            path: path_str,
            exists: false,
            config_version: CONFIG_VERSION.to_string(),
            disabled_rules: Vec::new(),
            rule_overrides: Vec::new(),
            raw_content: String::new(),
            warnings: Vec::new(),
        };
    };
    let (cfg, warnings) = parse_overrides_toml(&raw_content);
    OverridesSummary {
        path: path_str,
        exists: true,
        config_version: cfg.config_version,
        disabled_rules: cfg.disabled_rules,
        rule_overrides: cfg.rule_overrides,
        raw_content,
        warnings,
    }
}

/// 保存原始 `overrides.toml` 内容并返回最新审计结果。
pub fn save_overrides_content(
    explicit_path: Option<&str>,
    content: &str,
) -> Result<OverridesSummary, String> {
    let path = explicit_path
        .map(PathBuf::from)
        .unwrap_or_else(default_overrides_path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    std::fs::write(&path, content).map_err(|e| format!("写入 overrides.toml 失败：{e}"))?;
    Ok(load_overrides_summary(Some(&path.to_string_lossy())))
}

/// 将覆写配置应用到扫描结果列表上（支持规则禁用、强制不预选、自定义沉睡天数阈值与安全追加路径）。
pub fn apply_overrides(
    things: &mut Vec<Thing>,
    issues: &mut Vec<Issue>,
    explicit_path: Option<&str>,
    now: f64,
    min_extra_bytes: u64,
) {
    let summary = load_overrides_summary(explicit_path);
    if !summary.exists {
        return;
    }

    let mut disabled: HashSet<String> = summary
        .disabled_rules
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let mut by_rule: HashMap<String, &RuleOverride> = HashMap::new();
    for ov in &summary.rule_overrides {
        let key = ov.id.trim().to_ascii_lowercase();
        if key.is_empty() {
            continue;
        }
        if ov.disabled {
            disabled.insert(key.clone());
        }
        by_rule.insert(key, ov);
    }

    // 1. 过滤被禁用的内置规则并应用 force_unselected / stale_days 调整
    if !disabled.is_empty() || !by_rule.is_empty() {
        things.retain_mut(|thing| {
            let age_days = thing.age_days;
            thing.items.retain_mut(|item| {
                let rid = item.rule_id.to_ascii_lowercase();
                if disabled.contains(&rid) {
                    return false;
                }
                if let Some(ov) = by_rule.get(&rid) {
                    if ov.force_unselected {
                        item.preselected = false;
                        item.warnings
                            .push("已在 overrides.toml 中设为强制不预选".to_string());
                    } else if let Some(custom_days) = ov.stale_days {
                        if let Some(actual_days) = age_days {
                            if actual_days < custom_days {
                                item.preselected = false;
                            } else if item.tier == Tier::Regenerable
                                && item.confidence == Confidence::High
                                && item.estimate >= crate::MIN_LIST_BYTES
                                && item.warnings.is_empty()
                            {
                                item.preselected = true;
                            }
                        }
                    }
                }
                true
            });
            thing.bytes = thing.items.iter().map(|i| i.bytes).sum();
            !thing.items.is_empty()
        });
    }

    // 2. 处理 rule_overrides 中的 extra_paths（严格过安全护栏，绝不默认预选）
    let mut existing_paths: HashSet<String> = things
        .iter()
        .flat_map(|t| t.items.iter())
        .filter_map(|it| it.path.as_deref())
        .map(wfs::normalize_match_key)
        .collect();

    for ov in &summary.rule_overrides {
        if ov.disabled || ov.extra_paths.is_empty() {
            continue;
        }
        for (idx, raw_path) in ov.extra_paths.iter().enumerate() {
            let expanded = crate::custom_rules::expand_env_tokens_pub(raw_path.trim());
            if let Err(err) = crate::custom_rules::validate_target_path(&expanded) {
                issues.push(Issue {
                    code: "override-blocked".to_string(),
                    path: expanded,
                    detail: format!("overrides.toml 规则 `{}` 的 extra_paths 被安全护栏拦截：{err}", ov.id),
                });
                continue;
            }
            let norm = wfs::normalize_match_key(&expanded);
            if !existing_paths.insert(norm) {
                continue;
            }
            if !wfs::is_dir(&expanded) && !wfs::is_file(&expanded) {
                continue;
            }
            let (bytes, newest) = if wfs::is_dir(&expanded) {
                let (w, _) = wfs::walk_tree(
                    &expanded,
                    &wfs::WalkOptions {
                        budget: Some(200_000),
                        with_alloc: true,
                        ..Default::default()
                    },
                );
                (w.bytes, w.newest)
            } else {
                let sz = wfs::file_info(&expanded).map_or(0, |f| f.alloc);
                (sz, None)
            };
            if bytes < min_extra_bytes {
                continue;
            }
            let age_days = newest.map(|t| ((now - t) / 86400.0).max(0.0));
            let item_id = format!("override:{}:{}", ov.id, idx + 1);
            let item = ReclaimItem {
                id: item_id.clone(),
                label: format!("覆写追加路径（{}）", ov.id),
                tier: Tier::Regenerable,
                bytes,
                estimate: bytes,
                estimate_is_lower_bound: false,
                path: Some(expanded.clone()),
                action: Action::Delete {
                    paths: vec![expanded.clone()],
                },
                restore: Some("移入回收站，必要时可还原或由对应工具重建".to_string()),
                reason: format!("来自 overrides.toml 对规则 `{}` 追加的探测目录", ov.id),
                preselected: false,
                confidence: Confidence::Medium,
                rule_id: format!("override:{}", ov.id),
                warnings: vec!["来自内置规则覆写层 extra_paths，默认不预选".to_string()],
                covers: Vec::new(),
            };
            things.push(Thing {
                id: format!("override-thing:{}:{}", ov.id, idx + 1),
                kind: ThingKind::DevCache,
                title: format!("覆写目录 · {}", ov.id),
                path: expanded,
                bytes,
                last_active: None,
                activity_source: "overrides.toml".to_string(),
                age_days,
                detail: Some(format!("通过 {CONFIG_VERSION} 覆写层挂载的额外目录")),
                markers: vec!["override".to_string()],
                items: vec![item],
            });
        }
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (i, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == '#' && !in_quotes {
            return &line[..i];
        }
    }
    line
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        t[1..t.len() - 1]
            .replace("\\\\", "\\")
            .replace("\\\"", "\"")
    } else if t.len() >= 2 && t.starts_with('\'') && t.ends_with('\'') {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn parse_bool(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")
}

fn parse_string_array(s: &str) -> Vec<String> {
    let trimmed = s.trim();
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
        .unwrap_or(trimmed);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut escaped = false;

    for ch in inner.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            cur.push(ch);
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            cur.push(ch);
        } else if ch == ',' && !in_quotes {
            let v = unquote(cur.trim());
            if !v.is_empty() {
                out.push(v);
            }
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    let last = unquote(cur.trim());
    if !last.is_empty() {
        out.push(last);
    }
    out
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
            .join(format!("overrides-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        PathBuf::from(wfs::real_path(&dir.to_string_lossy()))
    }

    #[test]
    fn overrides_disable_builtin_rule_and_append_safe_extra_path() {
        let base = scratch("apply");
        let extra = base.join("extra_cache");
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::write(extra.join("blob.bin"), vec![0x11; 20_000]).unwrap();

        let toml_path = base.join("overrides.toml");
        let extra_escaped = extra.to_string_lossy().replace('\\', "\\\\");
        let content = format!(
            "config_version = \"dustpan-config/v1\"\n\
disabled_rules = [\"cargo-git\"]\n\n\
[[rule_overrides]]\n\
id = \"rust-target\"\n\
force_unselected = true\n\
extra_paths = [\"{extra_escaped}\", \"C:\\\\Windows\\\\System32\"]\n"
        );
        std::fs::write(&toml_path, content).unwrap();

        let mut things = vec![Thing {
            id: "t1".to_string(),
            kind: ThingKind::DevCache,
            title: "Rust".to_string(),
            path: base.to_string_lossy().to_string(),
            bytes: 20_000_000,
            last_active: None,
            activity_source: "test".to_string(),
            age_days: Some(60.0),
            detail: None,
            markers: Vec::new(),
            items: vec![
                ReclaimItem {
                    id: "i1".to_string(),
                    label: "Cargo git".to_string(),
                    tier: Tier::Regenerable,
                    bytes: 10_000_000,
                    estimate: 10_000_000,
                    estimate_is_lower_bound: false,
                    path: Some(r"D:\a".to_string()),
                    action: Action::Delete {
                        paths: vec![r"D:\a".to_string()],
                    },
                    restore: None,
                    reason: "test".to_string(),
                    preselected: true,
                    confidence: Confidence::High,
                    rule_id: "cargo-git".to_string(),
                    warnings: Vec::new(),
                    covers: Vec::new(),
                },
                ReclaimItem {
                    id: "i2".to_string(),
                    label: "target".to_string(),
                    tier: Tier::Regenerable,
                    bytes: 10_000_000,
                    estimate: 10_000_000,
                    estimate_is_lower_bound: false,
                    path: Some(r"D:\b".to_string()),
                    action: Action::Delete {
                        paths: vec![r"D:\b".to_string()],
                    },
                    restore: None,
                    reason: "test".to_string(),
                    preselected: true,
                    confidence: Confidence::High,
                    rule_id: "rust-target".to_string(),
                    warnings: Vec::new(),
                    covers: Vec::new(),
                },
            ],
        }];
        let mut issues = Vec::new();
        apply_overrides(
            &mut things,
            &mut issues,
            Some(&toml_path.to_string_lossy()),
            wfs::now(),
            1_000,
        );

        // cargo-git 被禁用，rust-target 被强制不预选，合法 extra_path 被挂载且不预选，System32 被拦截
        assert_eq!(things[0].items.len(), 1);
        assert_eq!(things[0].items[0].rule_id, "rust-target");
        assert!(!things[0].items[0].preselected);
        assert!(things.iter().any(|t| t.id.starts_with("override-thing:rust-target")));
        assert!(issues.iter().any(|i| i.code == "override-blocked"));

        std::fs::remove_dir_all(&base).ok();
    }
}
