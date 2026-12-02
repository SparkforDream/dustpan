//! 系统 Temp 目录残留识别。
//!
//! 按三层识别，由最安全到次安全，每层已覆盖的路径不再被后续层重复计入：
//! 1. **内容去重**：按 `(大小, 首尾 8KB SHA-256)` 预分组并做全量 SHA-256 核验，
//!    每组保留最新 1 份，多余副本可安全回收（解决 Vite `*.tmp.js` 等高频重复产物）。
//! 2. **已知可再生安装包**：`electron-*.zip`、`rustup-init.exe`、`*.msi`、`*.exe` 安装包。
//! 3. **按年龄（≥ 30 天未写入）**：无进程持有且不在保护名单中的旧文件/旧目录。
//!
//! 绝不触碰：
//! - `Diagnostics`（Windows 崩溃转储）
//! - 名字含 `dsh-` / `claude-` / `codex-` 且带时间戳的目录（可能是活跃 Agent 现场）
//! - 任何独占打开失败（被进程持有）的文件或含占用文件的目录

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs::{self as wfs, WalkOptions};
use sha2::{Digest, Sha256};

use crate::{RECENT_SECONDS, SLEEP_DAYS, ScanConfig, parse_timestamp_name};

/// 首尾采样窗口大小（8 KB）。
const SAMPLE_WINDOW: usize = 8192;
/// 判定目录占用时最多抽检的文件数。
const DIR_LOCK_CHECK_LIMIT: usize = 512;

/// 默认系统 Temp 路径（优先 `LOCALAPPDATA\Temp`，退回 `std::env::temp_dir()`）。
#[must_use]
pub fn default_temp_dir() -> String {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let candidate = format!(r"{local}\Temp");
        if wfs::is_dir(&candidate) {
            return wfs::real_path(&candidate);
        }
    }
    wfs::real_path(&std::env::temp_dir().to_string_lossy())
}

/// 扫描 Temp 目录残留。
#[must_use]
pub fn scan_temp_dir(cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let raw_root = cfg
        .temp_dir
        .clone()
        .unwrap_or_else(default_temp_dir);
    let root = wfs::real_path(&raw_root);
    if !wfs::is_dir(&root) {
        return (Vec::new(), Vec::new());
    }

    let min_bytes = cfg.min_temp_bytes;
    let mut issues = Vec::new();
    let mut items = Vec::new();
    let mut claimed: HashSet<String> = HashSet::new();

    let entries = collect_root_entries(&root, &mut issues);

    // 第一层：内容去重（仅限 Temp 根下普通、非空、未占用的文件）
    let dup_items = scan_duplicates(&entries, min_bytes, &mut claimed);
    items.extend(dup_items);

    // 第二层：已知可再生的下载/安装包
    let pkg_items = scan_installers(&entries, cfg.now, min_bytes, &mut claimed);
    items.extend(pkg_items);

    // 第三层：超过 30 天未写且无进程占用的旧目录与旧文件
    let aged_items = scan_aged(&entries, cfg, min_bytes, &claimed);
    items.extend(aged_items);

    if items.is_empty() {
        return (Vec::new(), issues);
    }

    items.sort_by_key(|it| std::cmp::Reverse(it.estimate));
    let total_bytes: u64 = items.iter().map(|it| it.bytes).sum();

    let thing = Thing {
        id: "temp:local".to_string(),
        kind: ThingKind::System,
        title: "系统临时目录 (Temp)".to_string(),
        path: root,
        bytes: total_bytes,
        last_active: None,
        activity_source: "mtime".to_string(),
        age_days: None,
        detail: Some("重复构建产物、安装包与超期无占用临时残留".to_string()),
        markers: vec!["temp".to_string()],
        items,
    };

    (vec![thing], issues)
}

#[derive(Debug, Clone)]
struct RootEntry {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
    mtime: f64,
}

fn collect_root_entries(root: &str, issues: &mut Vec<Issue>) -> Vec<RootEntry> {
    let Ok(rd) = std::fs::read_dir(wfs::long_path(root)) else {
        issues.push(Issue {
            code: "temp_unreadable".to_string(),
            path: root.to_string(),
            detail: "无法读取 Temp 目录".to_string(),
        });
        return Vec::new();
    };

    let mut out = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let raw_path = format!(r"{root}\{name}");
        if wfs::is_reparse_point(&raw_path) {
            continue;
        }
        let path = wfs::real_path(&raw_path);
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        if is_dir && is_protected_temp_dir(&name) {
            continue;
        }
        let mtime = wfs::mtime_of(&meta);
        let size = if is_dir { 0 } else { meta.len() };
        out.push(RootEntry {
            name,
            path,
            is_dir,
            size,
            mtime,
        });
    }
    out
}

/// 保护名单：`Diagnostics` 以及名字含 `dsh-`/`claude-`/`codex-` 且带时间戳特征的目录。
#[must_use]
pub fn is_protected_temp_dir(name: &str) -> bool {
    let lower = name.to_lowercase();
    if lower == "diagnostics" {
        return true;
    }
    let is_agent_prefix =
        lower.contains("dsh-") || lower.contains("claude-") || lower.contains("codex-");
    is_agent_prefix && has_timestamp_like_segment(&lower)
}

/// 判断目录名是否包含时间戳、日期或长数字批次特征。
fn has_timestamp_like_segment(lower: &str) -> bool {
    if parse_timestamp_name(lower).is_some() {
        return true;
    }
    // 匹配形如 2026-11-26 / 20261126 / 1764000000 或 6 位以上连续数字
    let mut run = 0usize;
    for b in lower.bytes() {
        if b.is_ascii_digit() {
            run += 1;
            if run >= 6 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    // 匹配 YYYY-MM-DD 形式
    let bytes = lower.as_bytes();
    if bytes.len() >= 10 {
        for w in bytes.windows(10) {
            if w[0..4].iter().all(u8::is_ascii_digit)
                && (w[4] == b'-' || w[4] == b'_')
                && w[5..7].iter().all(u8::is_ascii_digit)
                && (w[7] == b'-' || w[7] == b'_')
                && w[8..10].iter().all(u8::is_ascii_digit)
            {
                return true;
            }
        }
    }
    false
}

/// 首尾各 8 KB 的采样 SHA-256（文件 ≤ 16 KB 时等价于全量 SHA-256）。
fn sample_sha256(path: &str, size: u64) -> Option<[u8; 32]> {
    let mut f = File::open(wfs::long_path(path)).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(size.to_le_bytes());

    if size <= (SAMPLE_WINDOW * 2) as u64 {
        let mut buf = Vec::with_capacity(size as usize);
        f.read_to_end(&mut buf).ok()?;
        hasher.update(&buf);
    } else {
        let mut head = [0u8; SAMPLE_WINDOW];
        f.read_exact(&mut head).ok()?;
        hasher.update(head);

        f.seek(SeekFrom::End(-(SAMPLE_WINDOW as i64))).ok()?;
        let mut tail = [0u8; SAMPLE_WINDOW];
        f.read_exact(&mut tail).ok()?;
        hasher.update(tail);
    }

    let out = hasher.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    Some(arr)
}

/// 全量内容 SHA-256，防止“首尾相同但中间不同”的碰撞误删。
fn full_sha256(path: &str) -> Option<[u8; 32]> {
    let mut f = File::open(wfs::long_path(path)).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let out = hasher.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    Some(arr)
}

/// 提取文件扩展模式（保留 `.tmp.js` 这类双后缀，便于清晰分组展示）。
fn dup_pattern(name: &str) -> String {
    let lower = name.to_lowercase();
    for double in [".tmp.js", ".tmp.mjs", ".tmp.cjs", ".tar.gz"] {
        if lower.ends_with(double) {
            return format!("*{double}");
        }
    }
    if let Some(pos) = lower.rfind('.') {
        let ext = &lower[pos..];
        if ext.len() > 1 && ext.len() <= 10 {
            return format!("*{ext}");
        }
    }
    "其他重复文件".to_string()
}

fn scan_duplicates(
    entries: &[RootEntry],
    min_bytes: u64,
    claimed: &mut HashSet<String>,
) -> Vec<ReclaimItem> {
    // 1. 先按大小预分组，唯一大小直接跳过，零内容 I/O
    let mut by_size: HashMap<u64, Vec<&RootEntry>> = HashMap::new();
    for e in entries {
        if e.is_dir || e.size == 0 {
            continue;
        }
        by_size.entry(e.size).or_default().push(e);
    }

    // 2. 同大小 ≥ 2：先过独占打开 + 首尾 8KB 哈希
    let mut by_sample: HashMap<(u64, [u8; 32]), Vec<&RootEntry>> = HashMap::new();
    for (size, group) in by_size {
        if group.len() < 2 {
            continue;
        }
        for e in group {
            if !wfs::is_exclusively_openable(&e.path) {
                continue;
            }
            if let Some(h) = sample_sha256(&e.path, size) {
                by_sample.entry((size, h)).or_default().push(e);
            }
        }
    }

    // 3. 首尾命中 ≥ 2：大文件再做全量 SHA-256 确认真重复
    let mut exact_groups: Vec<Vec<&RootEntry>> = Vec::new();
    for ((size, _), group) in by_sample {
        if group.len() < 2 {
            continue;
        }
        if size <= (SAMPLE_WINDOW * 2) as u64 {
            exact_groups.push(group);
            continue;
        }
        let mut by_full: HashMap<[u8; 32], Vec<&RootEntry>> = HashMap::new();
        for e in group {
            if let Some(fh) = full_sha256(&e.path) {
                by_full.entry(fh).or_default().push(e);
            }
        }
        for (_, sub) in by_full {
            if sub.len() >= 2 {
                exact_groups.push(sub);
            }
        }
    }

    // 4. 每组保留最新 1 份，多余副本按模式汇总成 ReclaimItem
    struct Bucket {
        unique_groups: usize,
        total_files: usize,
        delete_paths: Vec<String>,
        delete_bytes: u64,
        sample_path: String,
    }
    let mut buckets: BTreeMap<String, Bucket> = BTreeMap::new();

    for mut group in exact_groups {
        // 最新的排第一保留；mtime 相同按路径字典序稳定保留
        group.sort_by(|a, b| {
            b.mtime
                .partial_cmp(&a.mtime)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.path.cmp(&b.path))
        });

        let keep = group[0];
        let pat = dup_pattern(&keep.name);
        let b = buckets.entry(pat).or_insert_with(|| Bucket {
            unique_groups: 0,
            total_files: 0,
            delete_paths: Vec::new(),
            delete_bytes: 0,
            sample_path: keep.path.clone(),
        });
        b.unique_groups += 1;
        b.total_files += group.len();

        for dup in &group[1..] {
            b.delete_paths.push(dup.path.clone());
            b.delete_bytes += dup.size;
            claimed.insert(dup.path.clone());
        }
    }

    let mut items = Vec::new();
    for (pat, b) in buckets {
        if b.delete_bytes < min_bytes || b.delete_paths.is_empty() {
            continue;
        }
        let slug = pat.replace(['*', '.'], "").replace(' ', "-");
        let slug = if slug.is_empty() {
            "other".to_string()
        } else {
            slug
        };
        items.push(ReclaimItem {
            id: format!("temp:dedup:{slug}"),
            label: format!("重复临时文件（{pat}，删 {} 份冗余副本）", b.delete_paths.len()),
            tier: Tier::Regenerable,
            bytes: b.delete_bytes,
            estimate: b.delete_bytes,
            estimate_is_lower_bound: false,
            path: Some(b.sample_path),
            action: Action::Delete {
                paths: b.delete_paths,
            },
            restore: Some("每份唯一内容已保留最新 1 个副本，且构建产物可从源码重建".to_string()),
            reason: format!(
                "SHA-256 核验完全一致：{} 个文件仅含 {} 种唯一内容，保留各组最新 1 份后其余可安全删除",
                b.total_files, b.unique_groups
            ),
            preselected: true,
            confidence: Confidence::High,
            rule_id: "temp-content-dedup".to_string(),
            warnings: Vec::new(),
            covers: Vec::new(),
        });
    }
    items
}

/// 识别已知可再生的安装包/下载压缩包。
#[must_use]
pub fn is_known_installer(name: &str) -> bool {
    let lower = name.to_lowercase();
    if lower == "rustup-init.exe" {
        return true;
    }
    if lower.starts_with("electron-") && lower.ends_with(".zip") {
        return true;
    }
    lower.ends_with(".msi") || lower.ends_with(".exe")
}

fn scan_installers(
    entries: &[RootEntry],
    now: f64,
    min_bytes: u64,
    claimed: &mut HashSet<String>,
) -> Vec<ReclaimItem> {
    let mut items = Vec::new();
    for e in entries {
        if e.is_dir || e.size < min_bytes || claimed.contains(&e.path) {
            continue;
        }
        if !is_known_installer(&e.name) {
            continue;
        }
        if !wfs::is_exclusively_openable(&e.path) {
            continue;
        }
        claimed.insert(e.path.clone());

        let age_days = ((now - e.mtime) / 86400.0).max(0.0);
        let recent = now - e.mtime < RECENT_SECONDS;
        let sleeping = age_days >= SLEEP_DAYS;

        let mut warnings = Vec::new();
        if recent {
            warnings.push("7 天内下载或写入，默认不预选".to_string());
        } else if !sleeping {
            warnings.push(format!(
                "写入于 {} 天前（不足 30 天），默认不预选",
                age_days.round() as u64
            ));
        }

        let slug: String = e
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();

        items.push(ReclaimItem {
            id: format!("temp:pkg:{slug}"),
            label: format!("临时安装包：{}", e.name),
            tier: Tier::Regenerable,
            bytes: e.size,
            estimate: e.size,
            estimate_is_lower_bound: false,
            path: Some(e.path.clone()),
            action: Action::Delete {
                paths: vec![e.path.clone()],
            },
            restore: Some("从官方渠道重新下载安装包".to_string()),
            reason: format!(
                "Temp 目录下的下载/安装包，未处于进程占用（距上次写入 {:.0} 天）",
                age_days
            ),
            preselected: sleeping && !recent,
            confidence: Confidence::Medium,
            rule_id: "temp-known-installer".to_string(),
            warnings,
            covers: Vec::new(),
        });
    }
    items
}

fn scan_aged(
    entries: &[RootEntry],
    cfg: &ScanConfig,
    min_bytes: u64,
    claimed: &HashSet<String>,
) -> Vec<ReclaimItem> {
    let mut items = Vec::new();
    let mut old_file_paths = Vec::new();
    let mut old_file_bytes = 0u64;
    let mut oldest_file_days = 0.0f64;

    let walk_opts = WalkOptions {
        budget: cfg.budget,
        ..Default::default()
    };

    for e in entries {
        if claimed.contains(&e.path) {
            continue;
        }
        if e.is_dir {
            // 先查子目录体积与内部最新写入时间，防止外层目录旧但内部有新文件
            let (res, _) = wfs::walk_tree(&e.path, &walk_opts);
            if res.bytes < min_bytes {
                continue;
            }
            let newest = res.newest.unwrap_or(e.mtime);
            let age_days = ((cfg.now - newest) / 86400.0).max(0.0);
            if age_days < SLEEP_DAYS {
                continue;
            }
            if wfs::dir_has_locked_file(&e.path, DIR_LOCK_CHECK_LIMIT) {
                continue;
            }

            let slug: String = e
                .name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' {
                        c.to_ascii_lowercase()
                    } else {
                        '_'
                    }
                })
                .collect();

            items.push(ReclaimItem {
                id: format!("temp:aged-dir:{slug}"),
                label: format!("超期临时目录：{}", e.name),
                tier: Tier::Regenerable,
                bytes: res.bytes,
                estimate: res.bytes,
                estimate_is_lower_bound: false,
                path: Some(e.path.clone()),
                action: Action::Delete {
                    paths: vec![e.path.clone()],
                },
                restore: Some("临时目录，相关程序下次运行按需重建".to_string()),
                reason: format!(
                    "已 {:.0} 天无写入（{} 个文件）且无进程占用",
                    age_days, res.files
                ),
                preselected: true,
                confidence: Confidence::Medium,
                rule_id: "temp-aged-dir".to_string(),
                warnings: Vec::new(),
                covers: Vec::new(),
            });
        } else {
            let age_days = ((cfg.now - e.mtime) / 86400.0).max(0.0);
            if age_days < SLEEP_DAYS || e.size == 0 {
                continue;
            }
            if !wfs::is_exclusively_openable(&e.path) {
                continue;
            }
            old_file_paths.push(e.path.clone());
            old_file_bytes += e.size;
            if age_days > oldest_file_days {
                oldest_file_days = age_days;
            }
        }
    }

    if old_file_bytes >= min_bytes && !old_file_paths.is_empty() {
        let sample = old_file_paths[0].clone();
        let count = old_file_paths.len();
        items.push(ReclaimItem {
            id: "temp:aged-files".to_string(),
            label: format!("超期散落临时文件（{count} 个）"),
            tier: Tier::Regenerable,
            bytes: old_file_bytes,
            estimate: old_file_bytes,
            estimate_is_lower_bound: false,
            path: Some(sample),
            action: Action::Delete {
                paths: old_file_paths,
            },
            restore: Some("临时文件，相关程序下次运行按需重建".to_string()),
            reason: format!(
                "{count} 个文件均超过 30 天未写入（最老 {:.0} 天）且无进程占用",
                oldest_file_days
            ),
            preselected: true,
            confidence: Confidence::Medium,
            rule_id: "temp-aged-files".to_string(),
            warnings: Vec::new(),
            covers: Vec::new(),
        });
    }

    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, SystemTime};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn scratch(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-scratch")
            .join(format!("tempdir-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let canon = std::fs::canonicalize(&base).unwrap();
        PathBuf::from(wfs::short_path(&canon.to_string_lossy()))
    }

    fn write_bytes(path: &std::path::Path, data: &[u8]) {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        let mut f = File::create(path).unwrap();
        f.write_all(data).unwrap();
    }

    fn set_age_days(path: &std::path::Path, days: u64) {
        let old = SystemTime::now() - Duration::from_secs(days * 86400);
        let f = OpenOptions::new().write(true).open(path).unwrap();
        f.set_modified(old).unwrap();
    }

    fn cfg_for(dir: &std::path::Path) -> ScanConfig {
        let mut cfg = ScanConfig::new(vec![]);
        cfg.include_temp = true;
        cfg.temp_dir = Some(dir.to_string_lossy().to_string());
        cfg.min_temp_bytes = 1024;
        cfg
    }

    #[test]
    fn dedup_deletes_only_exact_duplicates_and_keeps_one() {
        let dir = scratch("dedup");
        let payload = vec![b'A'; 40_000];
        let mut diff_mid = payload.clone();
        diff_mid[20_000] = b'B'; // 首尾 8KB 相同但中间不同，绝不能算重复

        write_bytes(&dir.join("a1.tmp.js"), &payload);
        write_bytes(&dir.join("a2.tmp.js"), &payload);
        write_bytes(&dir.join("a3.tmp.js"), &payload);
        write_bytes(&dir.join("diff.tmp.js"), &diff_mid);

        let (things, _) = scan_temp_dir(&cfg_for(&dir));
        assert_eq!(things.len(), 1);
        let dedup = things[0]
            .items
            .iter()
            .find(|it| it.rule_id == "temp-content-dedup")
            .expect("应识别出重复 tmp.js");

        match &dedup.action {
            Action::Delete { paths } => {
                assert_eq!(paths.len(), 2, "3 份相同保留 1 份，删 2 份");
                assert!(
                    !paths.iter().any(|p| p.ends_with("diff.tmp.js")),
                    "首尾同但中间不同的文件不能误判"
                );
            }
            _ => panic!("期望 Delete 动作"),
        }
        assert_eq!(dedup.estimate, 80_000);
        assert!(dedup.preselected);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn installers_detected_with_restore_and_preselect_by_age() {
        let dir = scratch("pkg");
        let fresh = dir.join("electron-33.4.11.zip");
        let old = dir.join("rustup-init.exe");
        write_bytes(&fresh, &vec![1u8; 4096]);
        write_bytes(&old, &vec![2u8; 4096]);
        set_age_days(&old, 45);

        let (things, _) = scan_temp_dir(&cfg_for(&dir));
        assert_eq!(things.len(), 1);
        let fresh_item = things[0]
            .items
            .iter()
            .find(|it| it.label.contains("electron-33.4.11.zip"))
            .unwrap();
        let old_item = things[0]
            .items
            .iter()
            .find(|it| it.label.contains("rustup-init.exe"))
            .unwrap();

        assert!(!fresh_item.preselected, "新下载安装包不预选");
        assert!(old_item.preselected, "超过 30 天的安装包可预选");
        assert!(fresh_item.restore.is_some());
        assert!(old_item.restore.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn protected_dirs_and_locked_files_are_never_touched() {
        let dir = scratch("protect");
        // 受保护目录（就算很老也不能碰）
        let diag = dir.join("Diagnostics").join("crash.dmp");
        let dsh_ts = dir.join("dsh-acl-skill-1764000000").join("data.bin");
        let claude_ts = dir.join("claude-2026-10-01").join("sess.bin");
        // 普通超期目录（应该识别）
        let stale = dir.join("old-build-cache").join("blob.bin");
        // 被进程独占打开的超期文件（必须跳过）
        let locked = dir.join("locked.bin");

        for p in [&diag, &dsh_ts, &claude_ts, &stale, &locked] {
            write_bytes(p, &vec![9u8; 4096]);
            set_age_days(p, 60);
        }

        // 用 share_mode(0) 模拟其它进程独占持有 locked.bin
        let _guard = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&locked)
            .unwrap();

        let (things, _) = scan_temp_dir(&cfg_for(&dir));
        assert_eq!(things.len(), 1);
        let labels: Vec<&str> = things[0].items.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.iter().any(|l| l.contains("old-build-cache")));
        assert!(!labels.iter().any(|l| l.contains("Diagnostics")));
        assert!(!labels.iter().any(|l| l.contains("dsh-")));
        assert!(!labels.iter().any(|l| l.contains("claude-")));
        assert!(!things[0].items.iter().any(|i| i.id == "temp:aged-files"));

        drop(_guard);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
