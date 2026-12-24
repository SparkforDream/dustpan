//! 规则外大户透视与交互式热力树图（v0.7）。
//!
//! 只读钻取任意根目录下“未命中任何内置规则、但占用空间巨大”的文件夹与大文件
//! （例如遗忘的数据集压缩包、模型训练 Checkpoint、膨胀的本地 SQLite），
//! 支持分层 TreeMap 钻取以及一键生成 `rules.d/*.toml` 规则草稿。

use std::collections::HashSet;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use agentsweep_fs as wfs;
use serde::{Deserialize, Serialize};

/// 默认大户透视单次遍历条目上限，防止超大规模盘卡死界面。
pub const DEFAULT_HEAVY_BUDGET: u64 = 250_000;
/// 默认大户最小列出阈值（10 MB）。
pub const DEFAULT_HEAVY_MIN_BYTES: u64 = 10 * 1024 * 1024;
/// 重解析点属性位。
const ATTR_REPARSE_POINT: u32 = 0x0000_0400;

/// 热力树图 / Top-N 大户节点。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeavyNode {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub bytes: u64,
    pub file_count: u64,
    pub share_pct: f64,
    #[serde(default)]
    pub children: Vec<HeavyNode>,
}

/// 规则外大户透视报告。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeavyReport {
    pub root: String,
    pub total_bytes: u64,
    pub excluded_covered_count: usize,
    pub skipped_cloud_files: u64,
    pub scanned_files: u64,
    pub scanned_dirs: u64,
    pub truncated: bool,
    /// 直接子节点热力树（含 2 层子级以便前端 TreeMap 即时渲染与钻取）。
    pub tree: Vec<HeavyNode>,
    /// 跨层 Top-N 规则外大目录。
    pub top_dirs: Vec<HeavyNode>,
    /// 跨层 Top-N 规则外大文件。
    pub top_files: Vec<HeavyNode>,
}

struct WalkCtx {
    covered_keys: Vec<String>,
    exclude_keys: Vec<String>,
    budget: u64,
    seen: u64,
    truncated: bool,
    excluded_covered_count: usize,
    skipped_cloud_files: u64,
    scanned_files: u64,
    scanned_dirs: u64,
    top_dirs: Vec<HeavyNode>,
    top_files: Vec<HeavyNode>,
    min_bytes: u64,
}

/// 扫描指定根目录下未命中已知规则的大目录与大文件（纯只读）。
#[must_use]
pub fn scan_heavy_uncovered(
    root: &str,
    covered_paths: &[String],
    exclude_paths: &[String],
    max_tree_depth: usize,
    top_n: usize,
    min_bytes: u64,
) -> HeavyReport {
    let clean_root = wfs::short_path(root);
    let mut ctx = WalkCtx {
        covered_keys: wfs::prepare_exclude_keys(covered_paths),
        exclude_keys: wfs::prepare_exclude_keys(exclude_paths),
        budget: DEFAULT_HEAVY_BUDGET,
        seen: 0,
        truncated: false,
        excluded_covered_count: 0,
        skipped_cloud_files: 0,
        scanned_files: 0,
        scanned_dirs: 0,
        top_dirs: Vec::new(),
        top_files: Vec::new(),
        min_bytes,
    };

    if !wfs::is_dir(&clean_root) {
        return HeavyReport {
            root: clean_root,
            total_bytes: 0,
            excluded_covered_count: 0,
            skipped_cloud_files: 0,
            scanned_files: 0,
            scanned_dirs: 0,
            truncated: false,
            tree: Vec::new(),
            top_dirs: Vec::new(),
            top_files: Vec::new(),
        };
    }

    let root_node = walk_heavy_dir(
        &PathBuf::from(wfs::long_path(&clean_root)),
        &clean_root,
        0,
        max_tree_depth.clamp(1, 3),
        &mut ctx,
    );
    let total_bytes = root_node.bytes;

    // 回填百分比
    let mut tree = root_node.children;
    annotate_share(&mut tree, total_bytes);
    tree.sort_by_key(|n| std::cmp::Reverse(n.bytes));
    tree.truncate(48);

    let limit = top_n.clamp(1, 60);
    // 去重并排序 top_dirs / top_files
    ctx.top_dirs.sort_by_key(|n| std::cmp::Reverse(n.bytes));
    let mut seen_dir: HashSet<String> = HashSet::new();
    ctx.top_dirs.retain(|n| seen_dir.insert(wfs::normalize_match_key(&n.path)));
    ctx.top_dirs.truncate(limit);
    annotate_share(&mut ctx.top_dirs, total_bytes);

    ctx.top_files.sort_by_key(|n| std::cmp::Reverse(n.bytes));
    ctx.top_files.truncate(limit);
    annotate_share(&mut ctx.top_files, total_bytes);

    HeavyReport {
        root: clean_root,
        total_bytes,
        excluded_covered_count: ctx.excluded_covered_count,
        skipped_cloud_files: ctx.skipped_cloud_files,
        scanned_files: ctx.scanned_files,
        scanned_dirs: ctx.scanned_dirs,
        truncated: ctx.truncated,
        tree,
        top_dirs: ctx.top_dirs,
        top_files: ctx.top_files,
    }
}

fn annotate_share(nodes: &mut [HeavyNode], total_bytes: u64) {
    for n in nodes {
        n.share_pct = if total_bytes == 0 {
            0.0
        } else {
            ((n.bytes as f64 / total_bytes as f64) * 1000.0).round() / 10.0
        };
        if !n.children.is_empty() {
            let parent_bytes = n.bytes.max(1);
            annotate_share(&mut n.children, parent_bytes);
        }
    }
}

fn walk_heavy_dir(
    full_dir: &Path,
    shown_dir: &str,
    depth: usize,
    max_tree_depth: usize,
    ctx: &mut WalkCtx,
) -> HeavyNode {
    let name = Path::new(shown_dir)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| shown_dir.to_string());

    let mut total_bytes: u64 = 0;
    let mut file_count: u64 = 0;
    let mut children: Vec<HeavyNode> = Vec::new();

    let Ok(rd) = std::fs::read_dir(full_dir) else {
        return HeavyNode {
            path: shown_dir.to_string(),
            name,
            is_dir: true,
            bytes: 0,
            file_count: 0,
            share_pct: 0.0,
            children,
        };
    };

    for entry in rd.flatten() {
        ctx.seen += 1;
        if ctx.seen > ctx.budget {
            ctx.truncated = true;
            break;
        }

        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let attrs = meta.file_attributes();
        if (attrs & ATTR_REPARSE_POINT) != 0 {
            continue;
        }

        let entry_name = entry.file_name().to_string_lossy().to_string();
        if ft.is_dir() && entry_name.eq_ignore_ascii_case(".git") {
            continue;
        }

        let entry_full = entry.path();
        let entry_shown = wfs::short_path(&entry_full.to_string_lossy());

        if wfs::is_excluded(&entry_shown, &ctx.exclude_keys) {
            continue;
        }
        if !ctx.covered_keys.is_empty() && is_exact_or_under(&entry_shown, &ctx.covered_keys) {
            ctx.excluded_covered_count += 1;
            continue;
        }

        if ft.is_dir() {
            ctx.scanned_dirs += 1;
            let sub = walk_heavy_dir(&entry_full, &entry_shown, depth + 1, max_tree_depth, ctx);
            total_bytes = total_bytes.saturating_add(sub.bytes);
            file_count = file_count.saturating_add(sub.file_count);

            if sub.bytes >= ctx.min_bytes {
                ctx.top_dirs.push(HeavyNode {
                    path: sub.path.clone(),
                    name: sub.name.clone(),
                    is_dir: true,
                    bytes: sub.bytes,
                    file_count: sub.file_count,
                    share_pct: 0.0,
                    children: Vec::new(),
                });
            }

            if depth < max_tree_depth && sub.bytes > 0 {
                children.push(sub);
            }
        } else if ft.is_file() {
            if wfs::is_cloud_placeholder_attrs(attrs) {
                ctx.skipped_cloud_files += 1;
                continue;
            }
            ctx.scanned_files += 1;
            let sz = meta.file_size();
            total_bytes = total_bytes.saturating_add(sz);
            file_count += 1;

            if sz >= ctx.min_bytes {
                ctx.top_files.push(HeavyNode {
                    path: entry_shown.clone(),
                    name: entry_name.clone(),
                    is_dir: false,
                    bytes: sz,
                    file_count: 1,
                    share_pct: 0.0,
                    children: Vec::new(),
                });
            }

            if depth < max_tree_depth && sz >= ctx.min_bytes.min(1024 * 1024) {
                children.push(HeavyNode {
                    path: entry_shown,
                    name: entry_name,
                    is_dir: false,
                    bytes: sz,
                    file_count: 1,
                    share_pct: 0.0,
                    children: Vec::new(),
                });
            }
        }
    }

    if !children.is_empty() {
        children.sort_by_key(|c| std::cmp::Reverse(c.bytes));
        children.truncate(24);
    }

    HeavyNode {
        path: shown_dir.to_string(),
        name,
        is_dir: true,
        bytes: total_bytes,
        file_count,
        share_pct: 0.0,
        children,
    }
}

fn is_exact_or_under(path: &str, keys: &[String]) -> bool {
    let key = wfs::normalize_match_key(path);
    for ex in keys {
        if key == *ex {
            return true;
        }
        if key.len() > ex.len()
            && key.starts_with(ex.as_str())
            && key.as_bytes()[ex.len()] == b'\\'
        {
            return true;
        }
    }
    false
}

/// 将用户选中的未知大目录一键生成 `rules.d/<slug>.toml` 规则草稿（返回 `(filename, toml_content)`）。
///
/// 会先经过 `custom_rules::validate_target_path` 安全校验，拒绝盘根/主目录/系统目录/凭据目录。
pub fn draft_rule_pack_toml(
    dir_path: &str,
    label_override: Option<&str>,
) -> Result<(String, String), String> {
    let clean = wfs::short_path(dir_path.trim());
    crate::custom_rules::validate_target_path(&clean).map_err(str::to_string)?;

    let raw_name = Path::new(&clean)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "custom-dir".to_string());

    let mut slug: String = raw_name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug = slug.trim_matches('-').to_string();
    let slug = if slug.is_empty() {
        "heavy-dir".to_string()
    } else {
        slug
    };

    let filename = format!("heavy-{slug}.toml");
    let label = label_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("大户目录：{raw_name}"));
    let escaped_path = clean.replace('\\', "\\\\").replace('"', "\\\"");
    let escaped_label = label.replace('"', "\\\"");

    let content = format!(
        "# 由 Dustpan 规则外大户透视自动生成的规则草稿\n\
# 安全红线：外部规则永不默认预选，且永远受 Dustpan 路径护栏保护。\n\n\
[[rule]]\n\
id = \"heavy-{slug}\"\n\
label = \"{escaped_label}\"\n\
path = \"{escaped_path}\"\n\
tier = \"yours\"\n\
reason = \"由规则外大户透视发现并由用户主动加入规则目录\"\n\
restore = \"清理前请确认该目录内容不再需要，默认移入回收站\"\n"
    );

    Ok((filename, content))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn scratch(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch")
            .join(format!("heavy-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        PathBuf::from(wfs::real_path(&dir.to_string_lossy()))
    }

    fn write_len(path: &Path, len: usize) {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(&vec![0x55; len]).unwrap();
    }

    #[test]
    fn heavy_scanner_excludes_covered_and_ranks_uncovered() {
        let root = scratch("rank");
        let covered = root.join("node_modules");
        write_len(&covered.join("big.bin"), 400_000);
        write_len(&root.join("datasets/checkpoint.ckpt"), 250_000);
        write_len(&root.join("datasets/shard2.bin"), 100_000);
        write_len(&root.join("small/note.txt"), 1_000);

        let report = scan_heavy_uncovered(
            &root.to_string_lossy(),
            &[covered.to_string_lossy().to_string()],
            &[],
            2,
            10,
            50_000,
        );

        assert_eq!(report.excluded_covered_count, 1);
        assert_eq!(report.total_bytes, 351_000);
        assert_eq!(report.top_dirs.len(), 1);
        assert_eq!(report.top_dirs[0].name, "datasets");
        assert_eq!(report.top_dirs[0].bytes, 350_000);
        assert_eq!(report.top_files.len(), 2);
        assert_eq!(report.top_files[0].name, "checkpoint.ckpt");

        let (fname, toml) = draft_rule_pack_toml(&root.join("datasets").to_string_lossy(), None).unwrap();
        assert_eq!(fname, "heavy-datasets.toml");
        let parsed = crate::custom_rules::parse_rules_toml(&toml);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "heavy-datasets");

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn draft_rule_pack_blocks_protected_dirs() {
        assert!(draft_rule_pack_toml(r"C:\", None).is_err());
        assert!(draft_rule_pack_toml(r"C:\Windows\System32", None).is_err());
        assert!(draft_rule_pack_toml(r"C:\Users\me\.ssh", None).is_err());
    }
}
