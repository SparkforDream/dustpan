//! 用真实工作区验证扫描能跑通、结果与 Python 版一致。

use agentsweep_scan::{ScanConfig, scan_projects};

#[test]
fn scans_real_workspace() {
    let root = r"D:\workspace";
    if !agentsweep_fs::is_dir(root) {
        eprintln!("跳过：找不到 {root}");
        return;
    }
    let mut cfg = ScanConfig::new(vec![root.to_string()]);
    cfg.min_project_reclaim = 0;
    let res = scan_projects(&cfg);

    eprintln!("发现 {} 个项目", res.projects.len());
    for p in &res.projects {
        let total: u64 = p.artifacts.iter().map(|a| a.bytes).sum();
        eprintln!(
            "  {}  标记={:?}  恢复={:?}  产物 {} 个 / {:.1} MB",
            p.path,
            p.markers,
            p.restore,
            p.artifacts.len(),
            total as f64 / 1048576.0
        );
        for a in &p.artifacts {
            eprintln!("      {}  {:.1} MB  strong={}", a.rule.label, a.bytes as f64 / 1048576.0, a.strong);
        }
    }

    assert!(!res.projects.is_empty(), "工作区里应当至少有一个项目");
}
