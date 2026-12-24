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

#[must_use]
pub fn default_custom_rules_dir() -> String {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        format!(r"{}\Dustpan\rules.d", local.trim_end_matches(['\\', '/']))
    } else {
        format!(r"{}\.dustpan\rules.d", crate::caches::home_dir())
    }
}

/// 确保 `rules.d/` 目录存在并返回其路径。
pub fn ensure_rules_dir() -> Result<String, String> {
    let dir_str = default_custom_rules_dir();
    std::fs::create_dir_all(&dir_str).map_err(|e| format!("创建 rules.d 目录失败：{e}"))?;
    Ok(dir_str)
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

pub(crate) fn expand_env_tokens_pub(raw: &str) -> String {
    expand_env_tokens(raw)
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
    if trimmed.contains("..") {
        return Err("路径包含未解析的 `..` 片段，已被安全护栏拦截");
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
    pub source_file: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomRulePack {
    pub file_name: String,
    pub path: String,
    pub enabled: bool,
    pub is_legacy_root: bool,
    pub rule_count: usize,
    pub ready_count: usize,
    pub blocked_count: usize,
    pub total_bytes: u64,
    pub rules: Vec<CustomRuleAudit>,
}

fn audit_rules_content(content: &str, source_file: &str) -> Vec<CustomRuleAudit> {
    let rules = parse_rules_toml(content);
    let mut out = Vec::with_capacity(rules.len());
    for rule in rules {
        let resolved = resolve_rule_path(&rule);

        if let Err(reason) = validate_target_path(&resolved) {
            out.push(CustomRuleAudit {
                id: rule.id,
                label: rule.label,
                resolved_path: resolved,
                status: "blocked",
                detail: reason.to_string(),
                bytes: 0,
                source_file: source_file.to_string(),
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
                source_file: source_file.to_string(),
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
            source_file: source_file.to_string(),
        });
    }
    out
}

fn resolve_rule_path(rule: &ExternalRule) -> String {
    rule.env_var
        .as_deref()
        .and_then(|v| std::env::var(v).ok())
        .map(|s| s.trim().trim_matches('"').to_string())
        .filter(|s| !s.is_empty() && wfs::is_dir(s))
        .unwrap_or_else(|| expand_env_tokens(&rule.path))
}

fn build_pack_summary(
    file_name: String,
    path: String,
    enabled: bool,
    is_legacy_root: bool,
    source_label: &str,
    content: &str,
) -> CustomRulePack {
    let rules = audit_rules_content(content, source_label);
    let ready_count = rules.iter().filter(|r| r.status == "ready").count();
    let blocked_count = rules.iter().filter(|r| r.status == "blocked").count();
    let total_bytes = rules.iter().map(|r| r.bytes).sum();
    CustomRulePack {
        file_name,
        path,
        enabled,
        is_legacy_root,
        rule_count: rules.len(),
        ready_count,
        blocked_count,
        total_bytes,
        rules,
    }
}

fn collect_rule_sources(cfg: &ScanConfig) -> (Option<String>, Option<String>) {
    let single = match &cfg.custom_rules_path {
        Some(p) => Some(p.clone()),
        None => Some(default_custom_rules_path()),
    };
    let dir = match &cfg.custom_rules_dir {
        Some(d) => Some(d.clone()),
        // 若显式指定了测试用单文件且未指定目录，则不污染读取本机默认 rules.d
        None if cfg.custom_rules_path.is_some() => None,
        None => Some(default_custom_rules_dir()),
    };
    (single, dir)
}

/// 列出全部外部规则包（兼容根 `rules.toml` + `rules.d/*.toml` / `*.toml.disabled`）及逐条安全校验结果。
#[must_use]
pub fn list_custom_rule_packs(cfg: &ScanConfig) -> Vec<CustomRulePack> {
    let (single_path, dir_path) = collect_rule_sources(cfg);
    let mut packs = Vec::new();

    if let Some(path_str) = single_path {
        if let Ok(content) = std::fs::read_to_string(&path_str) {
            packs.push(build_pack_summary(
                "rules.toml".to_string(),
                path_str,
                true,
                true,
                "rules.toml",
                &content,
            ));
        }
    }

    if let Some(dir_str) = dir_path {
        if let Ok(read_dir) = std::fs::read_dir(&dir_str) {
            let mut entries: Vec<(String, std::path::PathBuf, bool)> = Vec::new();
            for entry in read_dir.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                let lower = name.to_ascii_lowercase();
                if lower.ends_with(".toml") {
                    entries.push((name.to_string(), p, true));
                } else if lower.ends_with(".toml.disabled") {
                    entries.push((name.to_string(), p, false));
                }
            }
            entries.sort_by_key(|a| a.0.to_ascii_lowercase());

            for (name, p, enabled) in entries {
                if let Ok(content) = std::fs::read_to_string(&p) {
                    let source_label = format!("rules.d/{name}");
                    packs.push(build_pack_summary(
                        name,
                        p.to_string_lossy().to_string(),
                        enabled,
                        false,
                        &source_label,
                        &content,
                    ));
                }
            }
        }
    }

    packs
}

fn sanitize_pack_filename(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("规则包文件名为空".to_string());
    }
    if trimmed.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) || trimmed.contains("..") {
        return Err("规则包文件名包含非法字符或路径穿越片段".to_string());
    }
    let stem = trimmed
        .strip_suffix(".toml.disabled")
        .or_else(|| trimmed.strip_suffix(".toml"))
        .unwrap_or(trimmed)
        .trim_matches('.');
    if stem.is_empty() {
        return Err("规则包文件名无效".to_string());
    }
    Ok(format!("{stem}.toml"))
}

/// 将一份 `.toml` 规则包校验后导入到 `rules.d/` 目录。
pub fn import_custom_rule_pack(
    file_name: &str,
    content: &str,
    dir_override: Option<&str>,
) -> Result<CustomRulePack, String> {
    let safe_name = sanitize_pack_filename(file_name)?;
    let parsed = parse_rules_toml(content);
    if parsed.is_empty() {
        return Err("未在该 TOML 中解析到任何有效的 [[rule]] 规则项".to_string());
    }
    let dir_str = match dir_override {
        Some(d) => {
            std::fs::create_dir_all(d).map_err(|e| format!("创建目录失败：{e}"))?;
            d.to_string()
        }
        None => ensure_rules_dir()?,
    };
    let dest = Path::new(&dir_str).join(&safe_name);
    std::fs::write(&dest, content).map_err(|e| format!("写入规则包失败：{e}"))?;
    let source_label = format!("rules.d/{safe_name}");
    Ok(build_pack_summary(
        safe_name,
        dest.to_string_lossy().to_string(),
        true,
        false,
        &source_label,
        content,
    ))
}

/// 切换 `rules.d/` 中单个规则包的启用/停用状态（`.toml` ↔ `.toml.disabled`）。
pub fn toggle_custom_rule_pack(
    file_name: &str,
    enable: bool,
    dir_override: Option<&str>,
) -> Result<CustomRulePack, String> {
    if file_name.contains(['/', '\\']) || file_name.contains("..") {
        return Err("非法规则包文件名".to_string());
    }
    let base_toml = sanitize_pack_filename(file_name)?;
    let disabled_name = format!("{base_toml}.disabled");
    let dir_str = dir_override
        .map(str::to_string)
        .unwrap_or_else(default_custom_rules_dir);

    let (src_name, dst_name) = if enable {
        (disabled_name, base_toml)
    } else {
        (base_toml, disabled_name)
    };
    let src_path = Path::new(&dir_str).join(&src_name);
    let dst_path = Path::new(&dir_str).join(&dst_name);

    if src_path.exists() {
        if dst_path.exists() {
            return Err(format!("目标文件已存在：{dst_name}"));
        }
        std::fs::rename(&src_path, &dst_path).map_err(|e| format!("切换规则包状态失败：{e}"))?;
    } else if !dst_path.exists() {
        return Err(format!("找不到规则包：{file_name}"));
    }

    let content =
        std::fs::read_to_string(&dst_path).map_err(|e| format!("读取规则包失败：{e}"))?;
    let source_label = format!("rules.d/{dst_name}");
    Ok(build_pack_summary(
        dst_name,
        dst_path.to_string_lossy().to_string(),
        enable,
        false,
        &source_label,
        &content,
    ))
}

/// 校验并返回用户 `rules.toml` 及 `rules.d/*.toml`（已启用）中每条规则的命中与安全状态。
#[must_use]
pub fn audit_custom_rules(cfg: &ScanConfig) -> Vec<CustomRuleAudit> {
    list_custom_rule_packs(cfg)
        .into_iter()
        .filter(|p| p.enabled)
        .flat_map(|p| p.rules)
        .collect()
}

/// 读取并扫描用户 `rules.toml` 及 `rules.d/*.toml`（已启用）中的外部自定义规则。
#[must_use]
pub fn scan_custom_rules(cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let (single_path, dir_path) = collect_rule_sources(cfg);
    let mut things = Vec::new();
    let mut issues = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();

    if let Some(path_str) = single_path {
        if let Ok(content) = std::fs::read_to_string(&path_str) {
            let (t, i) = scan_custom_rules_from_str_with_source(&content, "rules.toml", cfg, &mut seen_ids);
            things.extend(t);
            issues.extend(i);
        }
    }

    if let Some(dir_str) = dir_path {
        if let Ok(read_dir) = std::fs::read_dir(&dir_str) {
            let mut entries: Vec<(String, std::path::PathBuf)> = Vec::new();
            for entry in read_dir.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if name.to_ascii_lowercase().ends_with(".toml") {
                        entries.push((name.to_string(), p));
                    }
                }
            }
            entries.sort_by_key(|a| a.0.to_ascii_lowercase());

            for (name, p) in entries {
                if let Ok(content) = std::fs::read_to_string(&p) {
                    let source = format!("rules.d/{name}");
                    let (t, i) = scan_custom_rules_from_str_with_source(&content, &source, cfg, &mut seen_ids);
                    things.extend(t);
                    issues.extend(i);
                }
            }
        }
    }

    (things, issues)
}

#[cfg(test)]
fn scan_custom_rules_from_str(content: &str, cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let mut seen = std::collections::HashSet::new();
    scan_custom_rules_from_str_with_source(content, "rules.toml", cfg, &mut seen)
}

fn scan_custom_rules_from_str_with_source(
    content: &str,
    source_file: &str,
    cfg: &ScanConfig,
    seen_ids: &mut std::collections::HashSet<String>,
) -> (Vec<Thing>, Vec<Issue>) {
    let rules = parse_rules_toml(content);
    let exclude_keys = wfs::prepare_exclude_keys(&cfg.exclude_paths);
    let mut things = Vec::new();
    let mut issues = Vec::new();

    for rule in rules {
        let resolved_path = resolve_rule_path(&rule);

        if let Err(reason) = validate_target_path(&resolved_path) {
            issues.push(Issue {
                code: "custom-rule-blocked".to_string(),
                path: resolved_path,
                detail: format!("外部规则 [{}]（{source_file}）被拦截：{reason}", rule.id),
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

        let mut warnings = vec![format!("来自外部规则 {source_file}，默认永不预选")];
        if recent {
            warnings.push("7 天内有写入".to_string());
        }

        let unique_id = if seen_ids.insert(rule.id.clone()) {
            rule.id.clone()
        } else {
            let scoped = format!(
                "{}:{}",
                source_file
                    .trim_start_matches("rules.d/")
                    .trim_end_matches(".toml"),
                rule.id
            );
            seen_ids.insert(scoped.clone());
            scoped
        };

        let item = ReclaimItem {
            id: format!("custom:{unique_id}"),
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
            rule_id: format!("custom-{unique_id}"),
            warnings,
            covers: Vec::new(),
        };

        things.push(Thing {
            id: format!("custom:{unique_id}"),
            kind: ThingKind::DevCache,
            title: format!("{}（自定义规则）", rule.label),
            path: resolved_path,
            bytes: res.bytes,
            last_active: None,
            activity_source: source_file.to_string(),
            age_days: res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
            detail: Some(format!("声明式外部规则 · {source_file}")),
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

    #[test]
    fn loads_rules_d_packs_and_supports_import_and_toggle() {
        let base = std::env::temp_dir().join(format!(
            "dustpan_rules_d_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let rules_dir = base.join("rules.d");
        let target_a = base.join("cache_a");
        let target_b = base.join("cache_b");
        std::fs::create_dir_all(&target_a).unwrap();
        std::fs::create_dir_all(&target_b).unwrap();
        std::fs::write(target_a.join("a.bin"), vec![1u8; 4096]).unwrap();
        std::fs::write(target_b.join("b.bin"), vec![2u8; 8192]).unwrap();

        let toml_a = format!(
            "[[rule]]\nid = \"pack-a\"\nlabel = \"包 A\"\npath = \"{}\"\n",
            target_a.to_string_lossy().replace('\\', "\\\\")
        );
        let toml_b = format!(
            "[[rule]]\nid = \"pack-b\"\nlabel = \"包 B\"\npath = \"{}\"\n",
            target_b.to_string_lossy().replace('\\', "\\\\")
        );

        let dir_str = rules_dir.to_string_lossy().to_string();
        let pack_a = import_custom_rule_pack("alpha.toml", &toml_a, Some(&dir_str)).unwrap();
        assert!(pack_a.enabled);
        assert_eq!(pack_a.ready_count, 1);
        let _ = import_custom_rule_pack("beta", &toml_b, Some(&dir_str)).unwrap();

        // 拒绝路径穿越与空 TOML
        assert!(import_custom_rule_pack("../evil.toml", &toml_a, Some(&dir_str)).is_err());
        assert!(import_custom_rule_pack("empty.toml", "# nothing", Some(&dir_str)).is_err());

        // 停用 beta.toml 后，list 仍可见（enabled=false），但扫描跳过它
        let toggled = toggle_custom_rule_pack("beta.toml", false, Some(&dir_str)).unwrap();
        assert!(!toggled.enabled);
        assert!(toggled.file_name.ends_with(".toml.disabled"));

        let mut cfg = ScanConfig::new(vec![]);
        cfg.custom_rules_path = Some(base.join("missing_rules.toml").to_string_lossy().to_string());
        cfg.custom_rules_dir = Some(dir_str.clone());
        cfg.min_custom_rule_bytes = 1024;

        let packs = list_custom_rule_packs(&cfg);
        assert_eq!(packs.len(), 2);
        let (things, _issues) = scan_custom_rules(&cfg);
        assert_eq!(things.len(), 1);
        assert_eq!(things[0].id, "custom:pack-a");

        // 重新启用 beta.toml 后两边都扫到
        let re_enabled = toggle_custom_rule_pack("beta.toml.disabled", true, Some(&dir_str)).unwrap();
        assert!(re_enabled.enabled);
        let (things2, _) = scan_custom_rules(&cfg);
        assert_eq!(things2.len(), 2);

        let _ = std::fs::remove_dir_all(&base);
    }
}
