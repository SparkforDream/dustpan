//! 命令行入口。
//!
//! 子命令与模式：`scan`（默认）、`plan`、`apply`、`journal`、`audit-rules`、`mcp`（只读 MCP Server）。
//!
//! 故意不引入 clap：参数只有一个位置参数加十来个开关，
//! 手写解析轻量可控，也便于冻结退出码与错误文案。

mod mcp;

use std::process::ExitCode;

use agentsweep_core::{Report, human};
use agentsweep_exec::{RunOptions, Status, execute};
use agentsweep_plan::{Plan, build_plan, load, save, verify};
use agentsweep_scan::{
    DEFAULT_DUPLICATE_MIN_BYTES, DEFAULT_HEAVY_MIN_BYTES, ScanConfig, list_custom_rule_packs,
    list_plugins, load_overrides_summary, scan, scan_duplicate_files, scan_heavy_uncovered,
    test_single_plugin, toggle_plugin,
};

/// 冻结的 CLI 退出码语义（自 v0.6.0 起向后兼容）。
pub const EXIT_OK: u8 = 0;
pub const EXIT_RUNTIME_ERROR: u8 = 1;
pub const EXIT_USAGE_OR_DIGEST_ERROR: u8 = 2;
pub const EXIT_PARTIAL_FAILURE: u8 = 3;

struct CliError {
    code: u8,
    message: String,
}

impl CliError {
    fn usage(msg: impl Into<String>) -> Self {
        Self {
            code: EXIT_USAGE_OR_DIGEST_ERROR,
            message: msg.into(),
        }
    }

    fn runtime(msg: impl Into<String>) -> Self {
        Self {
            code: EXIT_RUNTIME_ERROR,
            message: msg.into(),
        }
    }

    fn partial(msg: impl Into<String>) -> Self {
        Self {
            code: EXIT_PARTIAL_FAILURE,
            message: msg.into(),
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = args.first().map(String::as_str) {
        match first {
            "--version" | "-V" => {
                println!("agentsweep {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::from(EXIT_OK);
            }
            "mcp" => {
                return match mcp::serve_stdio() {
                    Ok(()) => ExitCode::from(EXIT_OK),
                    Err(msg) => {
                        eprintln!("{msg}");
                        ExitCode::from(EXIT_RUNTIME_ERROR)
                    }
                };
            }
            "heavy" => return finish_cli(cmd_heavy(&args[1..])),
            "dupes" => return finish_cli(cmd_dupes(&args[1..])),
            "locks" => return finish_cli(cmd_locks(&args[1..])),
            "sentinel" => return finish_cli(cmd_sentinel(&args[1..])),
            "plugins" => return finish_cli(cmd_plugins(&args[1..])),
            _ => {}
        }
    }

    finish_cli(run(&args))
}

fn finish_cli(res: Result<(), CliError>) -> ExitCode {
    match res {
        Ok(()) => ExitCode::from(EXIT_OK),
        Err(err) => {
            if !err.message.is_empty() {
                eprintln!("{}", err.message);
            }
            ExitCode::from(err.code)
        }
    }
}

struct Opts {
    roots: Vec<String>,
    as_json: bool,
    out: Option<String>,
    plan_path: Option<String>,
    apply_path: Option<String>,
    digest: Option<String>,
    select: Vec<String>,
    yes: bool,
    max_age: f64,
    only: Vec<String>,
    show_digest: bool,
    journal: Option<usize>,
    models: bool,
    frames: bool,
    browser: bool,
    caches: bool,
    worktrees: bool,
    temp: bool,
    vhdx: bool,
    agent_home: bool,
    exclude_paths: Vec<String>,
    custom_model_dirs: Vec<String>,
    custom_rules_path: Option<String>,
    custom_rules_dir: Option<String>,
    audit_rules: bool,
    overrides_path: Option<String>,
    audit_overrides: bool,
    plugins_dir: Option<String>,
    no_plugins: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            as_json: false,
            out: None,
            plan_path: None,
            apply_path: None,
            digest: None,
            select: Vec::new(),
            yes: false,
            max_age: agentsweep_plan::DEFAULT_MAX_AGE_HOURS,
            only: Vec::new(),
            show_digest: false,
            journal: None,
            models: false,
            frames: false,
            browser: false,
            caches: false,
            worktrees: false,
            temp: false,
            vhdx: false,
            agent_home: false,
            exclude_paths: Vec::new(),
            custom_model_dirs: Vec::new(),
            custom_rules_path: None,
            custom_rules_dir: None,
            audit_rules: false,
            overrides_path: None,
            audit_overrides: false,
            plugins_dir: None,
            no_plugins: false,
        }
    }
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--json" => o.as_json = true,
            "--yes" => o.yes = true,
            "--show-digest" => o.show_digest = true,
            "--models" => o.models = true,
            "--frames" => o.frames = true,
            "--browser" => o.browser = true,
            "--caches" => o.caches = true,
            "--worktrees" => o.worktrees = true,
            "--temp" => o.temp = true,
            "--vhdx" => o.vhdx = true,
            "--all" => {
                o.caches = true;
                o.models = true;
                o.frames = true;
                o.browser = true;
                o.worktrees = true;
                o.temp = true;
                o.vhdx = true;
            }
            "--agent-home" => o.agent_home = true,
            "--audit-rules" => o.audit_rules = true,
            "--audit-overrides" => o.audit_overrides = true,
            "--no-plugins" => o.no_plugins = true,
            "-h" | "--help" => return Err(help_text()),
            "--out"
            | "--plan"
            | "--apply"
            | "--digest"
            | "--select"
            | "--only"
            | "--max-age"
            | "--exclude"
            | "--model-dir"
            | "--custom-rules"
            | "--rules-dir"
            | "--overrides"
            | "--plugins-dir" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| format!("{a} 需要一个值"))?
                    .clone();
                match a {
                    "--out" => o.out = Some(v),
                    "--plan" => o.plan_path = Some(v),
                    "--apply" => o.apply_path = Some(v),
                    "--digest" => o.digest = Some(v),
                    "--select" => o.select.extend(v.split(',').map(str::to_string)),
                    "--only" => o.only.extend(v.split(',').map(str::to_string)),
                    "--exclude" => o.exclude_paths.push(v),
                    "--model-dir" => o.custom_model_dirs.push(v),
                    "--custom-rules" => o.custom_rules_path = Some(v),
                    "--rules-dir" => o.custom_rules_dir = Some(v),
                    "--overrides" => o.overrides_path = Some(v),
                    "--plugins-dir" => o.plugins_dir = Some(v),
                    "--max-age" => {
                        o.max_age = v.parse().map_err(|_| format!("--max-age 要数字：{v}"))?
                    }
                    _ => unreachable!(),
                }
                i += 1;
            }
            "--journal" => {
                // 可选值：--journal 或 --journal 20
                let next = args.get(i + 1).and_then(|v| v.parse::<usize>().ok());
                if let Some(n) = next {
                    o.journal = Some(n);
                    i += 1;
                } else {
                    o.journal = Some(20);
                }
            }
            other if other.starts_with('-') => {
                return Err(format!("未知选项：{other}\n\n{}", help_text()));
            }
            other => o.roots.push(other.to_string()),
        }
        i += 1;
    }
    if o.roots.is_empty() {
        o.roots.push(".".to_string());
    }
    Ok(o)
}

fn help_text() -> String {
    "agentsweep — 找出可以安全腾出的空间\n\
     \n\
     用法：\n\
       agentsweep [扫描根] [选项]\n\
       agentsweep mcp                                  启动只读 MCP Server（stdio JSON-RPC）\n\
       agentsweep heavy <目录> [--top N] [--min-mb M]  规则外大户透视（只读）\n\
       agentsweep dupes <目录...> [--min-mb 32]        跨目录重复大文件三段式去重（只读）\n\
       agentsweep locks <路径> [--json]                Win32 Restart Manager 占锁进程定位\n\
       agentsweep sentinel <status|check|enable|disable>  可选磁盘水位哨兵（只读提醒）\n\
       agentsweep plugins <list|enable|disable|test>   L2 只读插件管理（plugin-api/v1）\n\
     \n\
     扫描选项（默认只扫项目产物）：\n\
       --caches       纳入全局开发缓存（Cargo / Rustup / sccache / pnpm / uv / Conda…）\n\
       --models       纳入本地模型（Ollama / HuggingFace…）\n\
       --frames       识别渲染帧序列（成片已存在的可回收）\n\
       --browser      浏览器痕迹（隐私用途，永不预选）\n\
       --worktrees    git worktree 与分支\n\
       --temp         纳入系统 Temp 目录残留（重复产物/安装包/超期目录）\n\
       --vhdx         体检 WSL2 / Docker Desktop 虚拟磁盘（仅指引）\n\
       --all          一次开启除 agent-home 外的全部扫描维度\n\
       --exclude <路径>      加入排除目录白名单（可多次传入）\n\
       --model-dir <路径>    追加自定义本地模型目录（可多次传入）\n\
       --custom-rules <文件> 指定自定义外部规则 rules.toml 路径\n\
       --rules-dir <目录>    指定模块化规则目录 rules.d 路径\n\
       --overrides <文件>    指定内置规则覆写文件 overrides.toml 路径\n\
       --plugins-dir <目录>  指定 L2 只读插件目录路径\n\
       --no-plugins          本次扫描不运行已启用的 L2 插件\n\
       --audit-rules         校验并展示 rules.toml 与 rules.d/*.toml 状态\n\
       --audit-overrides     校验并展示 overrides.toml 覆写配置状态\n\
       --agent-home   只扫 agent 与 AI IDE 数据目录\n\
     \n\
     输出（冻结契约 schema=agentsweep.report.v1 / schema_version=1.0.0）：\n\
       --json         输出稳定 JSON\n\
       --out <路径>   把 JSON 写到文件\n\
     \n\
     计划与执行：\n\
       --plan <路径>     生成计划\n\
       --select <ids>    显式选中这些项（逗号分隔）\n\
       --max-age <小时>  计划有效期，默认 24\n\
       --show-digest <计划>  打印计划摘要\n\
       --apply <计划>   执行计划（不加 --yes 是预演）\n\
       --digest <摘要>  执行时要校验的摘要\n\
       --only <ids>     只处理这些项\n\
       --yes            真的执行\n\
       --journal [N]    查看最近 N 条执行记录\n\
     \n\
     退出码：0 正常；1 运行或 I/O 失败；2 参数错误或摘要不符；3 执行部分项失败"
        .to_string()
}

fn run(args: &[String]) -> Result<(), CliError> {
    let o = parse(args).map_err(CliError::usage)?;

    if o.show_digest {
        let path = o
            .plan_path
            .clone()
            .or_else(|| o.apply_path.clone())
            .ok_or_else(|| CliError::usage("--show-digest 需要 --plan 或 --apply 指定计划文件"))?;
        let (_plan, digest) =
            load(std::path::Path::new(&path)).map_err(|e| CliError::runtime(e.to_string()))?;
        println!("{digest}");
        return Ok(());
    }

    if o.audit_rules {
        let mut cfg = ScanConfig::new(Vec::new());
        cfg.custom_rules_path = o.custom_rules_path.clone();
        cfg.custom_rules_dir = o.custom_rules_dir.clone();
        let packs = list_custom_rule_packs(&cfg);
        if o.as_json {
            let payload = serde_json::json!({
                "schema": "agentsweep.rules_audit.v1",
                "schema_version": Report::SCHEMA_VERSION,
                "packs": packs,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload)
                    .map_err(|e| CliError::runtime(e.to_string()))?
            );
        } else if packs.is_empty() {
            println!("未检测到任何外部规则文件（rules.toml 或 rules.d/*.toml）。");
        } else {
            for p in &packs {
                let state = if p.enabled { "启用" } else { "停用" };
                println!(
                    "  [{}] {} — {} 条规则（就绪 {} / 拦截 {}），命中 {}",
                    state,
                    p.file_name,
                    p.rule_count,
                    p.ready_count,
                    p.blocked_count,
                    human(p.total_bytes)
                );
            }
        }
        return Ok(());
    }

    if o.audit_overrides {
        let summary = load_overrides_summary(o.overrides_path.as_deref());
        if o.as_json {
            println!(
                "{}",
                serde_json::to_string_pretty(&summary)
                    .map_err(|e| CliError::runtime(e.to_string()))?
            );
        } else if !summary.exists {
            println!("未检测到 overrides.toml（默认路径：{}）", summary.path);
        } else {
            println!(
                "overrides.toml（{}）：禁用 {} 条规则，覆写 {} 条规则",
                summary.config_version,
                summary.disabled_rules.len(),
                summary.rule_overrides.len()
            );
            for w in &summary.warnings {
                println!("  [警告] {w}");
            }
        }
        return Ok(());
    }

    if let Some(limit) = o.journal {
        print_journal(limit);
        return Ok(());
    }

    if let Some(path) = o.apply_path.clone() {
        return do_apply(&o, &path);
    }

    let mut cfg = ScanConfig::new(o.roots.clone());
    cfg.include_caches = o.caches;
    cfg.include_models = o.models;
    cfg.include_frames = o.frames;
    cfg.include_browser = o.browser;
    cfg.include_worktrees = o.worktrees;
    cfg.include_temp = o.temp;
    cfg.include_vhdx = o.vhdx;
    cfg.agent_home = o.agent_home;
    cfg.exclude_paths = o.exclude_paths.clone();
    cfg.custom_model_dirs = o.custom_model_dirs.clone();
    cfg.custom_rules_path = o.custom_rules_path.clone();
    cfg.custom_rules_dir = o.custom_rules_dir.clone();
    cfg.overrides_path = o.overrides_path.clone();
    cfg.plugins_dir = o.plugins_dir.clone();
    cfg.include_plugins = !o.no_plugins;

    let started = std::time::Instant::now();
    let report = scan(&cfg);
    let diff = agentsweep_exec::history::record_and_diff(&report);

    if let Some(path) = &o.out {
        let text =
            serde_json::to_string_pretty(&report).map_err(|e| CliError::runtime(e.to_string()))?;
        std::fs::write(path, text).map_err(|e| CliError::runtime(format!("写 {path} 失败：{e}")))?;
        println!("报告已写入 {path}");
        return Ok(());
    }

    if o.as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| CliError::runtime(e.to_string()))?
        );
        return Ok(());
    }

    if let Some(path) = o.plan_path {
        let selected = if o.select.is_empty() {
            None
        } else {
            Some(o.select.as_slice())
        };
        let plan = build_plan(&report, selected, "");
        let digest = save(&plan, std::path::Path::new(&path))
            .map_err(|e| CliError::runtime(e.to_string()))?;
        print_plan_summary(&plan, &path, &digest);
        return Ok(());
    }

    print_report(&report, &diff, started.elapsed().as_secs_f64());
    Ok(())
}

fn cmd_heavy(args: &[String]) -> Result<(), CliError> {
    let mut root: Option<String> = None;
    let mut top_n: usize = 20;
    let mut min_mb: u64 = DEFAULT_HEAVY_MIN_BYTES / (1024 * 1024);
    let mut as_json = false;
    let mut excludes: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => as_json = true,
            "--top" => {
                let v = args.get(i + 1).ok_or_else(|| CliError::usage("--top 需要数字"))?;
                top_n = v.parse().map_err(|_| CliError::usage(format!("--top 无效：{v}")))?;
                i += 1;
            }
            "--min-mb" => {
                let v = args.get(i + 1).ok_or_else(|| CliError::usage("--min-mb 需要数字"))?;
                min_mb = v.parse().map_err(|_| CliError::usage(format!("--min-mb 无效：{v}")))?;
                i += 1;
            }
            "--exclude" => {
                let v = args.get(i + 1).ok_or_else(|| CliError::usage("--exclude 需要路径"))?;
                excludes.push(v.clone());
                i += 1;
            }
            other if !other.starts_with('-') => root = Some(other.to_string()),
            other => return Err(CliError::usage(format!("heavy 未知参数：{other}"))),
        }
        i += 1;
    }
    let dir = root.unwrap_or_else(|| ".".to_string());
    let report = scan_heavy_uncovered(
        &dir,
        &[],
        &excludes,
        2,
        top_n,
        min_mb.saturating_mul(1024 * 1024),
    );
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| CliError::runtime(e.to_string()))?
        );
    } else {
        println!("规则外大户透视 · {}（总计 {}）", report.root, human(report.total_bytes));
        for d in &report.top_dirs {
            println!("  [目录] {:>9} ({:>4.1}%)  {}", human(d.bytes), d.share_pct, d.path);
        }
        for f in &report.top_files {
            println!("  [文件] {:>9} ({:>4.1}%)  {}", human(f.bytes), f.share_pct, f.path);
        }
    }
    Ok(())
}

fn cmd_dupes(args: &[String]) -> Result<(), CliError> {
    let mut roots: Vec<String> = Vec::new();
    let mut min_mb: u64 = DEFAULT_DUPLICATE_MIN_BYTES / (1024 * 1024);
    let mut as_json = false;
    let mut excludes: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => as_json = true,
            "--min-mb" => {
                let v = args.get(i + 1).ok_or_else(|| CliError::usage("--min-mb 需要数字"))?;
                min_mb = v.parse().map_err(|_| CliError::usage(format!("--min-mb 无效：{v}")))?;
                i += 1;
            }
            "--exclude" => {
                let v = args.get(i + 1).ok_or_else(|| CliError::usage("--exclude 需要路径"))?;
                excludes.push(v.clone());
                i += 1;
            }
            other if !other.starts_with('-') => roots.push(other.to_string()),
            other => return Err(CliError::usage(format!("dupes 未知参数：{other}"))),
        }
        i += 1;
    }
    if roots.is_empty() {
        roots.push(".".to_string());
    }
    let report = scan_duplicate_files(&roots, &excludes, min_mb.saturating_mul(1024 * 1024), 100);
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| CliError::runtime(e.to_string()))?
        );
    } else {
        println!(
            "跨目录重复大文件（>= {} MB）：发现 {} 组，潜在冗余 {}",
            min_mb,
            report.groups.len(),
            human(report.total_wasted_bytes)
        );
        for g in &report.groups {
            println!(
                "  [{}] 单份 {} · {} 副本 · 冗余 {}",
                g.id,
                human(g.size_bytes),
                g.files.len(),
                human(g.wasted_bytes)
            );
            for f in &g.files {
                let tag = if f.is_recommended_keep { "推荐保留" } else { "冗余副本" };
                println!("    - ({tag}) {}", f.path);
            }
        }
    }
    Ok(())
}

fn cmd_locks(args: &[String]) -> Result<(), CliError> {
    let mut target: Option<String> = None;
    let mut as_json = false;
    for a in args {
        if a == "--json" {
            as_json = true;
        } else if !a.starts_with('-') {
            target = Some(a.clone());
        } else {
            return Err(CliError::usage(format!("locks 未知参数：{a}")));
        }
    }
    let path = target.ok_or_else(|| CliError::usage("用法：agentsweep locks <文件或目录路径> [--json]"))?;
    let procs = agentsweep_exec::locker::find_locking_processes(&path);
    let advice = agentsweep_exec::locker::format_lock_advice(&procs);
    if as_json {
        let payload = serde_json::json!({
            "path": path,
            "locking_processes": procs,
            "advice": advice,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|e| CliError::runtime(e.to_string()))?
        );
    } else if procs.is_empty() {
        println!("未检测到占用 `{path}` 的进程。");
    } else {
        println!("{advice}");
    }
    Ok(())
}

fn cmd_sentinel(args: &[String]) -> Result<(), CliError> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let mut min_free_gb: Option<f64> = None;
    let mut weekly_growth_gb: Option<f64> = None;
    let mut notify = false;
    let mut as_json = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--notify" => notify = true,
            "--json" => as_json = true,
            "--min-free-gb" => {
                let v = args.get(i + 1).ok_or_else(|| CliError::usage("--min-free-gb 需要数字"))?;
                min_free_gb = Some(v.parse().map_err(|_| CliError::usage(format!("无效数字：{v}")))?);
                i += 1;
            }
            "--weekly-growth-gb" => {
                let v = args.get(i + 1).ok_or_else(|| CliError::usage("--weekly-growth-gb 需要数字"))?;
                weekly_growth_gb = Some(v.parse().map_err(|_| CliError::usage(format!("无效数字：{v}")))?);
                i += 1;
            }
            other => return Err(CliError::usage(format!("sentinel 未知参数：{other}"))),
        }
        i += 1;
    }

    match sub {
        "status" => {
            let status = agentsweep_exec::sentinel::get_status(None);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&status).map_err(|e| CliError::runtime(e.to_string()))?
                );
            } else {
                println!(
                    "磁盘水位哨兵：{}（计划任务已注册：{}，低余量阈值 {:.1} GB，周增长阈值 {:.1} GB）",
                    if status.config.enabled { "已启用" } else { "已关闭" },
                    status.task_registered,
                    status.config.min_free_gb,
                    status.config.weekly_growth_gb
                );
            }
            Ok(())
        }
        "check" => {
            let mut cfg = agentsweep_exec::sentinel::load_state(None).config;
            if let Some(v) = min_free_gb {
                cfg.min_free_gb = v;
            }
            if let Some(v) = weekly_growth_gb {
                cfg.weekly_growth_gb = v;
            }
            let res = agentsweep_exec::sentinel::run_sentinel_check(Some(&cfg), notify, None)
                .map_err(CliError::runtime)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&res).map_err(|e| CliError::runtime(e.to_string()))?
                );
            } else if res.alerts.is_empty() {
                println!("所有固定卷水位正常（共体检 {} 卷）。", res.snapshots.len());
            } else {
                for a in &res.alerts {
                    println!("  [提醒] {}", a.detail);
                }
            }
            Ok(())
        }
        "enable" | "disable" => {
            let mut cfg = agentsweep_exec::sentinel::load_state(None).config;
            cfg.enabled = sub == "enable";
            if let Some(v) = min_free_gb {
                cfg.min_free_gb = v;
            }
            if let Some(v) = weekly_growth_gb {
                cfg.weekly_growth_gb = v;
            }
            let status = agentsweep_exec::sentinel::configure_sentinel(cfg, None, None)
                .map_err(CliError::runtime)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&status).map_err(|e| CliError::runtime(e.to_string()))?
                );
            } else {
                println!(
                    "磁盘水位哨兵已{}（计划任务状态：{}）",
                    if status.config.enabled { "启用" } else { "关闭" },
                    status.task_registered
                );
            }
            Ok(())
        }
        other => Err(CliError::usage(format!(
            "sentinel 子命令无效：{other}（支持 status|check|enable|disable）"
        ))),
    }
}

fn cmd_plugins(args: &[String]) -> Result<(), CliError> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let mut plugins_dir: Option<String> = None;
    let mut target_id: Option<String> = None;
    let mut as_json = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => as_json = true,
            "--plugins-dir" => {
                let v = args.get(i + 1).ok_or_else(|| CliError::usage("--plugins-dir 需要路径"))?;
                plugins_dir = Some(v.clone());
                i += 1;
            }
            other if !other.starts_with('-') => target_id = Some(other.to_string()),
            other => return Err(CliError::usage(format!("plugins 未知参数：{other}"))),
        }
        i += 1;
    }

    match sub {
        "list" => {
            let list = list_plugins(plugins_dir.as_deref());
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&list).map_err(|e| CliError::runtime(e.to_string()))?
                );
            } else if list.is_empty() {
                println!("未安装任何 L2 插件（plugin-api/v1）。");
            } else {
                for p in &list {
                    println!(
                        "  [{}] {} ({}) v{} — {}",
                        if p.enabled { "启用" } else { "停用" },
                        p.id,
                        p.api_version,
                        p.version,
                        p.name
                    );
                }
            }
            Ok(())
        }
        "enable" | "disable" => {
            let id = target_id.ok_or_else(|| CliError::usage("请提供插件 id"))?;
            let updated = toggle_plugin(plugins_dir.as_deref(), &id, sub == "enable")
                .map_err(CliError::runtime)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&updated).map_err(|e| CliError::runtime(e.to_string()))?
                );
            } else {
                println!(
                    "插件 `{}` 已{}",
                    updated.id,
                    if updated.enabled { "启用" } else { "停用" }
                );
            }
            Ok(())
        }
        "test" => {
            let id = target_id.ok_or_else(|| CliError::usage("请提供插件 id"))?;
            let mut cfg = ScanConfig::new(vec![".".to_string()]);
            cfg.plugins_dir = plugins_dir;
            let (things, audit) = test_single_plugin(&id, &cfg).map_err(CliError::runtime)?;
            if as_json {
                let payload = serde_json::json!({ "audit": audit, "things": things });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).map_err(|e| CliError::runtime(e.to_string()))?
                );
            } else {
                println!(
                    "试跑插件 `{}` [{}]（{} ms）：{}",
                    audit.id, audit.status, audit.elapsed_ms, audit.detail
                );
            }
            Ok(())
        }
        other => Err(CliError::usage(format!(
            "plugins 子命令无效：{other}（支持 list|enable|disable|test）"
        ))),
    }
}

fn print_report(report: &Report, diff: &agentsweep_exec::history::ScanDiff, secs: f64) {
    let totals = report.totals();
    println!();
    println!("  扫描根      {}", report.roots.join(", "));
    if report.scanned_dirs > 0 || report.scanned_files > 0 {
        println!(
            "  扫到        {} 文件 / {} 目录",
            report.scanned_files, report.scanned_dirs
        );
    }
    println!(
        "  物品        {} 个 / {} 项",
        totals.things, totals.items
    );
    println!(
        "  可腾出      {}   （预选 {}）",
        human(totals.reclaimable),
        human(totals.preselected)
    );
    if diff.prev_ts.is_some() && diff.delta_reclaimable != 0 {
        let sign = if diff.delta_reclaimable > 0 { "+" } else { "-" };
        println!(
            "  较上次变化  {}{}",
            sign,
            human(diff.delta_reclaimable.unsigned_abs())
        );
    }
    if !diff.top_risers.is_empty() {
        let summary: Vec<String> = diff
            .top_risers
            .iter()
            .take(3)
            .map(|r| format!("{} (+{})", r.title, human(r.delta_bytes.unsigned_abs())))
            .collect();
        println!("  近期增长    {}", summary.join(" · "));
    }

    if !report.issues.is_empty() {
        println!();
        println!("  降级记录：");
        for issue in report.issues.iter().take(5) {
            println!("    [{}] {} {}", issue.code, issue.path, issue.detail);
        }
    }

    if report.things.is_empty() {
        println!();
        println!("  没发现可清理的东西。");
        return;
    }

    for thing in &report.things {
        println!();
        let age = thing
            .age_days
            .map(|d| format!("{d:.0} 天前"))
            .unwrap_or_else(|| "?".to_string());
        // 只有指引的项，`reclaimable` 会是 0（不承诺能腾出多少）。
        // 但直接显示「可腾出 0 B」会让人以为目录是空的，所以补上实际体积。
        let headline = if thing.reclaimable() == 0 && thing.bytes > 0 {
            format!("占用 {}（无法确认能腾出多少）", human(thing.bytes))
        } else {
            format!("可腾出 {}", human(thing.reclaimable()))
        };
        println!(
            "  {}  [{:?}]  {}  · {} · {}",
            thing.title, thing.kind, headline, age, thing.activity_source
        );
        for item in &thing.items {
            let mark = if item.preselected { "[x]" } else { "[ ]" };
            let amount = if item.tier == agentsweep_core::Tier::Guide && item.bytes > 0 {
                format!("{}（占用）", human(item.bytes))
            } else {
                human(item.estimate)
            };
            println!(
                "      {} {:<28} {:>14}  {}",
                mark,
                truncate(&item.label, 28),
                amount,
                item.tier.title()
            );
            if let Some(restore) = &item.restore {
                println!("          恢复：{restore}");
            }
            for w in item.warnings.iter().take(2) {
                println!("          ! {w}");
            }
        }
    }

    println!();
    if totals.preselected > 0 {
        println!(
            "  预选 {} 项，合计 {}",
            report
                .things
                .iter()
                .flat_map(|t| &t.items)
                .filter(|i| i.preselected)
                .count(),
            human(totals.preselected)
        );
    } else {
        println!("  没有预选项：所有候选要么证据不足，要么近期改动过，要么不够大");
    }
    println!("  （扫描不会删除任何文件；要动手请用 --plan 出计划再 --apply）");
    println!();
    println!("  用时 {secs:.1}s");
}

fn print_plan_summary(plan: &Plan, path: &str, digest: &str) {
    println!();
    println!("  计划已写入   {path}");
    println!("  项目         {} 项，合计 {}", plan.items.len(), human(plan.total_estimate()));
    println!("  摘要         {digest}");
    println!();
    for item in plan.items.iter().take(10) {
        println!(
            "    {:<28} {:>10}  {}",
            truncate(&item.label, 28),
            human(item.estimate),
            item.reason
        );
    }
    println!();
    println!("  下一步：");
    println!("    agentsweep --apply {path} --digest {digest} ");
    println!("    先不加 --yes 看预演，确认后加 --yes 才真正执行");
}

fn do_apply(o: &Opts, path: &str) -> Result<(), CliError> {
    let (plan, actual) =
        load(std::path::Path::new(path)).map_err(|e| CliError::runtime(e.to_string()))?;

    // 不提供 --digest 时，用文件自身的摘要（方便本地试用），
    // 但会在输出里明说这一点——这削弱了"用户确认过"的语义。
    let (expected, self_blessed) = match &o.digest {
        Some(d) => (d.clone(), false),
        None => (actual.clone(), true),
    };

    if !verify(&expected, &actual) {
        return Err(CliError::usage(format!(
            "计划摘要不符（期望 {expected}，实际 {actual}），拒绝执行"
        )));
    }

    let opts = RunOptions {
        expected_digest: Some(expected),
        actual_digest: actual,
        max_age_hours: o.max_age,
        dry_run: !o.yes,
        only: if o.only.is_empty() {
            None
        } else {
            Some(o.only.clone())
        },
        now: agentsweep_fs::now(),
    };

    let run = execute(&plan, &opts);
    println!();
    if let Some(reason) = &run.batch_rejected {
        return Err(CliError::runtime(format!("整批拒绝：{reason}")));
    }
    if self_blessed {
        println!("  注意：没有提供 --digest，摘要取自文件本身。");
        println!("        这不等于你确认过计划内容，只是省了一次复制。");
        println!();
    }

    println!("  执行结果");
    println!(
        "  {} · 跳过 {} · 失败 {}",
        run.count(Status::Done),
        run.count(Status::Skipped),
        run.count(Status::Failed)
    );
    println!("  实际腾出 {}", human(run.freed()));
    println!();
    for outcome in &run.outcomes {
        let mark = match outcome.status {
            Status::Done => "✓",
            Status::Skipped => "·",
            Status::Failed => "✗",
        };
        println!(
            "    {mark} {:<28} {:>10}  {}",
            truncate(&outcome.label, 28),
            human(outcome.freed),
            outcome.message
        );
        for line in outcome.detail.lines().take(4) {
            println!("        {line}");
        }
    }
    if let Some(err) = &run.journal_error {
        println!();
        println!("  ⚠ 日志没写进去：{err}");
        println!("    这次执行**没有撤销线索**，请自己记住上面删了什么。");
    }
    println!();
    if opts.dry_run {
        println!("  这是预演，磁盘没有任何改动。确认无误后加 --yes。");
    } else {
        println!("  已执行。用 --journal 查看记录与撤销线索。");
        let failed = run.count(Status::Failed);
        if failed > 0 {
            return Err(CliError::partial(format!(
                "执行完成但有 {failed} 项失败（退出码 {EXIT_PARTIAL_FAILURE}）"
            )));
        }
    }
    Ok(())
}

fn print_journal(limit: usize) {
    let entries = agentsweep_exec::journal::read_recent(limit);
    if entries.is_empty() {
        println!("还没有执行记录。");
        return;
    }
    println!();
    println!("  最近 {} 条执行记录（新的在前）", entries.len());
    for e in &entries {
        println!(
            "    {:<19} {:<8} {:<28} {}",
            format_ts(e.ts),
            e.status,
            truncate(&e.label, 28),
            human(e.freed)
        );
    }
    let hints = agentsweep_exec::journal::undo_hints(&entries);
    if !hints.is_empty() {
        println!();
        println!("  撤销线索：");
        for h in hints.iter().take(6) {
            println!("    · {h}");
        }
    }
}

fn format_ts(ts: f64) -> String {
    // 不引 chrono：只要显示到秒，自己换算够用
    let secs = ts as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // 从 1970-01-01 起算的天数转日期（简化实现，只用于显示）
    let (y, mo, d) = civil_from_days(days);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02}")
}

/// Howard Hinnant 的 civil_from_days 算法。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn truncate(s: &str, width: usize) -> String {
    // 按字符数截断（中文一个字算一格在这里够用）
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= width {
        return s.to_string();
    }
    format!("{}…", chars[..width.saturating_sub(1)].iter().collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_from_days_epoch() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
    }

    #[test]
    fn civil_from_days_known_date() {
        // 2026-12-01
        assert_eq!(civil_from_days(20788), (2026, 12, 1));
    }

    #[test]
    fn truncate_respects_width() {
        assert_eq!(truncate("abc", 5), "abc");
        let long = truncate("abcdefghij", 5);
        assert_eq!(long.chars().count(), 5);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn parse_defaults_to_cwd() {
        let o = parse(&[]).unwrap();
        assert_eq!(o.roots, vec!["."]);
    }

    #[test]
    fn parse_collects_roots() {
        let o = parse(&["D:\\a".into(), "D:\\b".into()]).unwrap();
        assert_eq!(o.roots.len(), 2);
    }

    #[test]
    fn parse_flags() {
        let o = parse(&[
            "--caches".into(),
            "--models".into(),
            "--temp".into(),
            "--json".into(),
        ])
        .unwrap();
        assert!(o.caches);
        assert!(o.models);
        assert!(o.temp);
        assert!(o.as_json);
    }

    #[test]
    fn parse_select_splits_on_comma() {
        let o = parse(&["--select".into(), "a,b,c".into()]).unwrap();
        assert_eq!(o.select, vec!["a", "b", "c"]);
    }

    #[test]
    fn parse_journal_optional_value() {
        assert_eq!(parse(&["--journal".into()]).unwrap().journal, Some(20));
        assert_eq!(
            parse(&["--journal".into(), "5".into()]).unwrap().journal,
            Some(5)
        );
    }

    #[test]
    fn parse_unknown_flag_errors() {
        assert!(parse(&["--nope".into()]).is_err());
    }

    #[test]
    fn parse_missing_value_errors() {
        assert!(parse(&["--plan".into()]).is_err());
    }

    #[test]
    fn parse_max_age_requires_number() {
        assert!(parse(&["--max-age".into(), "abc".into()]).is_err());
        assert!((parse(&["--max-age".into(), "12".into()]).unwrap().max_age - 12.0).abs() < 1e-9);
    }

    #[test]
    fn report_json_contract_exposes_frozen_schema_version() {
        let report = Report::new(vec!["D:\\demo".into()], "@1".into());
        let v: serde_json::Value = serde_json::to_value(&report).unwrap();
        assert_eq!(v["schema"], Report::SCHEMA);
        assert_eq!(v["schema_version"], Report::SCHEMA_VERSION);
        assert!(v["things"].is_array());
        assert!(v["issues"].is_array());
    }

    #[test]
    fn parse_rules_dir_and_audit_rules_flags() {
        let o = parse(&[
            "--rules-dir".into(),
            "D:\\rules.d".into(),
            "--audit-rules".into(),
            "--json".into(),
        ])
        .unwrap();
        assert_eq!(o.custom_rules_dir.as_deref(), Some("D:\\rules.d"));
        assert!(o.audit_rules);
        assert!(o.as_json);
    }
}
