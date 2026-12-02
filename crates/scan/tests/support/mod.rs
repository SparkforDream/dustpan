//! 测试辅助：造旧文件、造项目结构。
//!
//! 关键点：`ScanConfig.now` 只影响「当前时间」，不影响文件的真实 mtime。
//! 想看「沉睡项目被预选」，必须**把文件的 mtime 也推回过去**，
//! 否则 `now - mtime` 会是负数或接近 0，永远判成「刚写过」。

#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use agentsweep_scan::ScanConfig;

/// 造一个干净的测试目录（在 target/test-scratch 下，跟着构建产物走）。
pub fn scratch(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-scratch");
    std::fs::create_dir_all(&base).expect("scratch 根必须可建");
    let base = std::fs::canonicalize(&base).expect("scratch 根必须能解出真实路径");
    let p = base.join(format!("{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).expect("测试目录必须可建");
    p
}

/// 写一个文件。
pub fn write(path: &Path, bytes: usize) {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).expect("父目录必须可建");
    }
    let mut f = std::fs::File::create(path).expect("文件必须可建");
    f.write_all(&vec![b'x'; bytes]).expect("写入必须成功");
}

/// 把路径（含子孙）的 mtime 推到 `days` 天前。
pub fn age_path(path: &Path, days: f64) {
    let target = SystemTime::now()
        - Duration::from_secs_f64(days.max(0.0) * 86400.0);
    set_mtime_recursive(path, target);
}

fn set_mtime_recursive(path: &Path, target: SystemTime) {
    if path.is_dir() {
        // 先深入，再改自己：改目录 mtime 后如果又写子文件，自己会被刷新
        if let Ok(rd) = std::fs::read_dir(path) {
            for e in rd.filter_map(Result::ok) {
                set_mtime_recursive(&e.path(), target);
            }
        }
    }
    let f = match std::fs::OpenOptions::new().write(true).open(path) {
        Ok(f) => f,
        Err(_) => match std::fs::File::open(path) {
            Ok(f) => f,
            Err(_) => return,
        },
    };
    let times = std::fs::FileTimes::new().set_modified(target);
    let _ = f.set_times(times);
}

/// 造一个扫描配置，门槛压到能跑测试。
pub fn cfg(root: &Path) -> ScanConfig {
    let mut c = ScanConfig::new(vec![root.to_string_lossy().to_string()]);
    c.shared_min_bytes = 0;
    c.min_project_reclaim = 0;
    c.combo_min_gain = 0;
    c
}

/// 天前的时间戳。
pub fn days_ago(days: f64) -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
        - days * 86400.0
}
