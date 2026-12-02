//! 孤儿虚拟环境扫描与跨物品组合共享记账。
//!
//! 解决硬链接场景下的两个关键问题：
//! 1. **孤儿 venv 发现**：项目已删除但残留的 `pyvenv.cfg` 环境不会被 `scan_projects`
//!    扫到，必须单独发现，才能让 `uv cache` 看到共享硬链接的另一端。
//! 2. **跨 Thing 共享记账与组合项生成**：对所有大产物、全局缓存（`uv cache` / `pnpm store`）
//!    与 venv 统一按 `item.id` 登记到 `SharedLedger`，先修正每项单删 `estimate`，
//!    再对净增益超过 `cfg.combo_min_gain`（默认 1 GB）的共享连通分量生成 `Action::Compound`。

use std::collections::{HashMap, HashSet};

use agentsweep_core::{Action, Confidence, ReclaimItem, Thing, ThingKind, Tier, human};
use agentsweep_fs::{self as wfs, WalkOptions};
use agentsweep_index::SharedLedger;

use crate::rules::{detect_project, rules_by_dir};
use crate::{MIN_LIST_BYTES, ScanConfig, basename, join};

/// 孤儿 venv 扫描最大目录深度。
const VENV_SCAN_DEPTH: usize = 4;
/// 孤儿 venv 默认最小列出体积（20 MB）。
pub const MIN_ORPHAN_VENV_BYTES: u64 = 20_000_000;

/// 判断路径是否为 Python 虚拟环境目录（含 `pyvenv.cfg`）。
#[must_use]
pub fn is_venv_dir(path: &str) -> bool {
    wfs::is_file(&join(path, "pyvenv.cfg"))
}

/// 从 `pyvenv.cfg` 内容推断虚拟环境的重建命令。
#[must_use]
pub fn venv_restore_hint(path: &str) -> String {
    let cfg_path = join(path, "pyvenv.cfg");
    if let Ok(text) = std::fs::read_to_string(wfs::long_path(&cfg_path)) {
        let lower = text.to_lowercase();
        if lower.contains("uv =") || lower.contains("uv=") {
            return "uv sync".to_string();
        }
        if lower.contains("poetry") {
            return "poetry install".to_string();
        }
    }
    "pip install -r requirements.txt".to_string()
}

/// 扫描根下的孤儿虚拟环境（含 `pyvenv.cfg` 且无项目标记，且 ≥ `cfg.min_orphan_venv_bytes`）。
#[must_use]
pub fn scan_orphan_venvs(cfg: &ScanConfig) -> Vec<Thing> {
    let mut found = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let by_dir = rules_by_dir();

    for root in &cfg.roots {
        if !wfs::is_dir(root) {
            continue;
        }
        let root_real = wfs::real_path(root);
        let mut stack: Vec<(String, usize)> = vec![(root_real, 0)];

        while let Some((cur, depth)) = stack.pop() {
            if depth > VENV_SCAN_DEPTH {
                continue;
            }
            if !seen.insert(cur.to_lowercase()) {
                continue;
            }

            let children = wfs::dir_children(&cur);
            let markers = detect_project(&children);
            let has_pyvenv = children
                .iter()
                .any(|c| c.eq_ignore_ascii_case("pyvenv.cfg"));

            if has_pyvenv {
                if !markers.is_empty() {
                    continue;
                }
                if let Some(thing) = build_orphan_venv_thing(&cur, cfg) {
                    found.push(thing);
                }
                continue;
            }

            // 已有项目标记的目录交给 scan_projects 处理
            if !markers.is_empty() {
                continue;
            }

            for name in children {
                let lower = name.to_lowercase();
                if name.starts_with('.') && lower != ".venv" {
                    continue;
                }
                if lower != ".venv" && lower != "venv" && by_dir.contains_key(name.as_str()) {
                    continue;
                }
                let child = join(&cur, &name);
                if wfs::is_reparse_point(&child) || !wfs::is_dir(&child) {
                    continue;
                }
                stack.push((wfs::real_path(&child), depth + 1));
            }
        }
    }

    found.sort_by_key(|t| std::cmp::Reverse(t.bytes));
    found
}

fn build_orphan_venv_thing(path: &str, cfg: &ScanConfig) -> Option<Thing> {
    let opts = WalkOptions {
        stop_names: HashSet::new(),
        budget: cfg.budget,
        with_alloc: true,
        ..Default::default()
    };
    let (res, _) = wfs::walk_tree(path, &opts);
    if res.bytes < cfg.min_orphan_venv_bytes {
        return None;
    }

    let restore = venv_restore_hint(path);
    let label = basename(path);
    let id = format!("venv:{path}");
    let item = ReclaimItem {
        id: id.clone(),
        label: label.clone(),
        tier: Tier::Yours,
        bytes: res.bytes,
        estimate: res.bytes,
        estimate_is_lower_bound: false,
        path: Some(path.to_string()),
        action: Action::Delete {
            paths: vec![path.to_string()],
        },
        restore: Some(restore),
        reason: "没有上级项目标记的孤立虚拟环境（含 pyvenv.cfg）；项目可能已移除，环境仍残留"
            .to_string(),
        preselected: false,
        confidence: Confidence::Medium,
        rule_id: "orphan-venv".to_string(),
        warnings: vec!["环境里可能有手工装过、锁文件里没有的包，删之前先确认".to_string()],
        covers: Vec::new(),
    };

    let age_days = res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0));
    Some(Thing {
        id,
        kind: ThingKind::Project,
        title: label,
        path: path.to_string(),
        bytes: res.bytes,
        last_active: None,
        activity_source: "文件改动".to_string(),
        age_days,
        detail: Some("孤立虚拟环境".to_string()),
        markers: vec!["orphan-venv".to_string()],
        items: vec![item],
    })
}

/// 提取路径所在卷标识（如 `c:`、`d:`）。NTFS 硬链接无法跨卷，用于前置剪枝。
fn volume_key(path: &str) -> String {
    let s = wfs::short_path(path);
    let b = s.as_bytes();
    if b.len() >= 2 && b[1] == b':' {
        format!("{}:", (b[0] as char).to_ascii_lowercase())
    } else {
        String::new()
    }
}

/// 只有可能通过硬链接与其它目录共享字节的全局缓存才参与 inode 枚举。
fn is_hardlink_cache(item: &ReclaimItem) -> bool {
    matches!(item.rule_id.as_str(), "uv-cache" | "pnpm-store")
}

/// 跨 Thing 统一执行硬链接共享记账：
/// 1. 仅对同卷（同盘符）内可能共享硬链接的候选枚举 inode（NTFS 硬链接不能跨卷）；
/// 2. 修正每个共享项的单删 `estimate`（只计 `own`，`trapped` 记入告警）；
/// 3. 对净增益超过 `cfg.combo_min_gain` 的连通分量生成 `Action::Compound` 组合项。
pub fn refine_shared_things(things: &mut [Thing], cfg: &ScanConfig) {
    // 按卷分组收集候选，防止跨卷白白枚举几十万个全局缓存文件句柄
    struct Candidate {
        ti: usize,
        ii: usize,
        id: String,
        path: String,
        is_cache: bool,
    }
    let mut by_vol: HashMap<String, Vec<Candidate>> = HashMap::new();

    for (ti, thing) in things.iter().enumerate() {
        let is_cache = thing.kind == ThingKind::DevCache;
        for (ii, item) in thing.items.iter().enumerate() {
            if item.tier == Tier::Guide || matches!(item.action, Action::Compound { .. }) {
                continue;
            }
            if is_cache && !is_hardlink_cache(item) {
                continue;
            }
            let Some(path) = item.path.as_deref() else {
                continue;
            };
            if !wfs::is_dir(path) {
                continue;
            }
            let is_venv = is_venv_dir(path);
            if item.tier != Tier::Regenerable && !is_venv {
                continue;
            }
            if item.bytes >= cfg.shared_min_bytes || is_venv {
                by_vol
                    .entry(volume_key(path))
                    .or_default()
                    .push(Candidate {
                        ti,
                        ii,
                        id: item.id.clone(),
                        path: path.to_string(),
                        is_cache,
                    });
            }
        }
    }

    // 只保留「同卷 ≥ 2 项且至少包含 1 个非全局缓存项」的候选
    // （不同工具的全局缓存彼此不会共享硬链接）
    let mut targets: Vec<Candidate> = Vec::new();
    for (_, group) in by_vol {
        let has_non_cache = group.iter().any(|c| !c.is_cache);
        if group.len() >= 2 && has_non_cache {
            targets.extend(group);
        }
    }

    if targets.len() < 2 {
        return;
    }

    let mut ledger = SharedLedger::new();
    let mut registered_ids: HashMap<String, (usize, usize)> = HashMap::new();

    for c in &targets {
        let opts = WalkOptions {
            stop_names: HashSet::new(),
            collect_files: true,
            budget: cfg.budget,
            with_alloc: true,
            ..Default::default()
        };
        let (res, files) = wfs::walk_tree(&c.path, &opts);
        if res.truncated {
            continue;
        }
        ledger.register(&c.id, &files);
        registered_ids.insert(c.id.clone(), (c.ti, c.ii));
    }

    if registered_ids.len() < 2 {
        return;
    }

    // 第一步：逐项修正单删预估（只保留 own，trapped 提示给用户）
    let warn_threshold = cfg.combo_min_gain.min(10_000_000);
    for (id, (ti, ii)) in &registered_ids {
        if !ledger.has_sharing(id) {
            continue;
        }
        let freed = ledger.freed_single(id);
        if freed.trapped == 0 {
            continue;
        }
        let item = &mut things[*ti].items[*ii];
        item.estimate = freed.own;
        item.estimate_is_lower_bound = true;
        if freed.trapped >= warn_threshold {
            item.warnings.push(format!(
                "另有 {} 是硬链接，和别处共享，单删这一项腾不出来",
                human(freed.trapped)
            ));
        }
        if item.preselected && item.estimate < MIN_LIST_BYTES {
            item.preselected = false;
        }
    }

    // 第二步：为净增益超过门槛的共享连通分量生成组合项
    struct PendingCombo {
        host_ti: usize,
        combo: ReclaimItem,
        member_coords: Vec<(usize, usize)>,
        combo_label: String,
    }
    let mut pending_combos: Vec<PendingCombo> = Vec::new();
    let mut used_combo_ids: HashSet<String> = HashSet::new();

    for group in ledger.shared_groups() {
        let mut members: Vec<(usize, usize, String)> = group
            .into_iter()
            .filter_map(|id| registered_ids.get(&id).map(|&(ti, ii)| (ti, ii, id)))
            .collect();
        if members.len() < 2 {
            continue;
        }

        let id_set: HashSet<&str> = members.iter().map(|(_, _, id)| id.as_str()).collect();
        let together = ledger.freed(&id_set);
        let apart: u64 = members
            .iter()
            .map(|(_, _, id)| ledger.freed_single(id).total())
            .sum();

        let gain = together.total().saturating_sub(apart);
        if gain <= cfg.combo_min_gain {
            continue;
        }

        // 优先把全局缓存（如 uv cache / pnpm store）排在首位作为宿主，再按单删体积降序
        members.sort_by(|a, b| {
            let a_cache = things[a.0].kind == ThingKind::DevCache;
            let b_cache = things[b.0].kind == ThingKind::DevCache;
            b_cache
                .cmp(&a_cache)
                .then_with(|| {
                    things[b.0].items[b.1]
                        .bytes
                        .cmp(&things[a.0].items[a.1].bytes)
                })
                .then_with(|| a.2.cmp(&b.2))
        });

        let (host_ti, host_ii, ref host_id) = members[0];
        let host_item = &things[host_ti].items[host_ii];

        let mut sorted_ids: Vec<String> = members.iter().map(|(_, _, id)| id.clone()).collect();
        sorted_ids.sort();

        let mut combo_id = format!("combo:{host_id}");
        if !used_combo_ids.insert(combo_id.clone()) {
            combo_id = format!("combo:{}", sorted_ids.join("|"));
            used_combo_ids.insert(combo_id.clone());
        }

        let combo_label = if things[host_ti].kind == ThingKind::DevCache {
            format!("一起删：{}（{} 项）", host_item.label, members.len())
        } else {
            let names: Vec<&str> = members
                .iter()
                .take(3)
                .map(|(ti, ii, _)| things[*ti].items[*ii].label.as_str())
                .collect();
            let suffix = if members.len() > 3 {
                format!(" 等 {} 项", members.len())
            } else {
                String::new()
            };
            format!("一起删：{}{suffix}", names.join("、"))
        };

        let total_bytes: u64 = members
            .iter()
            .map(|(ti, ii, _)| things[*ti].items[*ii].bytes)
            .sum();

        let mut warnings = vec![format!(
            "组合共 {}，其中硬链接共享释放 {}（比分开删多腾出 {}）",
            human(together.total()),
            human(together.shared),
            human(gain)
        )];
        if together.trapped > 0 {
            warnings.push(format!(
                "仍有 {} 被组外活跃项引用，删完也腾不出来",
                human(together.trapped)
            ));
        }
        warnings.push("执行时会展开成组内各项动作；任一成员预检不过，整组自动跳过".to_string());

        let combo = ReclaimItem {
            id: combo_id,
            label: combo_label.clone(),
            tier: Tier::Regenerable,
            bytes: total_bytes,
            estimate: together.total(),
            estimate_is_lower_bound: together.trapped > 0,
            path: host_item.path.clone(),
            action: Action::Compound {
                members: sorted_ids.clone(),
            },
            restore: host_item.restore.clone(),
            reason: format!(
                "这 {} 项互相持有同一批硬链接，只有一起删才能释放共享字节（分开删仅腾出 {}）",
                members.len(),
                human(apart)
            ),
            preselected: true,
            confidence: Confidence::High,
            rule_id: "combo-shared".to_string(),
            warnings,
            covers: sorted_ids,
        };

        let member_coords: Vec<(usize, usize)> = members.iter().map(|(ti, ii, _)| (*ti, *ii)).collect();
        pending_combos.push(PendingCombo {
            host_ti,
            combo,
            member_coords,
            combo_label,
        });
    }

    // 统一落盘：取消成员预选并追加组合项到宿主 Thing
    for PendingCombo {
        host_ti,
        combo,
        member_coords,
        combo_label,
    } in pending_combos
    {
        for (ti, ii) in member_coords {
            let member = &mut things[ti].items[ii];
            member.preselected = false;
            member
                .warnings
                .push(format!("已并入「{combo_label}」，不要单独勾选"));
        }
        things[host_ti].items.push(combo);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn scratch(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-scratch")
            .join(format!("combo-{tag}-{}-{n}", std::process::id()));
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

    #[test]
    fn orphan_venv_detected_and_restore_hint_inferred() {
        let dir = scratch("orphan");
        let uv_venv = dir.join("orphan-uv");
        write_bytes(&uv_venv.join("pyvenv.cfg"), b"home = C:\\Python\nuv = 0.12.15\n");
        write_bytes(&uv_venv.join("Lib\\pkg.bin"), &vec![1u8; 64_000]);

        let poetry_venv = dir.join("orphan-poetry");
        write_bytes(
            &poetry_venv.join("pyvenv.cfg"),
            b"home = C:\\Python\nprompt = poetry-env\n",
        );
        write_bytes(&poetry_venv.join("Lib\\pkg.bin"), &vec![2u8; 64_000]);

        // 带项目标记的目录不应被算成孤儿 venv
        let proj = dir.join("real-project");
        write_bytes(&proj.join("pyproject.toml"), b"[project]\nname='x'\n");
        write_bytes(&proj.join(".venv\\pyvenv.cfg"), b"uv = 0.12\n");
        write_bytes(&proj.join(".venv\\Lib\\pkg.bin"), &vec![3u8; 64_000]);

        let mut cfg = ScanConfig::new(vec![dir.to_string_lossy().to_string()]);
        cfg.min_orphan_venv_bytes = 10_000;

        let found = scan_orphan_venvs(&cfg);
        assert_eq!(found.len(), 2, "只应发现 2 个孤儿 venv，跳过真实项目");

        let uv_thing = found.iter().find(|t| t.title == "orphan-uv").unwrap();
        assert_eq!(uv_thing.items[0].tier, Tier::Yours);
        assert!(!uv_thing.items[0].preselected);
        assert_eq!(uv_thing.items[0].restore.as_deref(), Some("uv sync"));

        let poetry_thing = found.iter().find(|t| t.title == "orphan-poetry").unwrap();
        assert_eq!(
            poetry_thing.items[0].restore.as_deref(),
            Some("poetry install")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_hardlinks_generate_combo_above_threshold_and_skip_below() {
        let dir = scratch("hardlink");
        let cache_dir = dir.join("uv-cache");
        let venv_dir = dir.join("orphan-venv");
        std::fs::create_dir_all(&cache_dir).unwrap();
        std::fs::create_dir_all(&venv_dir).unwrap();

        // 写 1 个 cache 独有文件 + 2 个与 venv 共享的硬链接文件（共 200 KB 共享）
        write_bytes(&cache_dir.join("own.whl"), &vec![1u8; 40_000]);
        let shared1 = cache_dir.join("shared1.pyd");
        let shared2 = cache_dir.join("shared2.pyd");
        write_bytes(&shared1, &vec![2u8; 100_000]);
        write_bytes(&shared2, &vec![3u8; 100_000]);

        write_bytes(&venv_dir.join("pyvenv.cfg"), b"uv = 0.12.15\n");
        std::fs::hard_link(&shared1, venv_dir.join("shared1.pyd")).unwrap();
        std::fs::hard_link(&shared2, venv_dir.join("shared2.pyd")).unwrap();

        let make_things = || {
            let cache_path = wfs::real_path(&cache_dir.to_string_lossy());
            let venv_path = wfs::real_path(&venv_dir.to_string_lossy());
            let cache_thing = Thing {
                id: "cache:uv-cache".to_string(),
                kind: ThingKind::DevCache,
                title: "uv cache".to_string(),
                path: cache_path.clone(),
                bytes: 240_000,
                last_active: None,
                activity_source: "mtime".to_string(),
                age_days: Some(40.0),
                detail: None,
                markers: vec![],
                items: vec![ReclaimItem {
                    id: "cache:uv-cache".to_string(),
                    label: "uv cache".to_string(),
                    tier: Tier::Regenerable,
                    bytes: 240_000,
                    estimate: 240_000,
                    estimate_is_lower_bound: false,
                    path: Some(cache_path.clone()),
                    action: Action::Delete {
                        paths: vec![cache_path],
                    },
                    restore: Some("uv sync".to_string()),
                    reason: "uv 缓存".to_string(),
                    preselected: true,
                    confidence: Confidence::High,
                    rule_id: "uv-cache".to_string(),
                    warnings: vec![],
                    covers: vec![],
                }],
            };
            let venv_thing = Thing {
                id: format!("venv:{venv_path}"),
                kind: ThingKind::Project,
                title: "orphan-venv".to_string(),
                path: venv_path.clone(),
                bytes: 200_000,
                last_active: None,
                activity_source: "mtime".to_string(),
                age_days: Some(40.0),
                detail: None,
                markers: vec!["orphan-venv".to_string()],
                items: vec![ReclaimItem {
                    id: format!("venv:{venv_path}"),
                    label: "orphan-venv".to_string(),
                    tier: Tier::Yours,
                    bytes: 200_000,
                    estimate: 200_000,
                    estimate_is_lower_bound: false,
                    path: Some(venv_path.clone()),
                    action: Action::Delete {
                        paths: vec![venv_path],
                    },
                    restore: Some("uv sync".to_string()),
                    reason: "孤立 venv".to_string(),
                    preselected: false,
                    confidence: Confidence::Medium,
                    rule_id: "orphan-venv".to_string(),
                    warnings: vec![],
                    covers: vec![],
                }],
            };
            vec![cache_thing, venv_thing]
        };

        // 1. 门槛设 50 KB（共享 200 KB > 50 KB）：应当生成组合项
        let mut cfg = ScanConfig::new(vec![]);
        cfg.shared_min_bytes = 10_000;
        cfg.combo_min_gain = 50_000;
        let mut things = make_things();
        refine_shared_things(&mut things, &cfg);

        let cache_items = &things[0].items;
        assert_eq!(cache_items.len(), 2, "宿主应多出 1 条组合项");
        let single = &cache_items[0];
        let combo = &cache_items[1];
        assert!(!single.preselected, "成员应取消预选");
        assert!(single.estimate_is_lower_bound);
        assert!(combo.preselected, "组合项应预选");
        assert!(combo.label.starts_with("一起删：uv cache（2 项）"));
        assert!(
            combo.estimate > single.estimate,
            "组合 estimate({}) 必须大于单删 estimate({})",
            combo.estimate,
            single.estimate
        );
        assert_eq!(combo.covers.len(), 2);
        assert!(matches!(combo.action, Action::Compound { ref members } if members.len() == 2));
        let combo_est = combo.estimate;

        // Report::totals() 不应把被覆盖成员的 estimate 算两遍
        let mut report = agentsweep_core::Report::new(vec![], "@0".into());
        report.things = things;
        let totals = report.totals();
        assert_eq!(totals.reclaimable, combo_est);

        // 2. 门槛设 1 GB（共享 200 KB < 1 GB）：只修单删 estimate，不生成组合项
        cfg.combo_min_gain = 1_000_000_000;
        let mut things_hi = make_things();
        refine_shared_things(&mut things_hi, &cfg);
        assert_eq!(things_hi[0].items.len(), 1, "未达门槛不应生成组合项");
        assert!(things_hi[0].items[0].estimate < 200_000, "单删仍应扣掉共享部分");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
