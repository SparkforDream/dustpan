//! 本地模型权重：Ollama / HuggingFace / ModelScope / LM Studio / Torch Hub。
//!
//! 这是体积最大的一类（动辄几十 GB），但**永远不预选**。
//!
//! 理由：模型不是"能重建"的东西，是"要重下"的东西。重下一个 70B 模型
//! 要几小时和几十 GB 流量，而且国内网络下常常下不动。这类东西该由人
//! 明确决定，不能因为"30 天没动过"就替用户勾上。
//!
//! 判定只做两件事：**路径固定 + 里面确实有权重文件**。
//! 没有权重文件的不当模型——有些工具会把配置也放在同一层目录。

use agentsweep_core::{Action, Confidence, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs as wfs;

use crate::{RECENT_SECONDS, ScanConfig, caches::home_dir};

/// 一条模型规则。
struct ModelRule {
    id: &'static str,
    label: &'static str,
    /// 优先检查的标准环境变量 `(变量名, 可选子目录)`，兼容 C 盘外迁用户。
    env_vars: &'static [(&'static str, &'static str)],
    /// 相对用户主目录。可能含 `~` 之外的占位（这里不用）。
    rel: &'static str,
    restore: Option<&'static str>,
    reason: &'static str,
    note: Option<&'static str>,
}

const RULES: &[ModelRule] = &[
    ModelRule {
        id: "ollama",
        label: "Ollama 模型",
        env_vars: &[("OLLAMA_MODELS", "")],
        rel: r".ollama\models",
        restore: Some("ollama pull <模型名>"),
        reason: "Ollama 下载的模型权重",
        note: None,
    },
    ModelRule {
        id: "huggingface",
        label: "HuggingFace 缓存",
        env_vars: &[
            ("HUGGINGFACE_HUB_CACHE", ""),
            ("HF_HUB_CACHE", ""),
            ("HF_HOME", "hub"),
            ("HF_HOME", ""),
        ],
        rel: r".cache\huggingface",
        restore: Some("重新从 HuggingFace 下载"),
        reason: "transformers / diffusers 下载的权重与数据集",
        note: Some("hub 子目录里可能混着数据集，不全是模型"),
    },
    ModelRule {
        id: "modelscope",
        label: "ModelScope 缓存",
        env_vars: &[("MODELSCOPE_CACHE", "")],
        rel: r".cache\modelscope",
        restore: Some("重新从 ModelScope 下载"),
        reason: "ModelScope 下载的权重",
        note: None,
    },
    ModelRule {
        id: "lmstudio",
        label: "LM Studio 模型",
        env_vars: &[("LMSTUDIO_MODELS_DIR", "")],
        rel: r".cache\lm-studio\models",
        restore: Some("重新在 LM Studio 里下载"),
        reason: "LM Studio 的 GGUF 模型",
        note: None,
    },
    ModelRule {
        id: "torch-hub",
        label: "Torch Hub 缓存",
        env_vars: &[("TORCH_HOME", "hub"), ("TORCH_HOME", "")],
        rel: r".cache\torch\hub",
        restore: Some("torch.hub.load 会重新下载"),
        reason: "PyTorch 预训练权重",
        note: None,
    },
];

/// 权重文件扩展名。没有这些文件就不当模型。
const WEIGHT_EXTENSIONS: &[&str] = &[
    "gguf", "ggml", "safetensors", "bin", "pt", "pth", "onnx", "ckpt", "h5", "msgpack",
    "npz", "model",
];

/// 小于这个体积不当模型——几十 MB 的是配置或分片索引。
pub(crate) const MIN_MODEL_BYTES: u64 = 50_000_000;

/// 收集某条模型规则对应的去重候选路径（环境变量优先 + 默认位置，应对外迁到 D/E 盘）。
fn candidate_model_paths(rule: &ModelRule, home: &str) -> Vec<(String, bool)> {
    let mut cands: Vec<(String, bool)> = Vec::new();
    for &(var_name, sub) in rule.env_vars {
        if let Ok(raw) = std::env::var(var_name) {
            let trimmed = raw.trim().trim_matches('"');
            if !trimmed.is_empty() {
                let p = if sub.is_empty() {
                    trimmed.to_string()
                } else {
                    format!("{}\\{sub}", trimmed.trim_end_matches(['\\', '/']))
                };
                if wfs::is_dir(&p) && !cands.iter().any(|(existing, _)| wfs::same_dir(existing, &p))
                {
                    cands.push((p, true));
                    break;
                }
            }
        }
    }
    let default_path = format!("{home}\\{}", rule.rel);
    if wfs::is_dir(&default_path)
        && !cands
            .iter()
            .any(|(existing, _)| wfs::same_dir(existing, &default_path))
    {
        cands.push((default_path, false));
    }
    cands
}

/// 扫全部模型目录（优先感知环境变量，同时兼容用户自定义额外模型目录）。
#[must_use]
pub fn scan_models(cfg: &ScanConfig) -> (Vec<Thing>, Vec<agentsweep_core::Issue>) {
    let home = home_dir();
    let exclude_keys = wfs::prepare_exclude_keys(&cfg.exclude_paths);
    let mut things = Vec::new();
    let issues = Vec::new();
    let mut seen_dirs: Vec<String> = Vec::new();

    for rule in RULES {
        let candidates = candidate_model_paths(rule, &home);
        for (idx, (path, from_env)) in candidates.into_iter().enumerate() {
            if wfs::is_excluded(&path, &exclude_keys)
                || seen_dirs.iter().any(|existing| wfs::same_dir(existing, &path))
            {
                continue;
            }
            seen_dirs.push(path.clone());
            let opts = wfs::WalkOptions {
                budget: cfg.budget,
                collect_files: true,
                ..Default::default()
            };
            let (res, files) = wfs::walk_tree(&path, &opts);

            let weights: Vec<&wfs::FileInfo> = files
                .iter()
                .filter(|f| {
                    f.path
                        .rsplit('.')
                        .next()
                        .is_some_and(|ext| WEIGHT_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
                })
                .collect();

            // 没有权重文件的不当模型
            if weights.is_empty() {
                continue;
            }
            let weight_bytes: u64 = weights.iter().map(|f| f.alloc).sum();
            if weight_bytes < cfg.min_model_bytes {
                continue;
            }

            let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
            let item_id = if idx == 0 {
                format!("model:{}", rule.id)
            } else {
                format!("model:{}:default", rule.id)
            };
            let title = if idx == 0 {
                rule.label.to_string()
            } else {
                format!("{}（默认位置）", rule.label)
            };

            let mut item = ReclaimItem {
                id: item_id.clone(),
                label: title.clone(),
                // 模型是「你的文件」，不是「可再生缓存」
                tier: Tier::Yours,
                bytes: res.bytes,
                // 只用权重部分算可腾出量：配置和小文件删了也省不了几 KB
                estimate: weight_bytes,
                estimate_is_lower_bound: false,
                path: Some(path.clone()),
                action: Action::Delete {
                    paths: vec![path.clone()],
                },
                restore: rule.restore.map(str::to_string),
                reason: rule.reason.to_string(),
                preselected: false, // 模型永远不预选
                confidence: Confidence::High,
                rule_id: rule.id.to_string(),
                warnings: vec![format!(
                    "共 {} 个权重文件，合计约 {}",
                    weights.len(),
                    agentsweep_core::human(weight_bytes)
                )],
                covers: Vec::new(),
            };
            if let Some(note) = rule.note {
                item.warnings.push(note.to_string());
            }
            if recent {
                item.warnings.push("7 天内有写入".to_string());
            }
            item.warnings
                .push("模型要重新下载，不是能本地重建的东西".to_string());

            let detail = if from_env {
                format!("{} 个权重文件 · 路径来自环境变量", weights.len())
            } else {
                format!("{} 个权重文件", weights.len())
            };

            things.push(Thing {
                id: item_id,
                kind: ThingKind::Model,
                title,
                path,
                bytes: res.bytes,
                last_active: None,
                activity_source: "文件改动".to_string(),
                age_days: res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
                detail: Some(detail),
                markers: Vec::new(),
                items: vec![item],
            });
        }
    }

    // 扫描用户在设置页追加的自定义模型仓（如 ComfyUI / SD / 自定义盘权重目录）
    for (idx, raw_dir) in cfg.custom_model_dirs.iter().enumerate() {
        let path = raw_dir.trim().trim_matches('"').to_string();
        if path.is_empty()
            || !wfs::is_dir(&path)
            || wfs::is_excluded(&path, &exclude_keys)
            || seen_dirs.iter().any(|existing| wfs::same_dir(existing, &path))
        {
            continue;
        }
        seen_dirs.push(path.clone());

        let opts = wfs::WalkOptions {
            budget: cfg.budget,
            collect_files: true,
            ..Default::default()
        };
        let (res, files) = wfs::walk_tree(&path, &opts);
        let weights: Vec<&wfs::FileInfo> = files
            .iter()
            .filter(|f| {
                std::path::Path::new(&f.path)
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(str::to_ascii_lowercase)
                    .is_some_and(|e| WEIGHT_EXTENSIONS.contains(&e.as_str()))
            })
            .collect();
        if weights.is_empty() {
            continue;
        }
        let weight_bytes: u64 = weights.iter().map(|f| f.alloc).sum();
        if weight_bytes < cfg.min_model_bytes {
            continue;
        }

        let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
        let folder_name = std::path::Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("自定义模型目录");
        let item_id = format!("model:custom:{idx}");
        let title = format!("自定义模型仓 · {folder_name}");

        let mut item = ReclaimItem {
            id: item_id.clone(),
            label: title.clone(),
            tier: Tier::Yours,
            bytes: res.bytes,
            estimate: weight_bytes,
            estimate_is_lower_bound: false,
            path: Some(path.clone()),
            action: Action::Delete {
                paths: vec![path.clone()],
            },
            restore: Some("请自行确认模型来源与重新下载方式".to_string()),
            reason: "用户在设置中登记的自定义本地模型权重目录".to_string(),
            preselected: false,
            confidence: Confidence::High,
            rule_id: "custom-model-dir".to_string(),
            warnings: vec![
                format!(
                    "共 {} 个权重文件，合计约 {}",
                    weights.len(),
                    agentsweep_core::human(weight_bytes)
                ),
                "模型要重新下载，不是能本地重建的东西".to_string(),
            ],
            covers: Vec::new(),
        };
        if recent {
            item.warnings.push("7 天内有写入".to_string());
        }

        things.push(Thing {
            id: item_id,
            kind: ThingKind::Model,
            title,
            path,
            bytes: res.bytes,
            last_active: None,
            activity_source: "文件改动".to_string(),
            age_days: res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
            detail: Some(format!("{} 个权重文件 · 自定义模型目录", weights.len())),
            markers: vec!["自定义目录".to_string()],
            items: vec![item],
        });
    }

    things.sort_by_key(|x| std::cmp::Reverse(x.reclaimable()));
    (things, issues)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_have_unique_ids() {
        let mut seen = std::collections::HashSet::new();
        for r in RULES {
            assert!(seen.insert(r.id));
        }
    }

    #[test]
    fn every_rule_has_restore() {
        for r in RULES {
            assert!(
                r.restore.is_some(),
                "{} 没有恢复方式，用户删了就不知道怎么办",
                r.id
            );
        }
    }

    #[test]
    fn weight_extensions_cover_common_formats() {
        for ext in ["gguf", "safetensors", "bin", "pt", "onnx"] {
            assert!(WEIGHT_EXTENSIONS.contains(&ext), "{ext} 应当被认成权重");
        }
    }

    #[test]
    fn custom_model_dir_detects_weights_and_never_preselects() {
        let tmp = std::env::temp_dir().join(format!(
            "dustpan_custom_model_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("demo.safetensors"), vec![1u8; 8192]).unwrap();

        let mut cfg = ScanConfig::new(vec![]);
        cfg.min_model_bytes = 1024;
        cfg.custom_model_dirs = vec![tmp.to_string_lossy().to_string()];

        let (things, _) = scan_models(&cfg);
        let found = things
            .iter()
            .find(|t| t.id.starts_with("model:custom:"))
            .expect("should detect custom model dir");
        assert_eq!(found.kind, ThingKind::Model);
        assert_eq!(found.items[0].tier, Tier::Yours);
        assert!(!found.items[0].preselected);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
