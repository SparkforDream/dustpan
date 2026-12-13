//! 声明式外部用户规则扩展（`%LOCALAPPDATA%\Dustpan\rules.toml`）。
//!
//! 让高级用户与社区无需重编译 Rust 即可快速接入新 AI Agent、框架或自定义缓存路径。
//! 所有外部规则都必须经过严格安全护栏校验，且永远锁定 `preselected = false`。

use std::path::Path;

use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs as wfs;
use serde::Serialize;

use crate::{MIN_LIST_BYTES, RECENT_SECONDS, ScanConfig};

/// 外部规则绝不允许命中的敏感目录片段。
const FORBIDDEN_SEGMENTS: &[&str] = &[
    ".git",
    "user",
    "globalstorage",
    "workspacestorage",
    "sessions",
    "credentials",
    "cookies",
    "tokens",
    "auth",
    "vault",
    ".ssh",
    ".gnupg",
    "windows",
    "system32",
    "program files",
    "program files (x86)",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalRule {
    pub id: String,
    pub label: String,
    pub path: String,
    pub env_var: Option<String>,
    pub tier: Tier,
    pub restore: Option<String>,
    pub reason: String,
}

#[must_use]
pub fn default_custom_rules_path() -> String {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        format!(r"{}\Dustpan\rules.toml", local.trim_end_matches(['\\', '/']))
    } else {
        format!(r"{}\.dustpan\rules.toml", crate::caches::home_dir())
    }
}

/// 若规则文件尚不存在，写入一份带注释的示例模板，方便用户直接打开编辑。
pub fn ensure_sample_rules_file() -> Result<String, String> {
    let path_str = default_custom_rules_path();
    let path = Path::new(&path_str);
    if !path.exists() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
        }
        let template = r#"# Dustpan 自定义外部清理规则（免编译扩展）
#
# 安全说明：
# 1. 所有外部规则默认不预选（需手动勾选确认），删除走 Windows 原生回收站。
# 2. 系统目录、盘根、.git、User、sessions、credentials、Cookies 等受保护路径会被自动拦截。
# 3. 路径支持展开 %USERPROFILE%、%LOCALAPPDATA%、%APPDATA%。
#
# 取消下方注释即可启用示例规则：
#
# [[rule]]
# id = "my-comfy-temp"
# label = "ComfyUI 临时输出缓存"
# path = "D:\\ComfyUI\\temp"
# tier = "regenerable"          # 可选：regenerable | yours | guide
# restore = "ComfyUI 下次运行自动重建"
# reason = "生成图片与视频时的临时中间缓存"
"#;
        std::fs::write(path, template).map_err(|e| format!("写入模板失败：{e}"))?;
    }
    Ok(path_str)
}

fn expand_env_tokens(raw: &str) -> String {
    let mut out = raw.to_string();
    for var in ["USERPROFILE", "LOCALAPPDATA", "APPDATA"] {
        if let Ok(val) = std::env::var(var) {
            let token = format!("%{var}%");
            if out.to_ascii_uppercase().contains(&token) {
                // 大小写不敏感替换
                let mut result = String::with_capacity(out.len());
                let upper = out.to_ascii_uppercase();
                let mut start = 0;
                while let Some(pos) = upper[start..].find(&token) {
                    result.push_str(&out[start..start + pos]);
                    result.push_str(val.trim_end_matches(['\\', '/']));
                    start += pos + token.len();
                }
                result.push_str(&out[start..]);
                out = result;
            }
        }
    }
    out
}

/// 轻量级零依赖 TOML `[[rule]]` 块解析器。
#[must_use]
pub fn parse_rules_toml(content: &str) -> Vec<ExternalRule> {
    let mut blocks: Vec<std::collections::HashMap<String, String>> = Vec::new();
    let mut current: Option<std::collections::HashMap<String, String>> = None;

    for raw_line in content.lines() {
        let line = strip_inline_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[rule]]" {
            if let Some(map) = current.take() {
                blocks.push(map);
            }
            current = Some(std::collections::HashMap::new());
            continue;
        }
        if let Some(ref mut map) = current {
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim().to_ascii_lowercase();
                let val = unquote_toml_str(v.trim());
                map.insert(key, val);
            }
        }
    }
    if let Some(map) = current {
        blocks.push(map);
    }

    let mut out = Vec::new();
    for (idx, map) in blocks.into_iter().enumerate() {
        let path = map.get("path").cloned().unwrap_or_default();
        let env_var = map
            .get("env_var")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if path.trim().is_empty() && env_var.is_none() {
            continue;
        }
        let id = map
            .get("id")
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("custom-{}", idx + 1));
        let label = map
            .get("label")
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.clone());
        let tier = match map
            .get("tier")
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("yours") => Tier::Yours,
            Some("guide") => Tier::Guide,
            _ => Tier::Regenerable,
        };
        let restore = map
            .get("restore")
            .cloned()
            .filter(|s| !s.trim().is_empty());
        let reason = map
            .get("reason")
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "来自用户自定义外部规则 rules.toml".to_string());

        out.push(ExternalRule {
            id,
            label,
            path,
            env_var,
            tier,
            restore,
            reason,
        });
    }
    out
}

fn strip_inline_comment(line: &str) -> &str {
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

fn unquote_toml_str(s: &str) -> String {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s[1..s.len() - 1]
            .replace("\\\\", "\\")
            .replace("\\\"", "\"")
    } else if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

/// 校验外部规则目标路径是否触发安全红线。
pub fn validate_target_path(path: &str) -> Result<(), &'static str> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("路径为空");
    }
    if wfs::is_volume_root(trimmed) {
        return Err("禁止以磁盘根目录作为清理目标");
    }
    let home = crate::caches::home_dir();
    if wfs::normalize_match_key(trimmed) == wfs::normalize_match_key(&home) {
        return Err("禁止以用户主目录作为清理目标");
    }
    for comp in Path::new(trimmed).components() {
        let seg = comp.as_os_str().to_string_lossy().to_ascii_lowercase();
        if FORBIDDEN_SEGMENTS.contains(&seg.as_str()) {
            return Err("路径命中受保护敏感目录，已被安全护栏拦截");
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomRuleAudit {
    pub id: String,
    pub label: String,
    pub resolved_path: String,
    pub status: &'static str,
    pub detail: String,
    pub bytes: u64,
}

/// 校验并返回用户 `rules.toml` 中每条规则的命中与安全状态（供设置页可视化展示）。
#[must_use]
pub fn audit_custom_rules(cfg: &ScanConfig) -> Vec<CustomRuleAudit> {
    let path_str = cfg
        .custom_rules_path
        .clone()
        .unwrap_or_else(default_custom_rules_path);
    let Ok(content) = std::fs::read_to_string(&path_str) else {
        return Vec::new();
    };
    let rules = parse_rules_toml(&content);
    let mut out = Vec::with_capacity(rules.len());
    for rule in rules {
        let resolved = rule
            .env_var
            .as_deref()
            .and_then(|v| std::env::var(v).ok())
            .map(|s| s.trim().trim_matches('"').to_string())
            .filter(|s| !s.is_empty() && wfs::is_dir(s))
            .unwrap_or_else(|| expand_env_tokens(&rule.path));

        if let Err(reason) = validate_target_path(&resolved) {
            out.push(CustomRuleAudit {
                id: rule.id,
                label: rule.label,
                resolved_path: resolved,
                status: "blocked",
                detail: reason.to_string(),
                bytes: 0,
            });
            continue;
        }
        if !wfs::is_dir(&resolved) {
            out.push(CustomRuleAudit {
                id: rule.id,
                label: rule.label,
                resolved_path: resolved,
                status: "missing",
                detail: "目录当前不存在或尚未创建".to_string(),
                bytes: 0,
            });
            continue;
        }
        let (res, _) = wfs::walk_tree(
            &resolved,
            &wfs::WalkOptions {
                budget: Some(20_000),
                ..Default::default()
            },
        );
        out.push(CustomRuleAudit {
            id: rule.id,
            label: rule.label,
            resolved_path: resolved,
            status: "ready",
            detail: format!("安全通过 · 当前占用 {}", agentsweep_core::human(res.bytes)),
            bytes: res.bytes,
        });
    }
    out
}

/// 读取并扫描用户 `rules.toml` 中的外部自定义规则。
#[must_use]
pub fn scan_custom_rules(cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let path_str = cfg
        .custom_rules_path
        .clone()
        .unwrap_or_else(default_custom_rules_path);
    let Ok(content) = std::fs::read_to_string(&path_str) else {
        return (Vec::new(), Vec::new());
    };
    scan_custom_rules_from_str(&content, cfg)
}

fn scan_custom_rules_from_str(content: &str, cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let rules = parse_rules_toml(content);
    let exclude_keys = wfs::prepare_exclude_keys(&cfg.exclude_paths);
    let mut things = Vec::new();
    let mut issues = Vec::new();

    for rule in rules {
        let resolved_path = rule
            .env_var
            .as_deref()
            .and_then(|v| std::env::var(v).ok())
            .map(|s| s.trim().trim_matches('"').to_string())
            .filter(|s| !s.is_empty() && wfs::is_dir(s))
            .unwrap_or_else(|| expand_env_tokens(&rule.path));

        if let Err(reason) = validate_target_path(&resolved_path) {
            issues.push(Issue {
                code: "custom-rule-blocked".to_string(),
                path: resolved_path,
                detail: format!("外部规则 [{}] 被拦截：{reason}", rule.id),
            });
            continue;
        }
        if !wfs::is_dir(&resolved_path) || wfs::is_excluded(&resolved_path, &exclude_keys) {
            continue;
        }

        let opts = wfs::WalkOptions {
            budget: cfg.budget,
            ..Default::default()
        };
        let (res, _) = wfs::walk_tree(&resolved_path, &opts);
        if res.bytes < cfg.min_custom_rule_bytes {
            continue;
        }
        let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
        let is_guide = rule.tier == Tier::Guide;

        let mut warnings = vec!["来自用户自定义规则 rules.toml，默认永不预选".to_string()];
        if recent {
            warnings.push("7 天内有写入".to_string());
        }

        let item = ReclaimItem {
            id: format!("custom:{}", rule.id),
            label: rule.label.clone(),
            tier: rule.tier,
            bytes: res.bytes,
            estimate: if is_guide { 0 } else { res.bytes },
            estimate_is_lower_bound: false,
            path: Some(resolved_path.clone()),
            action: if is_guide {
                Action::Guide
            } else {
                Action::Delete {
                    paths: vec![resolved_path.clone()],
                }
            },
            restore: rule.restore.clone(),
            reason: rule.reason.clone(),
            preselected: false,
            confidence: Confidence::Medium,
            rule_id: format!("custom-{}", rule.id),
            warnings,
            covers: Vec::new(),
        };

        things.push(Thing {
            id: format!("custom:{}", rule.id),
            kind: ThingKind::DevCache,
            title: format!("{}（自定义规则）", rule.label),
            path: resolved_path,
            bytes: res.bytes,
            last_active: None,
            activity_source: "rules.toml".to_string(),
            age_days: res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
            detail: Some("声明式外部扩展规则".to_string()),
            markers: vec!["自定义规则".to_string()],
            items: vec![item],
        });
    }

    (things, issues)
}

/// 默认最小列出门槛。
pub(crate) const MIN_CUSTOM_RULE_BYTES: u64 = MIN_LIST_BYTES;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_rules_toml_and_blocks_protected_paths() {
        let tmp = std::env::temp_dir().join(format!(
            "dustpan_custom_rule_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("cache.bin"), vec![1u8; 4096]).unwrap();

        let escaped = tmp.to_string_lossy().replace('\\', "\\\\");
        let toml = format!(
            r#"
[[rule]]
id = "ok-cache"
label = "示例自定义缓存"
path = "{escaped}"
tier = "regenerable"
restore = "重新生成"
reason = "测试缓存"

[[rule]]
id = "bad-git"
label = "危险目录"
path = "D:\\workspace\\repo\\.git"
tier = "regenerable"
"#
        );

        let mut cfg = ScanConfig::new(vec![]);
        cfg.min_custom_rule_bytes = 1024;
        let (things, issues) = scan_custom_rules_from_str(&toml, &cfg);
        assert_eq!(things.len(), 1);
        assert_eq!(things[0].id, "custom:ok-cache");
        assert!(!things[0].items[0].preselected);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "custom-rule-blocked");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
