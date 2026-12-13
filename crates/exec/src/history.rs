//! 本地空间趋势快照与暴涨 Diff 追踪。
//!
//! 每次扫描仅写入一条轻量 JSON 摘要（不含敏感子文件名，仅保留统计总量与 Top 40 项体积），
//! 自动与上一次扫描对比，快速揪出「近期暴涨」的空间大户。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use agentsweep_core::{Report, ThingKind, Tier};
use serde::{Deserialize, Serialize};

use crate::journal;

/// 保留最近 N 次快照，避免历史文件膨胀。
const MAX_SNAPSHOTS: usize = 30;
/// 仅把净增长达到此门槛（20 MB）的条目列入暴涨提醒。
pub const MIN_RISER_DELTA_BYTES: i64 = 20_000_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapItem {
    pub id: String,
    pub title: String,
    pub kind: ThingKind,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanSnapshot {
    pub ts: f64,
    pub total_reclaimable: u64,
    pub total_guide_bytes: u64,
    pub items: Vec<SnapItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RiserItem {
    pub id: String,
    pub title: String,
    pub kind: ThingKind,
    pub prev_bytes: u64,
    pub curr_bytes: u64,
    pub delta_bytes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotPoint {
    pub ts: f64,
    pub total_reclaimable: u64,
    pub total_guide_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScanDiff {
    pub prev_ts: Option<f64>,
    pub delta_reclaimable: i64,
    pub delta_guide: i64,
    pub top_risers: Vec<RiserItem>,
}

#[must_use]
pub fn snapshots_path() -> PathBuf {
    journal::state_dir().join("snapshots.jsonl")
}

/// 从 Report 提取脱敏轻量快照。
#[must_use]
pub fn snapshot_from_report(report: &Report, now_ts: f64) -> ScanSnapshot {
    let totals = report.totals();
    let mut total_guide_bytes = 0u64;
    let mut items: Vec<SnapItem> = Vec::with_capacity(report.things.len());

    for t in &report.things {
        let rec = t.reclaimable();
        let guide: u64 = t
            .items
            .iter()
            .filter(|i| i.tier == Tier::Guide)
            .map(|i| i.bytes)
            .sum();
        total_guide_bytes = total_guide_bytes.saturating_add(guide);
        let tracked = if rec > 0 { rec } else { guide };
        if tracked > 0 {
            items.push(SnapItem {
                id: t.id.clone(),
                title: t.title.clone(),
                kind: t.kind,
                bytes: tracked,
            });
        }
    }

    items.sort_by_key(|it| std::cmp::Reverse(it.bytes));
    items.truncate(40);

    ScanSnapshot {
        ts: now_ts,
        total_reclaimable: totals.reclaimable,
        total_guide_bytes,
        items,
    }
}

/// 计算当前快照与上一次快照之间的变化。
#[must_use]
pub fn compute_diff(prev: Option<&ScanSnapshot>, curr: &ScanSnapshot, min_delta: i64) -> ScanDiff {
    let Some(prev) = prev else {
        return ScanDiff::default();
    };

    let delta_reclaimable =
        curr.total_reclaimable as i64 - prev.total_reclaimable as i64;
    let delta_guide =
        curr.total_guide_bytes as i64 - prev.total_guide_bytes as i64;

    let prev_map: HashMap<&str, u64> = prev
        .items
        .iter()
        .map(|it| (it.id.as_str(), it.bytes))
        .collect();

    let mut risers = Vec::new();
    for it in &curr.items {
        let old = prev_map.get(it.id.as_str()).copied().unwrap_or(0);
        let delta = it.bytes as i64 - old as i64;
        if delta >= min_delta {
            risers.push(RiserItem {
                id: it.id.clone(),
                title: it.title.clone(),
                kind: it.kind,
                prev_bytes: old,
                curr_bytes: it.bytes,
                delta_bytes: delta,
            });
        }
    }
    risers.sort_by_key(|r| std::cmp::Reverse(r.delta_bytes));
    risers.truncate(5);

    ScanDiff {
        prev_ts: Some(prev.ts),
        delta_reclaimable,
        delta_guide,
        top_risers: risers,
    }
}

fn read_snapshots_at(path: &Path) -> Vec<ScanSnapshot> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| serde_json::from_str::<ScanSnapshot>(line).ok())
        .collect()
}

fn write_snapshots_at(path: &Path, snaps: &[ScanSnapshot]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut out = String::new();
    for s in snaps {
        if let Ok(line) = serde_json::to_string(s) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    let _ = std::fs::write(path, out);
}

/// 读取最近 N 次扫描的轻量趋势点（供总览微型折线图展示）。
#[must_use]
pub fn read_recent_points(limit: usize) -> Vec<SnapshotPoint> {
    let history = read_snapshots_at(&snapshots_path());
    let start = history.len().saturating_sub(limit);
    history[start..]
        .iter()
        .map(|s| SnapshotPoint {
            ts: s.ts,
            total_reclaimable: s.total_reclaimable,
            total_guide_bytes: s.total_guide_bytes,
        })
        .collect()
}

/// 记录本次扫描快照并返回与上一次扫描的趋势 Diff。
#[must_use]
pub fn record_and_diff(report: &Report) -> ScanDiff {
    record_and_diff_at(&snapshots_path(), report, agentsweep_fs::now(), MIN_RISER_DELTA_BYTES)
}

/// 可指定快照文件路径与阈值的内部入口（便于测试）。
#[must_use]
pub fn record_and_diff_at(
    path: &Path,
    report: &Report,
    now_ts: f64,
    min_delta: i64,
) -> ScanDiff {
    let mut history = read_snapshots_at(path);
    let prev = history.last().cloned();
    let curr = snapshot_from_report(report, now_ts);
    let diff = compute_diff(prev.as_ref(), &curr, min_delta);

    history.push(curr);
    if history.len() > MAX_SNAPSHOTS {
        let keep_from = history.len() - MAX_SNAPSHOTS;
        history.drain(0..keep_from);
    }
    write_snapshots_at(path, &history);
    diff
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentsweep_core::{Action, Confidence, ReclaimItem, Thing};

    fn make_report(cache_bytes: u64, vhdx_bytes: u64) -> Report {
        let mut r = Report::new(vec!["D:\\proj".into()], "@0".into());
        r.things.push(Thing {
            id: "cache:pnpm".into(),
            kind: ThingKind::DevCache,
            title: "pnpm store".into(),
            path: "C:\\pnpm".into(),
            bytes: cache_bytes,
            last_active: None,
            activity_source: "test".into(),
            age_days: Some(2.0),
            detail: None,
            markers: vec![],
            items: vec![ReclaimItem {
                id: "cache:pnpm:item".into(),
                label: "pnpm".into(),
                tier: Tier::Regenerable,
                bytes: cache_bytes,
                estimate: cache_bytes,
                estimate_is_lower_bound: false,
                path: Some("C:\\pnpm".into()),
                action: Action::Delete {
                    paths: vec!["C:\\pnpm".into()],
                },
                restore: None,
                reason: "test".into(),
                preselected: false,
                confidence: Confidence::High,
                rule_id: "pnpm".into(),
                warnings: vec![],
                covers: vec![],
            }],
        });
        r.things.push(Thing {
            id: "vhdx:docker".into(),
            kind: ThingKind::VirtualDisk,
            title: "Docker 虚拟磁盘".into(),
            path: "C:\\docker".into(),
            bytes: vhdx_bytes,
            last_active: None,
            activity_source: "test".into(),
            age_days: Some(1.0),
            detail: None,
            markers: vec![],
            items: vec![ReclaimItem {
                id: "vhdx:docker:item".into(),
                label: "docker_data.vhdx".into(),
                tier: Tier::Guide,
                bytes: vhdx_bytes,
                estimate: 0,
                estimate_is_lower_bound: false,
                path: Some("C:\\docker\\docker_data.vhdx".into()),
                action: Action::Guide,
                restore: None,
                reason: "test".into(),
                preselected: false,
                confidence: Confidence::High,
                rule_id: "vhdx-docker".into(),
                warnings: vec![],
                covers: vec![],
            }],
        });
        r
    }

    #[test]
    fn diff_detects_growth_and_caps_history() {
        let tmp = std::env::temp_dir().join(format!(
            "dustpan_hist_test_{}.jsonl",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&tmp);

        let r1 = make_report(100_000_000, 1_000_000_000);
        let d1 = record_and_diff_at(&tmp, &r1, 1000.0, 10_000_000);
        assert!(d1.prev_ts.is_none());
        assert!(d1.top_risers.is_empty());

        let r2 = make_report(150_000_000, 1_500_000_000);
        let d2 = record_and_diff_at(&tmp, &r2, 2000.0, 10_000_000);
        assert_eq!(d2.prev_ts, Some(1000.0));
        assert_eq!(d2.delta_reclaimable, 50_000_000);
        assert_eq!(d2.delta_guide, 500_000_000);
        assert_eq!(d2.top_risers.len(), 2);
        assert_eq!(d2.top_risers[0].id, "vhdx:docker");
        assert_eq!(d2.top_risers[0].delta_bytes, 500_000_000);

        let _ = std::fs::remove_file(&tmp);
    }
}
