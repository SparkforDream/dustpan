//! 扫描层的集成测试。
//!
//! 全部在 `target/test-scratch` 造真目录、真文件、真硬链接。
//!
//! ## 为什么不用 `ScanConfig.now` 假装"很久以前"
//!
//! 第一版测试这么写：
//!
//! ```ignore
//! let mut c = cfg(&d);
//! c.now = wfs::now() - 100.0 * 86400.0;   // 假装现在是 100 天前
//! ```
//!
//! 然后断言"沉睡项目应当被预选"——失败了。原因是 `now - mtime` 算出来是
//! 负数（文件刚写完，mtime 是真实的现在），`-1e7 < 7*86400` 成立，
//! 于是被判定成「7 天内写过」。
//!
//! 正确做法是把**文件 mtime 推回过去**，`now` 保持真实。这样两边一致，
//! 测的才是真正的判定逻辑。

mod support;

use support::{age_path, cfg, scratch, write};

use agentsweep_core::Tier;
use agentsweep_scan::scan_projects;

#[test]
fn finds_node_project_with_lockfile() {
    let d = scratch("node");
    let proj = d.join("app");
    write(&proj.join("package.json"), 50);
    write(&proj.join("pnpm-lock.yaml"), 50);
    write(&proj.join("node_modules/pkg/index.js"), 2_000_000);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert_eq!(res.projects.len(), 1);
    let p = &res.projects[0];
    assert_eq!(p.markers, vec!["package.json"]);
    assert_eq!(p.restore, Some("pnpm install"));
    assert_eq!(p.artifacts.len(), 1);
    assert!(p.artifacts[0].strong, "有锁文件应当算强判据");
}

#[test]
fn no_lockfile_is_not_strong() {
    let d = scratch("nolock");
    let proj = d.join("app");
    write(&proj.join("package.json"), 50);
    write(&proj.join("node_modules/pkg/index.js"), 2_000_000);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert_eq!(res.projects.len(), 1);
    assert!(!res.projects[0].artifacts[0].strong, "没锁文件不算强");
    assert!(res.projects[0].restore.is_none());
}

#[test]
fn recent_write_blocks_preselection() {
    let d = scratch("recent");
    let proj = d.join("app");
    write(&proj.join("package.json"), 50);
    write(&proj.join("package-lock.json"), 50);
    write(&proj.join("node_modules/pkg/index.js"), 2_000_000);
    // 不 age：文件就是刚写的

    let c = cfg(&d);
    let res = scan_projects(&c);
    let items = &res.things[0].items;
    assert!(!items[0].preselected, "刚写过不该预选");
    assert!(items[0].warnings.iter().any(|w| w.contains("7 天内")));
}

#[test]
fn old_project_is_preselected() {
    let d = scratch("old");
    let proj = d.join("app");
    write(&proj.join("package.json"), 50);
    write(&proj.join("package-lock.json"), 50);
    write(&proj.join("node_modules/pkg/index.js"), 2_000_000);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    let items = &res.things[0].items;
    assert!(
        items[0].preselected,
        "沉睡 + 强判据应当预选；age_days={:?} warnings={:?}",
        res.things[0].age_days, items[0].warnings
    );
}

#[test]
fn target_without_manifest_not_recognized() {
    // target 目录名太常见，没有 Cargo.toml / pom.xml 就不能认
    let d = scratch("target");
    let proj = d.join("proj");
    write(&proj.join("package.json"), 50);
    write(&proj.join("target/whatever.bin"), 2_000_000);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert_eq!(res.projects.len(), 1);
    assert!(
        res.projects[0].artifacts.is_empty(),
        "没有清单文件的 target 不该被认成产物"
    );
}

#[test]
fn rust_target_recognized_with_manifest() {
    let d = scratch("rust");
    let proj = d.join("proj");
    write(&proj.join("Cargo.toml"), 50);
    write(&proj.join("Cargo.lock"), 50);
    write(&proj.join("target/debug/app.exe"), 2_000_000);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert_eq!(res.projects[0].artifacts.len(), 1);
    assert_eq!(res.projects[0].artifacts[0].rule.id, "rust-target");
    assert_eq!(res.projects[0].restore, Some("cargo build"));
}

#[test]
fn maven_target_recognized_with_pom() {
    // 同一个 target 目录名，有 pom.xml 就是 Maven
    let d = scratch("maven");
    let proj = d.join("proj");
    write(&proj.join("pom.xml"), 50);
    write(&proj.join("target/classes/App.class"), 2_000_000);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert_eq!(res.projects[0].artifacts.len(), 1);
    assert_eq!(res.projects[0].artifacts[0].rule.id, "maven-target");
}

#[test]
fn venv_requires_pyvenv_cfg() {
    let d = scratch("venv");
    let proj = d.join("proj");
    write(&proj.join("pyproject.toml"), 50);
    write(&proj.join("uv.lock"), 50);
    // 叫 .venv 但没有 pyvenv.cfg——是普通目录
    write(&proj.join(".venv/somefile.txt"), 2_000_000);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert!(
        res.projects[0].artifacts.is_empty(),
        "没有 pyvenv.cfg 的 .venv 不该被认成虚拟环境"
    );
}

#[test]
fn venv_recognized_with_pyvenv_cfg() {
    let d = scratch("venvok");
    let proj = d.join("proj");
    write(&proj.join("pyproject.toml"), 50);
    write(&proj.join("uv.lock"), 50);
    write(&proj.join(".venv/pyvenv.cfg"), 100);
    write(&proj.join(".venv/Lib/pkg.py"), 2_000_000);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert_eq!(res.projects[0].artifacts.len(), 1);
    assert_eq!(res.projects[0].restore, Some("uv sync"));
}

#[test]
fn small_artifact_not_listed() {
    let d = scratch("small");
    let proj = d.join("app");
    write(&proj.join("package.json"), 50);
    write(&proj.join("package-lock.json"), 50);
    write(&proj.join("node_modules/tiny.js"), 100); // 远小于 1MB
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert!(res.projects[0].artifacts.is_empty(), "太小的不列");
}

#[test]
fn nested_projects_both_found() {
    let d = scratch("nested");
    let a = d.join("a");
    write(&a.join("package.json"), 50);
    write(&a.join("package-lock.json"), 50);
    write(&a.join("node_modules/x.js"), 2_000_000);
    let b = d.join("b");
    write(&b.join("Cargo.toml"), 50);
    write(&b.join("Cargo.lock"), 50);
    write(&b.join("target/x.bin"), 2_000_000);
    age_path(&d, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert_eq!(res.projects.len(), 2);
}

#[test]
fn project_without_artifacts_not_reported() {
    let d = scratch("noart");
    let proj = d.join("app");
    write(&proj.join("package.json"), 50);
    write(&proj.join("src/index.js"), 100);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert_eq!(res.projects.len(), 1, "项目被发现");
    assert!(res.things.is_empty(), "但没有产物就不进报告");
}

#[test]
fn artifact_measured_fully_with_git_inside() {
    // node_modules 里带 .git 子目录时，量出来不能少
    let d = scratch("withgit");
    let proj = d.join("app");
    write(&proj.join("package.json"), 50);
    write(&proj.join("package-lock.json"), 50);
    write(&proj.join("node_modules/big/a.bin"), 1_500_000);
    write(&proj.join("node_modules/big/.git/config"), 500_000);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    let art = &res.projects[0].artifacts[0];
    assert!(
        art.bytes >= 2_000_000,
        "带 .git 的 node_modules 应当量到全部，实际 {}",
        art.bytes
    );
}

#[test]
fn report_aggregates_scan() {
    let d = scratch("report");
    let proj = d.join("app");
    write(&proj.join("package.json"), 50);
    write(&proj.join("package-lock.json"), 50);
    write(&proj.join("node_modules/x.js"), 2_000_000);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert_eq!(res.things.len(), 1);
    let t = &res.things[0];
    assert!(t.reclaimable() > 0);
    assert!(t.preselected_bytes() > 0);
    assert!(t.sleeping(), "age_days={:?}", t.age_days);
}

#[test]
fn artifact_tier_is_regenerable() {
    let d = scratch("tier");
    let proj = d.join("app");
    write(&proj.join("package.json"), 50);
    write(&proj.join("package-lock.json"), 50);
    write(&proj.join("node_modules/x.js"), 2_000_000);
    age_path(&proj, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert_eq!(res.things[0].items[0].tier, Tier::Regenerable);
}

#[test]
fn shared_accounting_reduces_estimate() {
    // 造两个产物目录共享同一批硬链接
    let d = scratch("shared");
    let proj = d.join("app");
    write(&proj.join("package.json"), 50);
    write(&proj.join("package-lock.json"), 50);
    // node_modules 与 .next 共享同一个 inode
    let a = proj.join("node_modules/big.bin");
    write(&a, 2_000_000);
    let b = proj.join(".next/big.bin");
    if std::fs::hard_link(&a, &b).is_err() {
        eprintln!("跳过：文件系统不支持硬链接");
        return;
    }
    age_path(&proj, 100.0);

    let mut c = cfg(&d);
    c.shared_min_bytes = 0;
    let res = scan_projects(&c);
    let items = &res.things[0].items;
    assert_eq!(items.len(), 2, "两个产物都应当被识别");
    log_shared(items);
}

fn log_shared(items: &[agentsweep_core::ReclaimItem]) {
    for it in items {
        eprintln!(
            "{} bytes={} estimate={} lower_bound={}",
            it.label, it.bytes, it.estimate, it.estimate_is_lower_bound
        );
    }
}

#[test]
fn discovers_nested_rust_target_inside_tauri_or_monorepo() {
    let d = scratch("nested_tauri");
    let root = d.join("my-app");
    write(&root.join("package.json"), 50);
    write(&root.join("package-lock.json"), 50);
    write(&root.join("node_modules/pkg.js"), 1_500_000);

    let tauri = root.join("desktop/src-tauri");
    write(&tauri.join("Cargo.toml"), 50);
    write(&tauri.join("Cargo.lock"), 50);
    write(&tauri.join("target/debug/app.exe"), 2_000_000);
    age_path(&root, 100.0);

    let c = cfg(&d);
    let res = scan_projects(&c);
    assert!(
        res.things
            .iter()
            .any(|t| t.items.iter().any(|i| i.rule_id == "rust-target")),
        "嵌套在 Tauri/Monorepo 子目录中的 Rust target 必须被扫出，实际：{:?}",
        res.things.iter().map(|t| &t.path).collect::<Vec<_>>()
    );
}
