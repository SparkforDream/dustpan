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

use std::collections::{HashMap, HashSet};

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

/// 把 HuggingFace `models--org--repo` 目录名美化成 `org/repo`。
fn format_hf_repo_name(dir_name: &str) -> Option<(bool, String)> {
    if let Some(rest) = dir_name.strip_prefix("models--") {
        return Some((false, rest.replace("--", "/")));
    }
    if let Some(rest) = dir_name.strip_prefix("datasets--") {
        return Some((true, rest.replace("--", "/")));
    }
    None
}

/// 在已遍历出的文件列表里，识别中断残留的断点碎片（HF `.incomplete` / Ollama `*-partial`）。
fn collect_broken_fragments(
    files: &[wfs::FileInfo],
    rule_id: &str,
    cfg: &ScanConfig,
) -> Option<ReclaimItem> {
    let min_frag = cfg.min_model_bytes.min(1_000_000);
    let broken: Vec<&wfs::FileInfo> = files
        .iter()
        .filter(|f| {
            let lower = f.path.to_ascii_lowercase();
            let is_incomplete = lower.ends_with(".incomplete")
                || lower.ends_with("-partial")
                || lower.ends_with(".part");
            // 至少 1 小时无写入，避开正在下载中的文件
            is_incomplete && (cfg.now - f.mtime) >= 3600.0
        })
        .collect();
    if broken.is_empty() {
        return None;
    }
    let total_bytes: u64 = broken.iter().map(|f| f.alloc.max(f.logical)).sum();
    if total_bytes < min_frag {
        return None;
    }
    let newest = broken.iter().map(|f| f.mtime).fold(0.0_f64, f64::max);
    let recent = cfg.now - newest < RECENT_SECONDS;
    let paths: Vec<String> = broken.iter().map(|f| f.path.clone()).collect();
    let first_path = paths.first().cloned();
    let mut warnings = vec![format!("发现 {} 个中断残留碎片文件", paths.len())];
    if recent {
        warnings.push("7 天内有写入，清理前请确认无正在进行的下载任务".to_string());
    }
    Some(ReclaimItem {
        id: format!("model:{rule_id}:broken-fragments"),
        label: format!("下载中断残留碎片（{} 个文件）", paths.len()),
        tier: Tier::Lossless,
        bytes: total_bytes,
        estimate: total_bytes,
        estimate_is_lower_bound: false,
        path: first_path,
        action: Action::Delete { paths },
        restore: Some("属于未完成下载的半截文件，删除后重新拉取会自动重下".to_string()),
        reason: "模型拉取中断留下的 .incomplete / -partial 残片，模型运行时无法加载".to_string(),
        preselected: !recent,
        confidence: Confidence::High,
        rule_id: format!("{rule_id}-broken-fragments"),
        warnings,
        covers: Vec::new(),
    })
}

/// 尝试将 HuggingFace 缓存拆分为按 `models--*` / `datasets--*` 仓库独立勾选的细粒度条目。
fn build_hf_repo_items(
    root: &str,
    rule: &ModelRule,
    cfg: &ScanConfig,
    exclude_keys: &[String],
) -> Vec<ReclaimItem> {
    let hub_dir = {
        let sub = format!("{}\\hub", root.trim_end_matches(['\\', '/']));
        if wfs::is_dir(&sub) { sub } else { root.to_string() }
    };
    let mut items = Vec::new();
    let opts = wfs::WalkOptions {
        budget: cfg.budget,
        ..Default::default()
    };
    for child in wfs::dir_children(&hub_dir) {
        let Some((is_dataset, pretty)) = format_hf_repo_name(&child) else {
            continue;
        };
        let repo_path = format!("{hub_dir}\\{child}");
        if !wfs::is_dir(&repo_path) || wfs::is_excluded(&repo_path, exclude_keys) {
            continue;
        }
        let (res, _) = wfs::walk_tree(&repo_path, &opts);
        if res.bytes < cfg.min_model_bytes {
            continue;
        }
        let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
        let kind_label = if is_dataset { "数据集" } else { "模型" };
        let mut warnings = vec!["模型要重新下载，永远默认不预选".to_string()];
        if recent {
            warnings.push("7 天内有写入".to_string());
        }
        items.push(ReclaimItem {
            id: format!("model:{}:repo:{child}", rule.id),
            label: format!("{kind_label} · {pretty}"),
            tier: Tier::Yours,
            bytes: res.bytes,
            estimate: res.bytes,
            estimate_is_lower_bound: false,
            path: Some(repo_path.clone()),
            action: Action::Delete {
                paths: vec![repo_path],
            },
            restore: rule.restore.map(str::to_string),
            reason: format!("HuggingFace 独立缓存仓库（{pretty}），可按需单独清理"),
            preselected: false,
            confidence: Confidence::High,
            rule_id: format!("{}-repo", rule.id),
            warnings,
            covers: Vec::new(),
        });
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.estimate));
    items.truncate(24);
    items
}

/// 将包含多个大型独立权重文件的目录拆分为单文件条目（上限 20 个最重文件，永不预选）。
fn build_per_weight_items(
    prefix_id: &str,
    weights: &[&wfs::FileInfo],
    restore: Option<&str>,
    reason: &str,
    cfg: &ScanConfig,
) -> Vec<ReclaimItem> {
    let mut big: Vec<&wfs::FileInfo> = weights
        .iter()
        .copied()
        .filter(|f| f.alloc.max(f.logical) >= cfg.min_model_bytes)
        .collect();
    if big.len() < 2 {
        return Vec::new();
    }
    big.sort_by_key(|f| std::cmp::Reverse(f.alloc.max(f.logical)));
    big.truncate(20);

    big.into_iter()
        .enumerate()
        .map(|(i, f)| {
            let size = f.alloc.max(f.logical);
            let name = std::path::Path::new(&f.path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&f.path);
            let recent = cfg.now - f.mtime < RECENT_SECONDS;
            let mut warnings = vec!["单个权重文件，永远默认不预选".to_string()];
            if recent {
                warnings.push("7 天内有写入".to_string());
            }
            ReclaimItem {
                id: format!("{prefix_id}:w:{i}"),
                label: name.to_string(),
                tier: Tier::Yours,
                bytes: size,
                estimate: size,
                estimate_is_lower_bound: false,
                path: Some(f.path.clone()),
                action: Action::Delete {
                    paths: vec![f.path.clone()],
                },
                restore: restore.map(str::to_string),
                reason: reason.to_string(),
                preselected: false,
                confidence: Confidence::High,
                rule_id: "model-weight-file".to_string(),
                warnings,
                covers: Vec::new(),
            }
        })
        .collect()
}

/// 解析单个 Ollama OCI 清单 JSON，提取所有引用的 `blobs/sha256-*` 文件名。
fn parse_ollama_manifest_digests(json_text: &str) -> Option<Vec<String>> {
    let val: serde_json::Value = serde_json::from_str(json_text).ok()?;
    let mut digests = Vec::new();
    if let Some(d) = val
        .get("config")
        .and_then(|c| c.get("digest"))
        .and_then(|s| s.as_str())
    {
        if let Some(hex) = d.strip_prefix("sha256:") {
            digests.push(format!("sha256-{hex}").to_ascii_lowercase());
        }
    }
    if let Some(layers) = val.get("layers").and_then(|l| l.as_array()) {
        for layer in layers {
            if let Some(d) = layer.get("digest").and_then(|s| s.as_str()) {
                if let Some(hex) = d.strip_prefix("sha256:") {
                    digests.push(format!("sha256-{hex}").to_ascii_lowercase());
                }
            }
        }
    }
    if digests.is_empty() {
        None
    } else {
        Some(digests)
    }
}

/// 深度解析 Ollama 模型目录：按 `manifests/` 拆分独立模型，并精准找出未被引用的孤儿 Blob。
fn build_ollama_items(
    root: &str,
    files: &[wfs::FileInfo],
    cfg: &ScanConfig,
) -> Vec<ReclaimItem> {
    let root_clean = root.trim_end_matches(['\\', '/']);
    let manifests_dir = format!("{root_clean}\\manifests");
    let blobs_dir = format!("{root_clean}\\blobs");
    if !wfs::is_dir(&manifests_dir) || !wfs::is_dir(&blobs_dir) {
        return Vec::new();
    }

    // 1. 索引 blobs 目录下的实际文件信息
    let mut blob_map: HashMap<String, &wfs::FileInfo> = HashMap::new();
    let blobs_prefix = format!("{}\\", blobs_dir.to_ascii_lowercase());
    for f in files {
        let lower = f.path.to_ascii_lowercase();
        if lower.starts_with(&blobs_prefix) {
            if let Some(name) = std::path::Path::new(&f.path)
                .file_name()
                .and_then(|s| s.to_str())
            {
                blob_map.insert(name.to_ascii_lowercase(), f);
            }
        }
    }

    // 2. 遍历 manifests，统计每个已安装模型及其引用的 blob 计数
    let mut blob_refcount: HashMap<String, usize> = HashMap::new();
    let mut parsed_models: Vec<(String, String, Vec<String>, f64)> = Vec::new();
    let mut parsed_any_manifest = false;
    let manifests_prefix = format!("{}\\", manifests_dir.to_ascii_lowercase());

    for f in files {
        let lower = f.path.to_ascii_lowercase();
        if !lower.starts_with(&manifests_prefix) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(wfs::long_path(&f.path)) else {
            continue;
        };
        let Some(digests) = parse_ollama_manifest_digests(&text) else {
            continue;
        };
        parsed_any_manifest = true;
        let rel = &f.path[manifests_dir.len()..].trim_start_matches(['\\', '/']);
        let parts: Vec<&str> = rel.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
        let model_ref = match parts.as_slice() {
            [reg, ns, model, tag]
                if reg.eq_ignore_ascii_case("registry.ollama.ai")
                    && ns.eq_ignore_ascii_case("library") =>
            {
                format!("{model}:{tag}")
            }
            [reg, ns, model, tag] if reg.eq_ignore_ascii_case("registry.ollama.ai") => {
                format!("{ns}/{model}:{tag}")
            }
            [.., model, tag] => format!("{model}:{tag}"),
            _ => rel.replace('\\', "/"),
        };
        let unique_digests: HashSet<String> = digests.into_iter().collect();
        for d in &unique_digests {
            *blob_refcount.entry(d.clone()).or_insert(0) += 1;
        }
        parsed_models.push((
            model_ref,
            f.path.clone(),
            unique_digests.into_iter().collect(),
            f.mtime,
        ));
    }

    let mut items = Vec::new();

    // 3. 孤儿 Blob 检测（仅当至少成功解析过 manifest 或 manifests 目录确实为空时才判定，防误杀）
    let manifests_empty = wfs::dir_children(&manifests_dir).is_empty();
    if parsed_any_manifest || manifests_empty {
        let min_orphan = cfg.min_model_bytes.min(1_000_000);
        let mut orphan_paths = Vec::new();
        let mut orphan_bytes = 0u64;
        let mut newest = 0.0_f64;

        for (blob_name, f) in &blob_map {
            if !blob_name.starts_with("sha256-") || blob_name.ends_with("-partial") {
                continue;
            }
            if !blob_refcount.contains_key(blob_name) && (cfg.now - f.mtime) >= 3600.0 {
                orphan_paths.push(f.path.clone());
                orphan_bytes = orphan_bytes.saturating_add(f.alloc.max(f.logical));
                newest = newest.max(f.mtime);
            }
        }
        if !orphan_paths.is_empty() && orphan_bytes >= min_orphan {
            let recent = cfg.now - newest < RECENT_SECONDS;
            let mut warnings = vec![format!(
                "共 {} 个未被任何 Ollama manifest 引用的孤儿权重层",
                orphan_paths.len()
            )];
            if recent {
                warnings.push("7 天内有写入，请确认当前无 ollama pull 任务".to_string());
            }
            items.push(ReclaimItem {
                id: "model:ollama:orphan-blobs".to_string(),
                label: format!("Ollama 未引用孤儿 Blob 层（{} 个）", orphan_paths.len()),
                tier: Tier::Lossless,
                bytes: orphan_bytes,
                estimate: orphan_bytes,
                estimate_is_lower_bound: false,
                path: orphan_paths.first().cloned(),
                action: Action::Delete {
                    paths: orphan_paths,
                },
                restore: Some("未被任何已安装模型引用，删除不影响现有 Ollama 模型".to_string()),
                reason: "校验 Ollama 全部 OCI 清单后确认这些 sha256-* 数据层已成孤儿残留"
                    .to_string(),
                preselected: !recent,
                confidence: Confidence::High,
                rule_id: "ollama-orphan-blobs".to_string(),
                warnings,
                covers: Vec::new(),
            });
        }
    }

    // 4. 按每个已安装模型拆分独立条目（有 ollama CLI 时用 `ollama rm`，无 CLI 时给只读指引，绝不乱删共享层）
    let has_ollama_cli = wfs::tool_exists("ollama");
    let mut model_items = Vec::new();
    for (model_ref, manifest_path, digests, mtime) in parsed_models {
        let mut total_bytes = 0u64;
        let mut unique_bytes = 0u64;
        for d in &digests {
            if let Some(f) = blob_map.get(d) {
                let sz = f.alloc.max(f.logical);
                total_bytes = total_bytes.saturating_add(sz);
                if blob_refcount.get(d).copied().unwrap_or(0) <= 1 {
                    unique_bytes = unique_bytes.saturating_add(sz);
                }
            }
        }
        if total_bytes < cfg.min_model_bytes {
            continue;
        }
        let shared_bytes = total_bytes.saturating_sub(unique_bytes);
        let recent = cfg.now - mtime < RECENT_SECONDS;
        let mut warnings = vec!["本地模型永远默认不预选，请确认不再使用后手动勾选".to_string()];
        if shared_bytes > 10_000_000 {
            warnings.push(format!(
                "其中 {} 权重层与其他模型共享，执行 ollama rm 会自动保留共享层",
                agentsweep_core::human(shared_bytes)
            ));
        }
        if recent {
            warnings.push("7 天内有变动".to_string());
        }

        let slug = model_ref.replace([':', '/', '\\'], "-");
        let (tier, estimate, action) = if has_ollama_cli {
            (
                Tier::Yours,
                unique_bytes.max(1),
                Action::Command {
                    argv: vec!["ollama".to_string(), "rm".to_string(), model_ref.clone()],
                    cwd: None,
                    targets: vec![manifest_path.clone()],
                },
            )
        } else {
            (Tier::Guide, 0, Action::Guide)
        };

        model_items.push(ReclaimItem {
            id: format!("model:ollama:{slug}"),
            label: format!("Ollama 模型 · {model_ref}"),
            tier,
            bytes: total_bytes,
            estimate,
            estimate_is_lower_bound: false,
            path: Some(manifest_path),
            action,
            restore: Some(format!("ollama pull {model_ref}")),
            reason: if has_ollama_cli {
                format!("解析 OCI 清单定位到模型 {model_ref}，将调用官方 `ollama rm` 安全移除")
            } else {
                format!("解析 OCI 清单定位到模型 {model_ref}；未检测到 ollama CLI，仅提供移除指引")
            },
            preselected: false,
            confidence: Confidence::High,
            rule_id: "ollama-model".to_string(),
            warnings,
            covers: Vec::new(),
        });
    }
    model_items.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    model_items.truncate(24);
    items.extend(model_items);
    items
}

/// 扫全部模型目录（优先感知环境变量，同时支持单模型/单权重拆分与中断碎片识别）。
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

            let broken_item = collect_broken_fragments(&files, rule.id, cfg);

            let weights: Vec<&wfs::FileInfo> = files
                .iter()
                .filter(|f| {
                    f.path
                        .rsplit('.')
                        .next()
                        .is_some_and(|ext| WEIGHT_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
                })
                .collect();

            let ollama_items = if rule.id == "ollama" {
                build_ollama_items(&path, &files, cfg)
            } else {
                Vec::new()
            };

            let weight_bytes: u64 = weights.iter().map(|f| f.alloc.max(f.logical)).sum();
            let has_weights = !weights.is_empty() && weight_bytes >= cfg.min_model_bytes;
            if !has_weights && broken_item.is_none() && ollama_items.is_empty() {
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

            let mut items = Vec::new();
            if let Some(frag) = broken_item {
                items.push(frag);
            }

            if !ollama_items.is_empty() {
                items.extend(ollama_items);
            } else if has_weights {
                let granular = if rule.id == "huggingface" {
                    build_hf_repo_items(&path, rule, cfg, &exclude_keys)
                } else {
                    build_per_weight_items(&item_id, &weights, rule.restore, rule.reason, cfg)
                };

                if !granular.is_empty() {
                    items.extend(granular);
                } else {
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
                        restore: rule.restore.map(str::to_string),
                        reason: rule.reason.to_string(),
                        preselected: false,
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
                    items.push(item);
                }
            }

            let detail = if from_env {
                format!("{} 项可检视 · 路径来自环境变量", items.len())
            } else {
                format!("{} 项可检视", items.len())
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
                items,
            });
        }
    }

    // 扫描用户在设置页追加的自定义模型仓（支持按单个大权重文件拆分勾选，永不预选）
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
        let broken_item = collect_broken_fragments(&files, &format!("custom-{idx}"), cfg);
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
        let weight_bytes: u64 = weights.iter().map(|f| f.alloc.max(f.logical)).sum();
        let has_weights = !weights.is_empty() && weight_bytes >= cfg.min_model_bytes;
        if !has_weights && broken_item.is_none() {
            continue;
        }

        let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
        let folder_name = std::path::Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("自定义模型目录");
        let item_id = format!("model:custom:{idx}");
        let title = format!("自定义模型仓 · {folder_name}");

        let mut items = Vec::new();
        if let Some(frag) = broken_item {
            items.push(frag);
        }
        if has_weights {
            let per_weight = build_per_weight_items(
                &item_id,
                &weights,
                Some("请自行确认模型来源与重新下载方式"),
                "自定义模型仓中的独立权重文件，可按需单独清理",
                cfg,
            );
            if !per_weight.is_empty() {
                items.extend(per_weight);
            } else {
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
                items.push(item);
            }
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
            detail: Some(format!("{} 项可检视 · 自定义模型目录", items.len())),
            markers: vec!["自定义目录".to_string()],
            items,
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

    #[test]
    fn custom_model_dir_splits_weights_and_detects_incomplete_fragments() {
        let tmp = std::env::temp_dir().join(format!(
            "dustpan_granular_model_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("qwen-14b.gguf"), vec![1u8; 8192]).unwrap();
        std::fs::write(tmp.join("llama-8b.safetensors"), vec![2u8; 8192]).unwrap();
        std::fs::write(tmp.join("sha256-abc-partial"), vec![3u8; 4096]).unwrap();

        let mut cfg = ScanConfig::new(vec![]);
        cfg.now += 7200.0; // 让 partial 碎片超过 1 小时静默阈值
        cfg.min_model_bytes = 1024;
        cfg.custom_model_dirs = vec![tmp.to_string_lossy().to_string()];

        let (things, _) = scan_models(&cfg);
        let found = things
            .iter()
            .find(|t| t.id.starts_with("model:custom:"))
            .expect("should detect granular custom model dir");
        // 1 broken-fragments (Lossless) + 2 individual weights (Yours, never preselected)
        assert_eq!(found.items.len(), 3);
        assert_eq!(found.items[0].tier, Tier::Lossless);
        assert!(found.items[1..].iter().all(|i| i.tier == Tier::Yours && !i.preselected));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ollama_manifest_splits_models_and_finds_orphan_blobs() {
        let tmp = std::env::temp_dir().join(format!(
            "dustpan_ollama_oci_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let man_dir = tmp.join(r"manifests\registry.ollama.ai\library\qwen2.5");
        let blobs_dir = tmp.join("blobs");
        std::fs::create_dir_all(&man_dir).unwrap();
        std::fs::create_dir_all(&blobs_dir).unwrap();

        let manifest_json = r#"{
            "config": { "digest": "sha256:aaaa1111" },
            "layers": [
                { "digest": "sha256:bbbb2222" }
            ]
        }"#;
        std::fs::write(man_dir.join("7b"), manifest_json).unwrap();
        std::fs::write(blobs_dir.join("sha256-aaaa1111"), vec![1u8; 512]).unwrap();
        std::fs::write(blobs_dir.join("sha256-bbbb2222"), vec![2u8; 8192]).unwrap();
        std::fs::write(blobs_dir.join("sha256-dead9999"), vec![3u8; 4096]).unwrap();

        let mut cfg = ScanConfig::new(vec![]);
        cfg.now += 7200.0;
        cfg.min_model_bytes = 1024;
        let (_res, files) = wfs::walk_tree(
            &tmp.to_string_lossy(),
            &wfs::WalkOptions {
                collect_files: true,
                ..Default::default()
            },
        );
        let items = build_ollama_items(&tmp.to_string_lossy(), &files, &cfg);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].rule_id, "ollama-orphan-blobs");
        assert_eq!(items[0].tier, Tier::Lossless);
        assert_eq!(items[1].label, "Ollama 模型 · qwen2.5:7b");
        assert!(!items[1].preselected);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
