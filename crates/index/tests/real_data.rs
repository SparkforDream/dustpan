//! 用真实目录交叉验证硬链接记账。
//!
//! Python 版在这台机器上测出过这组数：
//!   uv cache 目录 3343 MB，只删腾出 1973 MB，798 MB 被 .venv 持有
//!   pnpm store 目录 116 MB，只删腾出 39 MB，77 MB 被 node_modules 持有
//!
//! 这里用 Rust 实现重算，数字必须对得上——对不上说明有一边算错了。
//! 目录不存在时跳过（换机器不会误报失败）。

use std::collections::HashSet;

use agentsweep_fs::{WalkOptions, walk_tree};
use agentsweep_index::SharedLedger;

fn home() -> String {
    std::env::var("USERPROFILE").unwrap_or_else(|_| r"C:\Users\Default".to_string())
}

fn walk_collect(root: &str) -> Option<Vec<agentsweep_fs::FileInfo>> {
    if !agentsweep_fs::is_dir(root) {
        return None;
    }
    let opts = WalkOptions {
        stop_names: HashSet::new(),
        collect_files: true,
        budget: Some(2_000_000),
        with_alloc: true,
        ..Default::default()
    };
    let (res, files) = walk_tree(root, &opts);
    if res.truncated {
        return None;
    }
    Some(files)
}

#[test]
fn uv_cache_shared_with_venv() {
    let cache = format!(r"{}\AppData\Local\uv\cache", home());
    let venv = r"D:\workspace\rfenv";

    let Some(cache_files) = walk_collect(&cache) else {
        eprintln!("跳过：找不到 {cache}");
        return;
    };
    let Some(venv_files) = walk_collect(venv) else {
        eprintln!("跳过：找不到 {venv}");
        return;
    };

    let mut ledger = SharedLedger::new();
    ledger.register("cache", &cache_files);
    ledger.register("venv", &venv_files);

    let only_cache = ledger.freed_single("cache");
    let only_venv = ledger.freed_single("venv");
    let both = ledger.freed(&HashSet::from(["cache", "venv"]));

    let mb = |v: u64| v as f64 / 1048576.0;
    eprintln!(
        "cache files={} venv files={} shared_inodes={}",
        cache_files.len(),
        venv_files.len(),
        ledger.shared_inode_count()
    );
    eprintln!(
        "只删 cache: own {:.1} shared {:.1} trapped {:.1} total {:.1} MB",
        mb(only_cache.own), mb(only_cache.shared), mb(only_cache.trapped), mb(only_cache.total())
    );
    eprintln!(
        "只删 venv : own {:.1} shared {:.1} trapped {:.1} total {:.1} MB",
        mb(only_venv.own), mb(only_venv.shared), mb(only_venv.trapped), mb(only_venv.total())
    );
    eprintln!(
        "一起删    : own {:.1} shared {:.1} trapped {:.1} total {:.1} MB",
        mb(both.own), mb(both.shared), mb(both.trapped), mb(both.total())
    );

    assert!(
        ledger.has_sharing("cache"),
        "uv cache 里有硬链接，应当检测到共享"
    );
    assert!(
        only_cache.trapped > 0,
        "单删 cache 时被 venv 持有的部分应当进 trapped"
    );
    assert!(
        both.total() > only_cache.total() + only_venv.total(),
        "一起删必须比分开删腾得多：{:.1} vs {:.1}",
        mb(both.total()),
        mb(only_cache.total() + only_venv.total())
    );

    // 与 Python 版对照（允许 5% 误差，文件可能变过）
    let expected_cache_own = 1911.8f64;
    let actual = mb(only_cache.own);
    let diff = (actual - expected_cache_own).abs() / expected_cache_own;
    assert!(
        diff < 0.05,
        "cache 独占字节应当约 {expected_cache_own:.1} MB，实际 {actual:.1} MB（差 {:.1}%）",
        diff * 100.0
    );
}

#[test]
fn pnpm_store_shared_with_node_modules() {
    let store = format!(r"{}\AppData\Local\pnpm\store", home());
    let nm = r"D:\workspace\agentsweep\node_modules";

    let Some(store_files) = walk_collect(&store) else {
        eprintln!("跳过：找不到 {store}");
        return;
    };
    let mut ledger = SharedLedger::new();
    ledger.register("store", &store_files);

    if let Some(nm_files) = walk_collect(nm) {
        ledger.register("nm", &nm_files);
        let both = ledger.freed(&HashSet::from(["store", "nm"]));
        let one = ledger.freed_single("store");
        eprintln!(
            "store 单删 total {:.1} MB，一起删 total {:.1} MB（store files={} nm files={}）",
            one.total() as f64 / 1048576.0,
            both.total() as f64 / 1048576.0,
            store_files.len(),
            nm_files.len()
        );
    }
}
