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
        rel: r".ollama\models",
        restore: Some("ollama pull <模型名>"),
        reason: "Ollama 下载的模型权重",
        note: None,
    },
    ModelRule {
        id: "huggingface",
        label: "HuggingFace 缓存",
        rel: r".cache\huggingface",
        restore: Some("重新从 HuggingFace 下载"),
        reason: "transformers / diffusers 下载的权重与数据集",
        note: Some("hub 子目录里可能混着数据集，不全是模型"),
    },
    ModelRule {
        id: "modelscope",
        label: "ModelScope 缓存",
        rel: r".cache\modelscope",
        restore: Some("重新从 ModelScope 下载"),
        reason: "ModelScope 下载的权重",
        note: None,
    },
    ModelRule {
        id: "lmstudio",
        label: "LM Studio 模型",
        rel: r".cache\lm-studio\models",
        restore: Some("重新在 LM Studio 里下载"),
        reason: "LM Studio 的 GGUF 模型",
        note: None,
    },
    ModelRule {
        id: "torch-hub",
        label: "Torch Hub 缓存",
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
const MIN_MODEL_BYTES: u64 = 50_000_000;

/// 扫全部模型目录。
#[must_use]
pub fn scan_models(cfg: &ScanConfig) -> (Vec<Thing>, Vec<agentsweep_core::Issue>) {
    let home = home_dir();
    let mut things = Vec::new();
    let issues = Vec::new();

    for rule in RULES {
        let path = format!("{home}\\{}", rule.rel);
        if !wfs::is_dir(&path) {
            continue;
        }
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
        if weight_bytes < MIN_MODEL_BYTES {
            continue;
        }

        let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);

        let mut item = ReclaimItem {
            id: format!("model:{}", rule.id),
            label: rule.label.to_string(),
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

        things.push(Thing {
            id: format!("model:{}", rule.id),
            kind: ThingKind::Model,
            title: rule.label.to_string(),
            path,
            bytes: res.bytes,
            last_active: None,
            activity_source: "文件改动".to_string(),
            age_days: res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
            detail: Some(format!("{} 个权重文件", weights.len())),
            markers: Vec::new(),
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
}
