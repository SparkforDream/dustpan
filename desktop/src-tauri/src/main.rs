#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

use agentsweep_core::Report;
use agentsweep_exec::{
    Outcome, RunOptions, Status, execute,
    history::{self, ScanDiff, SnapshotPoint},
    journal,
    vhdx_compact::{self, VhdxCompactProbe, VhdxCompactResult},
};
use agentsweep_plan::{Plan, PlanItem, build_plan, digest};
use agentsweep_scan::{
    CustomRuleAudit, ScanConfig, audit_custom_rules, default_custom_rules_path,
    ensure_sample_rules_file, filter_excluded_things, refine_shared_things, scan_agent_home,
    scan_browser, scan_custom_rules, scan_frames, scan_global_caches_with_progress, scan_models,
    scan_orphan_venvs, scan_projects, scan_temp_dir, scan_vhdx, scan_worktrees,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;

struct AppState {
    report: Mutex<Option<Report>>,
    pending_plan: Mutex<Option<(Plan, String)>>,
    last_scan_ms: Mutex<Option<u64>>,
    last_diff: Mutex<Option<ScanDiff>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            report: Mutex::new(None),
            pending_plan: Mutex::new(None),
            last_scan_ms: Mutex::new(None),
            last_diff: Mutex::new(None),
        }
    }
}

fn default_true() -> bool {
    true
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
    #[serde(default = "default_true")]
    include_vhdx: bool,
    include_agent_home: bool,
    combo_min_gain: u64,
    #[serde(default)]
    exclude_paths: Vec<String>,
    #[serde(default)]
    custom_model_dirs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct RuntimeInfoDto {
    version: &'static str,
    user_profile: String,
    os_arch: &'static str,
    last_scan_ms: Option<u64>,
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
    let started_instant = Instant::now();
    let app_clone = app.clone();
    let report = tokio::task::spawn_blocking(move || {
        let mut cfg = ScanConfig::new(req.roots.clone());
        cfg.include_caches = req.include_caches;
        cfg.include_models = req.include_models;
        cfg.include_frames = req.include_frames;
        cfg.include_browser = req.include_browser;
        cfg.include_worktrees = req.include_worktrees;
        cfg.include_temp = req.include_temp;
        cfg.include_vhdx = req.include_vhdx;
        cfg.combo_min_gain = req.combo_min_gain;
        cfg.exclude_paths = req.exclude_paths.clone();
        cfg.custom_model_dirs = req.custom_model_dirs.clone();

        let total_steps = 3usize;
        let mut report = Report::new(cfg.roots.clone(), format!("@{}", cfg.now));

        // 阶段 1（0% -> 58%）：项目 + 孤儿虚拟环境 + 开发缓存并发执行，缓存带实时子进度
        emit_stage(
            &app_clone,
            "core-scan",
            if cfg.include_caches {
                "并发扫描项目与开发缓存…"
            } else {
                "扫描项目与虚拟环境…"
            },
            0,
            total_steps,
            0.0,
            58.0,
        );

        let (proj_res, orphan_res, caches_res) = std::thread::scope(|s| {
            let proj_h = s.spawn(|| scan_projects(&cfg));
            let orphan_h = s.spawn(|| scan_orphan_venvs(&cfg));
            let caches_h = cfg.include_caches.then(|| {
                let app_ref = &app_clone;
                let cfg_ref = &cfg;
                s.spawn(move || {
                    scan_global_caches_with_progress(cfg_ref, |done, total, label| {
                        let frac = if total == 0 {
                            1.0
                        } else {
                            (done as f32 / total as f32).clamp(0.0, 1.0)
                        };
                        let pct_start = (frac * 52.0).min(56.0);
                        let pct_end = ((frac * 52.0) + 6.0).min(58.0);
                        emit_stage(
                            app_ref,
                            "caches",
                            &format!("扫描开发缓存 ({done}/{total})：{label}"),
                            done,
                            total,
                            pct_start,
                            pct_end,
                        );
                    })
                })
            });

            (
                proj_h.join().ok(),
                orphan_h.join().ok(),
                caches_h.and_then(|h| h.join().ok()),
            )
        });

        if let Some(proj) = proj_res {
            report.things.extend(proj.things);
            report.scanned_dirs = proj.scanned_dirs;
            report.scanned_files = proj.scanned_files;
        }
        if let Some(orphans) = orphan_res {
            report.things.extend(orphans);
        }
        if let Some((things, issues)) = caches_res {
            report.things.extend(things);
            report.issues.extend(issues);
        }

        // 阶段 2（58% -> 76%）：硬链接共享记账
        emit_stage(
            &app_clone,
            "shared",
            "核算硬链接共享…",
            1,
            total_steps,
            58.0,
            76.0,
        );
        refine_shared_things(&mut report.things, &cfg);

        // 阶段 3（76% -> 100%）：其余彼此独立的扫描模块并发执行
        let extra_total = usize::from(req.include_agent_home)
            + usize::from(cfg.include_temp)
            + usize::from(cfg.include_vhdx)
            + usize::from(cfg.include_frames)
            + usize::from(cfg.include_models)
            + usize::from(cfg.include_worktrees)
            + usize::from(cfg.include_browser);

        if extra_total > 0 {
            emit_stage(
                &app_clone,
                "extras",
                "并发扫描扩展模块（Agent & IDE / 虚拟磁盘 / 临时目录 / 模型）…",
                2,
                total_steps,
                76.0,
                96.0,
            );

            let done_extras = std::sync::atomic::AtomicUsize::new(0);
            let prog_lock = Mutex::new(());
            let emit_extra = |label: &str| {
                let finished =
                    done_extras.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                if let Ok(_g) = prog_lock.lock() {
                    let frac = (finished as f32 / extra_total as f32).clamp(0.0, 1.0);
                    let pct_start = 76.0 + frac * 18.0;
                    let pct_end = (pct_start + 4.0).min(98.0);
                    emit_stage(
                        &app_clone,
                        "extras",
                        &format!("已完成扩展项 ({finished}/{extra_total})：{label}"),
                        finished,
                        extra_total,
                        pct_start,
                        pct_end,
                    );
                }
            };

            let extra_results = std::thread::scope(|s| {
                let a_h = req.include_agent_home.then(|| {
                    let cfg_ref = &cfg;
                    let cb = &emit_extra;
                    s.spawn(move || {
                        let r = scan_agent_home(cfg_ref);
                        cb("Agent 数据");
                        r
                    })
                });
                let t_h = cfg.include_temp.then(|| {
                    let cfg_ref = &cfg;
                    let cb = &emit_extra;
                    s.spawn(move || {
                        let r = scan_temp_dir(cfg_ref);
                        cb("系统临时文件");
                        r
                    })
                });
                let v_h = cfg.include_vhdx.then(|| {
                    let cfg_ref = &cfg;
                    let cb = &emit_extra;
                    s.spawn(move || {
                        let r = scan_vhdx(cfg_ref);
                        cb("WSL2 / Docker 虚拟磁盘");
                        r
                    })
                });
                let f_h = cfg.include_frames.then(|| {
                    let cfg_ref = &cfg;
                    let cb = &emit_extra;
                    s.spawn(move || {
                        let r = scan_frames(cfg_ref);
                        cb("渲染帧");
                        r
                    })
                });
                let m_h = cfg.include_models.then(|| {
                    let cfg_ref = &cfg;
                    let cb = &emit_extra;
                    s.spawn(move || {
                        let r = scan_models(cfg_ref);
                        cb("本地模型");
                        r
                    })
                });
                let w_h = cfg.include_worktrees.then(|| {
                    let cfg_ref = &cfg;
                    let cb = &emit_extra;
                    s.spawn(move || {
                        let r = scan_worktrees(cfg_ref);
                        cb("Git Worktree");
                        r
                    })
                });
                let b_h = cfg.include_browser.then(|| {
                    let cfg_ref = &cfg;
                    let cb = &emit_extra;
                    s.spawn(move || {
                        let r = scan_browser(cfg_ref);
                        cb("浏览器历史");
                        r
                    })
                });
                let c_h = s.spawn(|| scan_custom_rules(&cfg));

                [
                    a_h.and_then(|h| h.join().ok()),
                    t_h.and_then(|h| h.join().ok()),
                    v_h.and_then(|h| h.join().ok()),
                    f_h.and_then(|h| h.join().ok()),
                    m_h.and_then(|h| h.join().ok()),
                    w_h.and_then(|h| h.join().ok()),
                    b_h.and_then(|h| h.join().ok()),
                    c_h.join().ok(),
                ]
            });

            for (things, issues) in extra_results.into_iter().flatten() {
                report.things.extend(things);
                report.issues.extend(issues);
            }
        }

        report.things = filter_excluded_things(report.things, &cfg.exclude_paths);
        report
            .things
            .sort_by_key(|x| std::cmp::Reverse(x.reclaimable()));
        report
    })
    .await
    .map_err(|e| format!("扫描线程异常：{e}"))?;

    let elapsed_ms = started_instant.elapsed().as_millis() as u64;
    let diff = history::record_and_diff(&report);
    if let Ok(mut guard) = state.last_scan_ms.lock() {
        *guard = Some(elapsed_ms);
    }
    if let Ok(mut guard) = state.last_diff.lock() {
        *guard = Some(diff);
    }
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
fn get_runtime_info(state: State<'_, AppState>) -> RuntimeInfoDto {
    let user_profile = std::env::var("USERPROFILE").unwrap_or_default();
    let last_scan_ms = state.last_scan_ms.lock().ok().and_then(|g| *g);
    RuntimeInfoDto {
        version: env!("CARGO_PKG_VERSION"),
        user_profile,
        os_arch: std::env::consts::ARCH,
        last_scan_ms,
    }
}

#[tauri::command]
fn open_recycle_bin() -> Result<(), String> {
    Command::new("explorer.exe")
        .arg("shell:RecycleBinFolder")
        .spawn()
        .map_err(|e| format!("无法打开回收站：{e}"))?;
    Ok(())
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let allowed = url.starts_with("https://github.com/SparkforDream/dustpan")
        || url.starts_with("https://space.bilibili.com/");
    if !allowed {
        return Err("仅允许打开项目官方链接".to_string());
    }
    Command::new("explorer.exe")
        .arg(&url)
        .spawn()
        .map_err(|e| format!("无法打开浏览器：{e}"))?;
    Ok(())
}

#[tauri::command]
fn get_last_scan_diff(state: State<'_, AppState>) -> Option<ScanDiff> {
    state.last_diff.lock().ok().and_then(|g| g.clone())
}

#[tauri::command]
fn get_scan_history(limit: Option<usize>) -> Vec<SnapshotPoint> {
    history::read_recent_points(limit.unwrap_or(14))
}

#[tauri::command]
fn get_volume_usage() -> Vec<agentsweep_fs::VolumeUsage> {
    agentsweep_fs::list_fixed_volumes()
}

#[tauri::command]
async fn audit_custom_rules_cmd() -> Result<Vec<CustomRuleAudit>, String> {
    tokio::task::spawn_blocking(|| audit_custom_rules(&ScanConfig::new(Vec::new())))
        .await
        .map_err(|e| format!("规则校验线程异常：{e}"))
}

#[tauri::command]
async fn probe_vhdx_compact_cmd(path: String) -> Result<VhdxCompactProbe, String> {
    tokio::task::spawn_blocking(move || vhdx_compact::probe_vhdx_compact(&path))
        .await
        .map_err(|e| format!("虚拟磁盘预检线程异常：{e}"))
}

#[tauri::command]
async fn run_vhdx_compact_cmd(path: String) -> Result<VhdxCompactResult, String> {
    tokio::task::spawn_blocking(move || vhdx_compact::run_vhdx_compact(&path))
        .await
        .map_err(|e| format!("虚拟磁盘压缩线程异常：{e}"))
}

#[tauri::command]
fn get_custom_rules_path() -> String {
    default_custom_rules_path()
}

#[tauri::command]
fn open_custom_rules_file() -> Result<String, String> {
    let path = ensure_sample_rules_file()?;
    Command::new("notepad.exe")
        .arg(&path)
        .spawn()
        .map_err(|e| format!("无法打开外部规则文件：{e}"))?;
    Ok(path)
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
            get_runtime_info,
            get_last_scan_diff,
            get_scan_history,
            get_volume_usage,
            audit_custom_rules_cmd,
            probe_vhdx_compact_cmd,
            run_vhdx_compact_cmd,
            get_custom_rules_path,
            open_custom_rules_file,
            open_recycle_bin,
            open_external_url,
        ])
        .run(tauri::generate_context!())
        .expect("启动 Dustpan 桌面应用失败");
}
