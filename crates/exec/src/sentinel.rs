//! 可选无感磁盘水位哨兵与每周只读定时体检（v0.8）。
//!
//! ## 核心克制原则
//!
//! 1. **默认关闭，绝不绑架后台**：不安装常驻守护进程，仅在用户显式启用后注册
//!    Windows Task Scheduler 每周只读计划任务 `DustpanWeeklySentinel`。
//! 2. **纯只读体检，绝不自动删除**：仅检查卷可用空间并与上次快照比对周增长量，
//!    超阈值时通过无黑框 PowerShell 发送一条克制的 Windows 原生 Toast 通知。

use std::collections::HashMap;
use std::path::PathBuf;

use agentsweep_fs as wfs;
use serde::{Deserialize, Serialize};

pub const SENTINEL_TASK_NAME: &str = "DustpanWeeklySentinel";
pub const DEFAULT_MIN_FREE_GB: f64 = 15.0;
pub const DEFAULT_WEEKLY_GROWTH_GB: f64 = 10.0;

/// 持久化在 `%LOCALAPPDATA%\Dustpan\sentinel.json` 的哨兵配置与上次只读快照。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentinelConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_min_free_gb")]
    pub min_free_gb: f64,
    #[serde(default = "default_weekly_growth_gb")]
    pub weekly_growth_gb: f64,
    #[serde(default)]
    pub watched_drives: Vec<String>,
}

fn default_min_free_gb() -> f64 {
    DEFAULT_MIN_FREE_GB
}

fn default_weekly_growth_gb() -> f64 {
    DEFAULT_WEEKLY_GROWTH_GB
}

impl Default for SentinelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            min_free_gb: DEFAULT_MIN_FREE_GB,
            weekly_growth_gb: DEFAULT_WEEKLY_GROWTH_GB,
            watched_drives: Vec::new(),
        }
    }
}

/// 单卷只读快照。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveSnapshot {
    pub drive: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
    pub used_pct: f64,
}

/// 持久化状态文件结构。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SentinelState {
    pub config: SentinelConfig,
    #[serde(default)]
    pub last_check_ts: Option<f64>,
    #[serde(default)]
    pub last_snapshots: Vec<DriveSnapshot>,
    #[serde(default)]
    pub last_alerts: Vec<SentinelAlert>,
}

/// 单条触发的磁盘水位告警。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentinelAlert {
    pub drive: String,
    pub kind: String,
    pub detail: String,
    pub free_gb: f64,
    pub growth_gb: Option<f64>,
}

/// 一次只读体检的结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentinelCheckResult {
    pub checked_at: f64,
    pub snapshots: Vec<DriveSnapshot>,
    pub alerts: Vec<SentinelAlert>,
    pub toast_sent: bool,
    pub toast_error: Option<String>,
}

/// 面向 UI / CLI 展示的综合哨兵状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentinelStatus {
    pub config: SentinelConfig,
    pub task_registered: bool,
    pub task_name: String,
    pub state_path: String,
    pub last_check_ts: Option<f64>,
    pub last_snapshots: Vec<DriveSnapshot>,
    pub last_alerts: Vec<SentinelAlert>,
}

#[must_use]
pub fn default_state_path() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join("Dustpan").join("sentinel.json")
}

#[must_use]
pub fn load_state(explicit_path: Option<&str>) -> SentinelState {
    let path = explicit_path
        .map(PathBuf::from)
        .unwrap_or_else(default_state_path);
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<SentinelState>(&s).ok())
        .unwrap_or_default()
}

pub fn save_state(state: &SentinelState, explicit_path: Option<&str>) -> Result<PathBuf, String> {
    let path = explicit_path
        .map(PathBuf::from)
        .unwrap_or_else(default_state_path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    let json = serde_json::to_string_pretty(state)
        .map_err(|e| format!("序列化 sentinel.json 失败：{e}"))?;
    std::fs::write(&path, json).map_err(|e| format!("写入 sentinel.json 失败：{e}"))?;
    Ok(path)
}

/// 查询 Windows Task Scheduler 中是否已注册 `DustpanWeeklySentinel`。
#[must_use]
pub fn is_task_registered() -> bool {
    let out = wfs::silent_command("schtasks")
        .args(["/Query", "/TN", SENTINEL_TASK_NAME])
        .output();
    out.is_ok_and(|o| o.status.success())
}

/// 查询当前完整哨兵状态。
#[must_use]
pub fn get_status(explicit_path: Option<&str>) -> SentinelStatus {
    let path = explicit_path
        .map(PathBuf::from)
        .unwrap_or_else(default_state_path);
    let state = load_state(explicit_path);
    SentinelStatus {
        config: state.config,
        task_registered: is_task_registered(),
        task_name: SENTINEL_TASK_NAME.to_string(),
        state_path: path.to_string_lossy().to_string(),
        last_check_ts: state.last_check_ts,
        last_snapshots: state.last_snapshots,
        last_alerts: state.last_alerts,
    }
}

/// 保存哨兵配置并同步注册/卸载 Windows Task Scheduler 每周只读计划任务。
pub fn configure_sentinel(
    mut cfg: SentinelConfig,
    cli_exe_path: Option<&str>,
    explicit_path: Option<&str>,
) -> Result<SentinelStatus, String> {
    cfg.min_free_gb = cfg.min_free_gb.clamp(1.0, 2000.0);
    cfg.weekly_growth_gb = cfg.weekly_growth_gb.clamp(1.0, 2000.0);

    let mut state = load_state(explicit_path);
    state.config = cfg.clone();
    save_state(&state, explicit_path)?;

    if cfg.enabled {
        let exe = cli_exe_path
            .map(str::to_string)
            .or_else(find_cli_executable)
            .ok_or_else(|| "未找到 agentsweep.exe 可执行文件，无法注册计划任务".to_string())?;
        let task_cmd = format!(
            "\"{exe}\" sentinel check --notify --min-free-gb {:.1} --weekly-growth-gb {:.1}",
            cfg.min_free_gb, cfg.weekly_growth_gb
        );
        let out = wfs::silent_command("schtasks")
            .args([
                "/Create",
                "/F",
                "/SC",
                "WEEKLY",
                "/D",
                "SUN",
                "/ST",
                "20:00",
                "/TN",
                SENTINEL_TASK_NAME,
                "/TR",
                &task_cmd,
            ])
            .output()
            .map_err(|e| format!("调用 schtasks 失败：{e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("注册计划任务失败：{err}"));
        }
    } else if is_task_registered() {
        let out = wfs::silent_command("schtasks")
            .args(["/Delete", "/F", "/TN", SENTINEL_TASK_NAME])
            .output()
            .map_err(|e| format!("调用 schtasks 删除任务失败：{e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("卸载计划任务失败：{err}"));
        }
    }

    Ok(get_status(explicit_path))
}

fn find_cli_executable() -> Option<String> {
    if let Ok(cur) = std::env::current_exe() {
        let name = cur
            .file_name()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if name.starts_with("agentsweep") {
            return Some(cur.to_string_lossy().to_string());
        }
        if let Some(dir) = cur.parent() {
            let sibling = dir.join("agentsweep.exe");
            if sibling.is_file() {
                return Some(sibling.to_string_lossy().to_string());
            }
        }
    }
    wfs::resolve_tool("agentsweep").and_then(|v| v.last().cloned())
}

/// 纯逻辑评估函数：对比当前卷快照与上次卷快照，按阈值生成告警（便于单元测试）。
#[must_use]
pub fn evaluate_snapshots(
    current: &[DriveSnapshot],
    previous: &[DriveSnapshot],
    cfg: &SentinelConfig,
) -> Vec<SentinelAlert> {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let prev_map: HashMap<String, &DriveSnapshot> = previous
        .iter()
        .map(|s| (s.drive.to_ascii_uppercase(), s))
        .collect();
    let watched: Vec<String> = cfg
        .watched_drives
        .iter()
        .map(|d| d.trim().to_ascii_uppercase())
        .filter(|d| !d.is_empty())
        .collect();

    let mut alerts = Vec::new();
    for cur in current {
        let drive_key = cur.drive.to_ascii_uppercase();
        if !watched.is_empty() && !watched.contains(&drive_key) {
            continue;
        }
        let free_gb = (cur.free_bytes as f64) / GB;
        let growth_gb = prev_map.get(&drive_key).map(|prev| {
            let delta = cur.used_bytes as f64 - prev.used_bytes as f64;
            delta / GB
        });

        if free_gb < cfg.min_free_gb {
            alerts.push(SentinelAlert {
                drive: cur.drive.clone(),
                kind: "low-free-space".to_string(),
                detail: format!(
                    "{} 可用空间仅剩 {:.1} GB（低于阈值 {:.1} GB）",
                    cur.drive, free_gb, cfg.min_free_gb
                ),
                free_gb: (free_gb * 10.0).round() / 10.0,
                growth_gb: growth_gb.map(|g| (g * 10.0).round() / 10.0),
            });
        }
        if let Some(g) = growth_gb {
            if g >= cfg.weekly_growth_gb {
                alerts.push(SentinelAlert {
                    drive: cur.drive.clone(),
                    kind: "rapid-growth".to_string(),
                    detail: format!(
                        "{} 较上次体检新增占用 +{:.1} GB（超过阈值 {:.1} GB）",
                        cur.drive, g, cfg.weekly_growth_gb
                    ),
                    free_gb: (free_gb * 10.0).round() / 10.0,
                    growth_gb: Some((g * 10.0).round() / 10.0),
                });
            }
        }
    }
    alerts
}

/// 执行一次只读磁盘水位体检，写入最新快照；仅当命中告警且 `send_toast=true` 时发一条克制通知。
pub fn run_sentinel_check(
    override_cfg: Option<&SentinelConfig>,
    send_toast: bool,
    explicit_path: Option<&str>,
) -> Result<SentinelCheckResult, String> {
    let mut state = load_state(explicit_path);
    let cfg = override_cfg.cloned().unwrap_or_else(|| state.config.clone());

    let vols = wfs::list_fixed_volumes();
    let snapshots: Vec<DriveSnapshot> = vols
        .into_iter()
        .map(|v| DriveSnapshot {
            drive: v.drive,
            total_bytes: v.total_bytes,
            free_bytes: v.free_bytes,
            used_bytes: v.used_bytes,
            used_pct: v.used_pct,
        })
        .collect();

    let alerts = evaluate_snapshots(&snapshots, &state.last_snapshots, &cfg);
    let now = wfs::now();

    state.last_check_ts = Some(now);
    state.last_snapshots = snapshots.clone();
    state.last_alerts = alerts.clone();
    save_state(&state, explicit_path)?;

    let (toast_sent, toast_error) = if send_toast && !alerts.is_empty() {
        let title = "Dustpan 磁盘水位提醒（仅只读检测）";
        let body = alerts
            .iter()
            .take(3)
            .map(|a| a.detail.as_str())
            .collect::<Vec<_>>()
            .join("；");
        match send_windows_toast(title, &body) {
            Ok(()) => (true, None),
            Err(e) => (false, Some(e)),
        }
    } else {
        (false, None)
    };

    Ok(SentinelCheckResult {
        checked_at: now,
        snapshots,
        alerts,
        toast_sent,
        toast_error,
    })
}

fn send_windows_toast(title: &str, body: &str) -> Result<(), String> {
    let esc_title = title.replace('\'', "''").replace(['<', '>', '&'], "");
    let esc_body = body.replace('\'', "''").replace(['<', '>', '&'], "");
    let ps = format!(
        "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null;\
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null;\
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument;\
$xml.LoadXml('<toast><visual><binding template=\"ToastGeneric\"><text>{esc_title}</text><text>{esc_body}</text></binding></visual></toast>');\
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml);\
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Dustpan').Show($toast)"
    );
    let out = wfs::silent_command("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
        .output()
        .map_err(|e| format!("无法发送系统通知：{e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_low_free_space_and_weekly_growth_alerts() {
        const GB: u64 = 1024 * 1024 * 1024;
        let prev = vec![DriveSnapshot {
            drive: "C:".to_string(),
            total_bytes: 500 * GB,
            free_bytes: 30 * GB,
            used_bytes: 470 * GB,
            used_pct: 94.0,
        }];
        let cur = vec![DriveSnapshot {
            drive: "C:".to_string(),
            total_bytes: 500 * GB,
            free_bytes: 12 * GB,
            used_bytes: 488 * GB,
            used_pct: 97.6,
        }];
        let cfg = SentinelConfig {
            enabled: true,
            min_free_gb: 15.0,
            weekly_growth_gb: 10.0,
            watched_drives: vec![],
        };
        let alerts = evaluate_snapshots(&cur, &prev, &cfg);
        assert_eq!(alerts.len(), 2, "低余量与周暴涨告警应同时命中：{alerts:?}");
        assert!(alerts.iter().any(|a| a.kind == "low-free-space"));
        assert!(alerts.iter().any(|a| a.kind == "rapid-growth"));
    }
}
