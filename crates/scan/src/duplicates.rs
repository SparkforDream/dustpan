//! 跨目录重复大文件识别（v0.7）。
//!
//! 采用「同体积分组 → 首尾 64KB 抽样哈希 → 全量 SHA-256 精确校验」三段式极速去重：
//! 1. 严格跳过 OneDrive / iCloud 云占位文件（绝不触发云端回拉下载）；
//! 2. 严格跳过 `.git`、符号链接 / Junction、系统敏感目录与用户排除目录；
//! 3. 所有重复项默认**永不预选**，仅标注推荐保留的一份（最新修改时间），
//!    由用户手动勾选多余副本后走标准回收站清理。

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;

use agentsweep_fs as wfs;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 默认重复大文件最小体积阈值：32 MB。
pub const DEFAULT_DUPLICATE_MIN_BYTES: u64 = 32 * 1024 * 1024;
/// 首尾抽样读取字节数（64 KB）。
const SAMPLE_CHUNK: usize = 64 * 1024;
/// 重解析点属性位。
const ATTR_REPARSE_POINT: u32 = 0x0000_0400;
/// 跳过扫描的常见版本控制/依赖目录名。
const SKIP_DIR_NAMES: &[&str] = &[".git", "$recycle.bin", "system volume information"];

/// 一组内容完全一致的重复文件中的一个副本。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateFile {
    pub path: String,
    pub mtime: f64,
    /// 推荐保留的副本（默认取修改时间最新的一份）。
    pub is_recommended_keep: bool,
}

/// 一组全量 SHA-256 校验通过的重复大文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub id: String,
    pub sha256: String,
    pub size_bytes: u64,
    /// 保留 1 份后最多可释放的冗余字节：`size_bytes * (files.len() - 1)`。
    pub wasted_bytes: u64,
    pub files: Vec<DuplicateFile>,
}

/// 跨目录重复大文件扫描报告。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateReport {
    pub roots: Vec<String>,
    pub min_bytes: u64,
    pub scanned_files: u64,
    pub skipped_cloud_files: u64,
    pub phase1_candidates: usize,
    pub phase2_candidates: usize,
    pub total_wasted_bytes: u64,
    pub groups: Vec<DuplicateGroup>,
}

struct FileCandidate {
    path: String,
    size: u64,
    mtime: f64,
}

/// 执行三段式跨目录重复大文件扫描（纯只读）。
#[must_use]
pub fn scan_duplicate_files(
    roots: &[String],
    exclude_paths: &[String],
    min_bytes: u64,
    max_groups: usize,
) -> DuplicateReport {
    let exclude_keys = wfs::prepare_exclude_keys(exclude_paths);
    let mut by_size: HashMap<u64, Vec<FileCandidate>> = HashMap::new();
    let mut scanned_files: u64 = 0;
    let mut skipped_cloud_files: u64 = 0;
    let mut seen_paths: std::collections::HashSet<String> = std::collections::HashSet::new();

    // Phase 1: 按体积分组
    for root in roots {
        let clean = wfs::short_path(root);
        if !wfs::is_dir(&clean) || wfs::is_excluded(&clean, &exclude_keys) {
            continue;
        }
        let mut stack: Vec<PathBuf> = vec![PathBuf::from(wfs::long_path(&clean))];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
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

                let p = entry.path();
                let shown = wfs::short_path(&p.to_string_lossy());
                if wfs::is_excluded(&shown, &exclude_keys) {
                    continue;
                }

                if ft.is_dir() {
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if SKIP_DIR_NAMES.contains(&name.as_str()) {
                        continue;
                    }
                    stack.push(p);
                } else if ft.is_file() {
                    if wfs::is_cloud_placeholder_attrs(attrs) {
                        skipped_cloud_files += 1;
                        continue;
                    }
                    scanned_files += 1;
                    let sz = meta.file_size();
                    if sz < min_bytes {
                        continue;
                    }
                    let norm = wfs::normalize_match_key(&shown);
                    if !seen_paths.insert(norm) {
                        continue;
                    }
                    by_size.entry(sz).or_default().push(FileCandidate {
                        path: shown,
                        size: sz,
                        mtime: wfs::mtime_of(&meta),
                    });
                }
            }
        }
    }

    // 过滤仅出现 1 次的体积
    let phase1_groups: Vec<Vec<FileCandidate>> = by_size
        .into_values()
        .filter(|list| list.len() >= 2)
        .collect();
    let phase1_candidates: usize = phase1_groups.iter().map(Vec::len).sum();

    // Phase 2: 首尾 64KB + 体积 抽样哈希
    let mut by_sample: HashMap<(u64, [u8; 32]), Vec<FileCandidate>> = HashMap::new();
    for group in phase1_groups {
        for cand in group {
            if let Ok(sample_digest) = partial_sample_hash(&cand.path, cand.size) {
                by_sample
                    .entry((cand.size, sample_digest))
                    .or_default()
                    .push(cand);
            }
        }
    }

    let phase2_groups: Vec<Vec<FileCandidate>> = by_sample
        .into_values()
        .filter(|list| list.len() >= 2)
        .collect();
    let phase2_candidates: usize = phase2_groups.iter().map(Vec::len).sum();

    // Phase 3: 全量 SHA-256 精确校验（并按 inode 过滤同硬链接避免把硬链接误判为重复副本！）
    let mut groups: Vec<DuplicateGroup> = Vec::new();
    for group in phase2_groups {
        // 同卷同 inode 的硬链接共享同一份物理块，不算重复浪费空间
        let mut unique_inodes: Vec<FileCandidate> = Vec::new();
        let mut seen_inode: std::collections::HashSet<(u64, u64)> =
            std::collections::HashSet::new();
        for cand in group {
            if let Some(info) = wfs::file_info(&cand.path) {
                if info.index != 0 && !seen_inode.insert(info.key()) {
                    continue;
                }
            }
            unique_inodes.push(cand);
        }
        if unique_inodes.len() < 2 {
            continue;
        }

        let mut by_full: HashMap<String, Vec<FileCandidate>> = HashMap::new();
        for cand in unique_inodes {
            if let Ok(hex) = full_sha256_hex(&cand.path) {
                by_full.entry(hex).or_default().push(cand);
            }
        }

        for (sha256, mut files) in by_full {
            if files.len() < 2 {
                continue;
            }
            // 按修改时间降序，最新的一份推荐保留
            files.sort_by(|a, b| {
                b.mtime
                    .partial_cmp(&a.mtime)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.path.cmp(&b.path))
            });
            let size_bytes = files[0].size;
            let wasted_bytes = size_bytes.saturating_mul((files.len() - 1) as u64);
            let dup_files: Vec<DuplicateFile> = files
                .into_iter()
                .enumerate()
                .map(|(idx, f)| DuplicateFile {
                    path: f.path,
                    mtime: f.mtime,
                    is_recommended_keep: idx == 0,
                })
                .collect();
            let short_hash = &sha256[..sha256.len().min(12)];
            groups.push(DuplicateGroup {
                id: format!("dup-{short_hash}"),
                sha256,
                size_bytes,
                wasted_bytes,
                files: dup_files,
            });
        }
    }

    groups.sort_by_key(|g| std::cmp::Reverse(g.wasted_bytes));
    groups.truncate(max_groups.clamp(1, 200));
    let total_wasted_bytes: u64 = groups.iter().map(|g| g.wasted_bytes).sum();

    DuplicateReport {
        roots: roots.to_vec(),
        min_bytes,
        scanned_files,
        skipped_cloud_files,
        phase1_candidates,
        phase2_candidates,
        total_wasted_bytes,
        groups,
    }
}

fn partial_sample_hash(path: &str, size: u64) -> std::io::Result<[u8; 32]> {
    let mut f = File::open(wfs::long_path(path))?;
    let mut hasher = Sha256::new();
    hasher.update(size.to_le_bytes());

    let head_len = (size as usize).min(SAMPLE_CHUNK);
    let mut buf = vec![0u8; head_len];
    f.read_exact(&mut buf)?;
    hasher.update(&buf);

    if size > (SAMPLE_CHUNK as u64) {
        let tail_start = size.saturating_sub(SAMPLE_CHUNK as u64);
        f.seek(SeekFrom::Start(tail_start))?;
        let mut tail = vec![0u8; SAMPLE_CHUNK];
        let n = f.read(&mut tail)?;
        hasher.update(&tail[..n]);
    }

    let out = hasher.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    Ok(arr)
}

fn full_sha256_hex(path: &str) -> std::io::Result<String> {
    let mut f = File::open(wfs::long_path(path))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn scratch(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch")
            .join(format!("dupes-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_data(path: &Path, data: &[u8]) {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        let mut f = File::create(path).unwrap();
        f.write_all(data).unwrap();
    }

    #[test]
    fn three_stage_dedupe_finds_true_duplicates_and_rejects_false_positives() {
        let root = scratch("3stage");
        let payload = vec![0x42u8; 200_000];
        let mut mid_diff = payload.clone();
        mid_diff[100_000] = 0x99; // 首尾 64KB 完全一致，仅中间字节不同，考验 Phase 3 全量校验

        write_data(&root.join("dir_a/model.gguf"), &payload);
        write_data(&root.join("dir_b/model_copy.gguf"), &payload);
        write_data(&root.join("dir_c/model_almost.gguf"), &mid_diff);
        write_data(&root.join("dir_d/unique.bin"), &vec![0x11u8; 210_000]);

        let report = scan_duplicate_files(
            &[root.to_string_lossy().to_string()],
            &[],
            100_000,
            20,
        );

        assert_eq!(report.phase1_candidates, 3, "同体积 3 个文件进入 Phase 2");
        assert_eq!(report.phase2_candidates, 3, "首尾一致的 3 个文件进入 Phase 3");
        assert_eq!(report.groups.len(), 1, "Phase 3 全量 SHA-256 必须筛出中间不同的假重复");
        assert_eq!(report.groups[0].files.len(), 2);
        assert_eq!(report.groups[0].wasted_bytes, 200_000);
        assert_eq!(
            report.groups[0]
                .files
                .iter()
                .filter(|f| f.is_recommended_keep)
                .count(),
            1
        );

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn hardlinks_are_not_misreported_as_wasted_duplicates() {
        let root = scratch("hardlink");
        let a = root.join("orig.bin");
        let b = root.join("link.bin");
        write_data(&a, &vec![0x77u8; 150_000]);
        if std::fs::hard_link(&a, &b).is_err() {
            std::fs::remove_dir_all(&root).ok();
            return;
        }

        let report = scan_duplicate_files(
            &[root.to_string_lossy().to_string()],
            &[],
            100_000,
            20,
        );
        assert!(
            report.groups.is_empty(),
            "同一 inode 的硬链接不占双倍空间，不得误报为重复文件"
        );
        std::fs::remove_dir_all(&root).ok();
    }
}
