#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use agentsweep_core::Report;
use agentsweep_exec::{Outcome, RunOptions, Status, execute, journal};
use agentsweep_plan::{Plan, PlanItem, build_plan, digest};
use agentsweep_scan::{
    ScanConfig, refine_shared_things, scan_agent_home, scan_browser, scan_frames,
    scan_global_caches, scan_models, scan_orphan_venvs, scan_projects, scan_temp_dir,
    scan_worktrees,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;

struct AppState {
    report: Mutex<Option<Report>>,
    pending_plan: Mutex<Option<(Plan, String)>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            report: Mutex::new(None),
            pending_plan: Mutex::new(None),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct ScanRequest {
    roots: Vec<String>,
    include_caches: bool,
    include_models: bool,
    include_frames: bool,
    include_browser: bool,
    include_worktrees: bool,
    include_temp: bool,
    include_agent_home: bool,
    combo_min_gain: u64,
}

#[derive(Debug, Clone, Serialize)]
struct ScanProgress {
    stage: &'static str,
    message: String,
    done_steps: usize,
    total_steps: usize,
    start_pct: f32,
    end_pct: f32,
}

#[derive(Debug, Clone, Serialize)]
struct PlanItemDto {
    id: String,
    label: String,
    tier: u8,
    estimate: u64,
    action_kind: String,
    paths: Vec<String>,
    argv: Vec<String>,
    members: Vec<String>,
    covered_by_combo: bool,
    restore: Option<String>,
}

impl From<&PlanItem> for PlanItemDto {
    fn from(it: &PlanItem) -> Self {
        Self {
            id: it.id.clone(),
            label: it.label.clone(),
            tier: it.tier,
            estimate: it.estimate,
            action_kind: it.action_kind.clone(),
            paths: it.paths.clone(),
            argv: it.argv.clone(),
            members: it.members.clone(),
            covered_by_combo: it.covered_by_combo,
            restore: it.restore.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct OutcomeDto {
    item_id: String,
    label: String,
    action: String,
    status: Status,
    freed: u64,
    message: String,
    detail: String,
    recycled: Option<bool>,
}

impl OutcomeDto {
    fn from_outcome(o: &Outcome, action: String) -> Self {
        Self {
            item_id: o.item_id.clone(),
            label: o.label.clone(),
            action,
            status: o.status,
            freed: o.freed,
            message: o.message.clone(),
            detail: o.detail.clone(),
            recycled: o.recycled,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct PlanPreviewDto {
    digest: String,
    created_at: f64,
    max_age_hours: f64,
    items: Vec<PlanItemDto>,
    dry_outcomes: Vec<OutcomeDto>,
    total_estimate: u64,
}

#[derive(Debug, Clone, Serialize)]
struct ExecProgressEvent {
    index: usize,
    total: usize,
    outcome: OutcomeDto,
}

fn emit_stage(
    app: &AppHandle,
    stage: &'static str,
    msg: &str,
    done: usize,
    total: usize,
    start_pct: f32,
    end_pct: f32,
) {
    let _ = app.emit(
        "scan:progress",
        ScanProgress {
            stage,
            message: msg.to_string(),
            done_steps: done,
            total_steps: total,
            start_pct,
            end_pct,
        },
    );
}

#[tauri::command]
async fn scan_workspace(
    req: ScanRequest,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Report, String> {
    let app_clone = app.clone();
    let report = tokio::task::spawn_blocking(move || {
        let mut cfg = ScanConfig::new(req.roots.clone());
        cfg.include_caches = req.include_caches;
        cfg.include_models = req.include_models;
        cfg.include_frames = req.include_frames;
        cfg.include_browser = req.include_browser;
        cfg.include_worktrees = req.include_worktrees;
        cfg.include_temp = req.include_temp;
        cfg.combo_min_gain = req.combo_min_gain;

        // 按真实启用模块分配贴近实际耗时的权重区间 [start_pct, end_pct]
        let mut weights: Vec<(&'static str, f32)> = vec![("projects", 28.0)];
        if cfg.include_caches {
            weights.push(("caches", 26.0));
        }
        weights.push(("shared", 18.0));
        if req.include_agent_home {
            weights.push(("agent", 3.0));
        }
        if cfg.include_temp {
            weights.push(("temp", 10.0));
        }
        if cfg.include_frames {
            weights.push(("frames", 8.0));
        }
        if cfg.include_models || cfg.include_worktrees {
            weights.push(("models-git", 5.0));
        }
        if cfg.include_browser {
            weights.push(("browser", 2.0));
        }

        let total_weight: f32 = weights.iter().map(|(_, w)| *w).sum::<f32>().max(1.0);
        let total_steps = weights.len();
        let mut ranges = std::collections::HashMap::<&'static str, (usize, f32, f32)>::new();
        let mut cursor = 0.0f32;
        for (idx, (key, w)) in weights.iter().enumerate() {
            let start = (cursor / total_weight) * 100.0;
            cursor += *w;
            let end = (cursor / total_weight) * 100.0;
            ranges.insert(*key, (idx, start, end));
        }
        let emit_key = |key: &'static str, msg: &str| {
            if let Some(&(idx, s, e)) = ranges.get(key) {
                emit_stage(&app_clone, key, msg, idx, total_steps, s, e);
            }
        };

        let mut report = Report::new(cfg.roots.clone(), format!("@{}", cfg.now));

        emit_key("projects", "扫描项目与虚拟环境…");
        let proj = scan_projects(&cfg);
        report.things.extend(proj.things);
        report.scanned_dirs = proj.scanned_dirs;
        report.scanned_files = proj.scanned_files;
        report.things.extend(scan_orphan_venvs(&cfg));

        if cfg.include_caches {
            emit_key("caches", "扫描开发缓存…");
            let (things, issues) = scan_global_caches(&cfg);
            report.things.extend(things);
            report.issues.extend(issues);
        }

        emit_key("shared", "核算硬链接共享…");
        refine_shared_things(&mut report.things, &cfg);

        if req.include_agent_home {
            emit_key("agent", "扫描 Agent 数据…");
            let (things, issues) = scan_agent_home(&cfg);
            report.things.extend(things);
            report.issues.extend(issues);
        }

        if cfg.include_temp {
            emit_key("temp", "扫描系统临时文件…");
            let (things, issues) = scan_temp_dir(&cfg);
            report.things.extend(things);
            report.issues.extend(issues);
        }

        if cfg.include_frames {
            emit_key("frames", "检查渲染帧…");
            let (things, issues) = scan_frames(&cfg);
            report.things.extend(things);
            report.issues.extend(issues);
        }

        if cfg.include_models || cfg.include_worktrees {
            emit_key("models-git", "扫描模型与 Worktree…");
            if cfg.include_models {
                let (things, issues) = scan_models(&cfg);
                report.things.extend(things);
                report.issues.extend(issues);
            }
            if cfg.include_worktrees {
                let (things, issues) = scan_worktrees(&cfg);
                report.things.extend(things);
                report.issues.extend(issues);
            }
        }

        if cfg.include_browser {
            emit_key("browser", "检查浏览器历史…");
            let (things, issues) = scan_browser(&cfg);
            report.things.extend(things);
            report.issues.extend(issues);
        }

        report
            .things
            .sort_by_key(|x| std::cmp::Reverse(x.reclaimable()));
        report
    })
    .await
    .map_err(|e| format!("扫描线程异常：{e}"))?;

    if let Ok(mut guard) = state.report.lock() {
        *guard = Some(report.clone());
    }
    Ok(report)
}

#[tauri::command]
async fn preview_plan(
    selected_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<PlanPreviewDto, String> {
    let report = state
        .report
        .lock()
        .map_err(|_| "状态锁异常".to_string())?
        .clone()
        .ok_or_else(|| "请先完成一次扫描".to_string())?;

    let (plan, plan_digest, dry_outcomes) = tokio::task::spawn_blocking(move || {
        let plan = build_plan(&report, Some(&selected_ids), "由 AgentSweep GUI 生成");
        let bytes = plan.to_bytes().map_err(|e| e.to_string())?;
        let d = digest(&bytes);

        let opts = RunOptions {
            dry_run: true,
            expected_digest: Some(d.clone()),
            actual_digest: d.clone(),
            ..Default::default()
        };
        let run = execute(&plan, &opts);
        if let Some(reason) = run.batch_rejected {
            return Err(reason);
        }
        Ok::<_, String>((plan, d, run.outcomes))
    })
    .await
    .map_err(|e| format!("预演线程异常：{e}"))??;

    let action_by_id: std::collections::HashMap<&str, &str> = plan
        .items
        .iter()
        .map(|i| (i.id.as_str(), i.action_kind.as_str()))
        .collect();

    let dto = PlanPreviewDto {
        digest: plan_digest.clone(),
        created_at: plan.created_at,
        max_age_hours: agentsweep_plan::DEFAULT_MAX_AGE_HOURS,
        total_estimate: plan.total_estimate(),
        items: plan.items.iter().map(PlanItemDto::from).collect(),
        dry_outcomes: dry_outcomes
            .iter()
            .map(|o| {
                let act = action_by_id
                    .get(o.item_id.as_str())
                    .copied()
                    .unwrap_or("unknown")
                    .to_string();
                OutcomeDto::from_outcome(o, act)
            })
            .collect(),
    };

    if let Ok(mut guard) = state.pending_plan.lock() {
        *guard = Some((plan, plan_digest));
    }
    Ok(dto)
}

#[tauri::command]
async fn apply_plan(
    digest: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<OutcomeDto>, String> {
    let (plan, stored_digest) = state
        .pending_plan
        .lock()
        .map_err(|_| "状态锁异常".to_string())?
        .clone()
        .ok_or_else(|| "没有待执行的计划，请重新生成预演计划".to_string())?;

    if !agentsweep_plan::verify(&digest, &stored_digest) {
        return Err("计划摘要不一致，拒绝执行".to_string());
    }

    let action_by_id: std::collections::HashMap<String, String> = plan
        .items
        .iter()
        .map(|i| (i.id.clone(), i.action_kind.clone()))
        .collect();

    let outcomes = tokio::task::spawn_blocking(move || {
        let opts = RunOptions {
            dry_run: false,
            expected_digest: Some(digest),
            actual_digest: stored_digest,
            ..Default::default()
        };
        let run = execute(&plan, &opts);
        if let Some(reason) = run.batch_rejected {
            return Err(reason);
        }
        Ok::<_, String>(run.outcomes)
    })
    .await
    .map_err(|e| format!("执行线程异常：{e}"))??;

    let total = outcomes.len();
    let mut dtos = Vec::with_capacity(total);
    for (idx, o) in outcomes.iter().enumerate() {
        let act = action_by_id
            .get(&o.item_id)
            .cloned()
            .unwrap_or_else(|| "unknown".to_string());
        let dto = OutcomeDto::from_outcome(o, act);
        let _ = app.emit(
            "exec:progress",
            ExecProgressEvent {
                index: idx + 1,
                total,
                outcome: dto.clone(),
            },
        );
        dtos.push(dto);
    }

    if let Ok(mut guard) = state.pending_plan.lock() {
        *guard = None;
    }
    Ok(dtos)
}

#[tauri::command]
fn get_journal(limit: usize) -> Vec<journal::Entry> {
    journal::read_recent(limit)
}

#[tauri::command]
fn open_in_explorer(path: String) -> Result<(), String> {
    let real = agentsweep_fs::real_path(&path);
    if !std::path::Path::new(&real).exists() {
        return Err(format!("路径不存在：{real}"));
    }
    Command::new("explorer.exe")
        .arg(format!("/select,{real}"))
        .spawn()
        .map_err(|e| format!("打开资源管理器失败：{e}"))?;
    Ok(())
}

#[tauri::command]
fn default_roots() -> Vec<String> {
    let mut found = Vec::new();
    let mut candidates = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let base = PathBuf::from(&profile);
        for sub in ["workspace", "projects", "Projects", "code", "Code", "dev"] {
            candidates.push(base.join(sub));
        }
    }
    candidates.push(PathBuf::from(r"D:\workspace"));
    candidates.push(PathBuf::from(r"D:\projects"));

    for c in candidates {
        if c.is_dir() {
            let s = c.to_string_lossy().to_string();
            if !found.iter().any(|x: &String| x.eq_ignore_ascii_case(&s)) {
                found.push(s);
                break;
            }
        }
    }
    if found.is_empty() {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let docs = PathBuf::from(&profile).join("Documents");
            if docs.is_dir() {
                found.push(docs.to_string_lossy().to_string());
            } else {
                found.push(profile);
            }
        }
    }
    found
}

#[tauri::command]
async fn pick_directory(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |folder| {
        let _ = tx.send(folder.map(|p| p.to_string()));
    });
    rx.await.map_err(|_| "目录选择取消".to_string())
}

fn writable_dir(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".webview-probe");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

fn resolve_webview_data_dir() -> Option<PathBuf> {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let std_dir = PathBuf::from(local).join("dev.dustpan.windows");
        if writable_dir(&std_dir) {
            return Some(std_dir);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let beside = parent.join(".dustpan-webview");
            if writable_dir(&beside) {
                return Some(beside);
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let local = cwd.join(".dustpan-webview");
        if writable_dir(&local) {
            return Some(local);
        }
    }
    None
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .setup(|app| {
            let mut builder = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("Dustpan")
            .decorations(false)
            .shadow(true)
            .inner_size(1340.0, 840.0)
            .min_inner_size(1020.0, 660.0)
            .center()
            .resizable(true);

            if let Some(dir) = resolve_webview_data_dir() {
                builder = builder.data_directory(dir);
            }
            builder.build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            scan_workspace,
            preview_plan,
            apply_plan,
            get_journal,
            open_in_explorer,
            default_roots,
            pick_directory,
        ])
        .run(tauri::generate_context!())
        .expect("启动 Dustpan 桌面应用失败");
}
