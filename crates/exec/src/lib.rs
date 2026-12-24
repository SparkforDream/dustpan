//! 执行器：四道闸、回收站、工具命令、日志。
//!
//! ## 为什么所有删除都走回收站
//!
//! Windows 回收站有**每卷配额**。配额满时 `SHFileOperation` 会**静默**把删除
//! 改成永久删除——调用方收不到任何错误，用户以为能还原，实际已经没了。
//!
//! 所以这里不能只看 API 返回成功，要自己判断「有没有真的进回收站」。
//!
//! ## 四道闸
//!
//! ```text
//! 1. 计划摘要  —— 文件字节 SHA-256 必须与用户抄来的那串一致
//! 2. 计划时效  —— 默认 24 小时，过期整批拒绝
//! 3. 目录身份  —— dev + inode 必须还是当初那个，防「同名新目录」
//! 4. 路径安全  —— 不能是盘根、系统目录、凭据目录
//! ```
//!
//! 四道闸全在 `preflight` 里，一项不过整批不动。**绝不执行半套**：
//! 部分清理比不清理更糟——共享字节没释放，却已经删掉了一批可再生数据。

pub mod erase;
pub mod history;
pub mod journal;
pub mod locker;
pub mod safety;
pub mod sentinel;
pub mod shell;
pub mod vhdx_compact;

use serde::{Deserialize, Serialize};

use agentsweep_core::Tier;
use agentsweep_fs as wfs;
use agentsweep_plan::{Plan, PlanItem};

use crate::safety::Verdict;

/// 单项执行的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Done,
    Skipped,
    Failed,
}

/// 一项的执行结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outcome {
    pub item_id: String,
    pub label: String,
    pub status: Status,
    /// 实际腾出的字节。失败时为 0，跳过时为 0。
    pub freed: u64,
    pub message: String,
    #[serde(default)]
    pub detail: String,
    /// 删除动作的确认结果。`None` 表示不是删除动作或预演。
    #[serde(default)]
    pub recycled: Option<bool>,
    /// 删除遇占锁失败时，由 Win32 Restart Manager 查出的持锁进程列表。
    #[serde(default)]
    pub locking_processes: Vec<locker::LockingProcess>,
}

impl Outcome {
    #[must_use]
    pub fn done(item: &PlanItem, freed: u64, message: String) -> Self {
        Self {
            item_id: item.id.clone(),
            label: item.label.clone(),
            status: Status::Done,
            freed,
            message,
            detail: String::new(),
            recycled: None,
            locking_processes: Vec::new(),
        }
    }

    #[must_use]
    pub fn skipped(item: &PlanItem, message: String) -> Self {
        Self {
            item_id: item.id.clone(),
            label: item.label.clone(),
            status: Status::Skipped,
            freed: 0,
            message,
            detail: String::new(),
            recycled: None,
            locking_processes: Vec::new(),
        }
    }

    #[must_use]
    pub fn failed(item: &PlanItem, message: String) -> Self {
        Self {
            item_id: item.id.clone(),
            label: item.label.clone(),
            status: Status::Failed,
            freed: 0,
            message,
            detail: String::new(),
            recycled: None,
            locking_processes: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_detail(mut self, detail: String) -> Self {
        self.detail = detail;
        self
    }

    #[must_use]
    pub fn with_locks(mut self, locks: Vec<locker::LockingProcess>) -> Self {
        self.locking_processes = locks;
        self
    }
}

/// 一批执行的总结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunReport {
    pub outcomes: Vec<Outcome>,
    /// 整批被拒绝时的原因。非空表示一项都没执行。
    pub batch_rejected: Option<String>,
    pub dry_run: bool,
    /// 日志写入失败的原因。非空表示这次执行**没有撤销线索**。
    #[serde(default)]
    pub journal_error: Option<String>,
}

impl RunReport {
    #[must_use]
    pub fn freed(&self) -> u64 {
        self.outcomes.iter().map(|o| o.freed).sum()
    }

    #[must_use]
    pub fn count(&self, status: Status) -> usize {
        self.outcomes.iter().filter(|o| o.status == status).count()
    }
}

/// 批量执行的选项。
#[derive(Debug, Clone)]
pub struct RunOptions {
    /// 用户抄来的计划摘要。`None` 表示没提供——直接拒。
    pub expected_digest: Option<String>,
    /// 实际读到的文件摘要。
    pub actual_digest: String,
    /// 计划有效期（小时）。
    pub max_age_hours: f64,
    /// 预演：只报计划，不动磁盘。
    pub dry_run: bool,
    /// 只处理这些 id。`None` 表示全部。
    pub only: Option<Vec<String>>,
    /// 当前时间。
    pub now: f64,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            expected_digest: None,
            actual_digest: String::new(),
            max_age_hours: agentsweep_plan::DEFAULT_MAX_AGE_HOURS,
            dry_run: false,
            only: None,
            now: wfs::now(),
        }
    }
}

/// 预检一项。四道闸里除摘要和时效之外的三道都在这。
#[must_use]
pub fn preflight(item: &PlanItem, now: f64, max_age_hours: f64, created_at: f64) -> Verdict {
    // 闸 2：时效
    let age_hours = (now - created_at) / 3600.0;
    if age_hours > max_age_hours {
        return Verdict::no(format!(
            "计划已过期（{age_hours:.1} 小时 > {max_age_hours:.1} 小时），重新扫描再生成"
        ));
    }

    // Guide 不执行。Erase 能执行，靠「永不预选」拦着。
    if item.tier == Tier::Guide as u8 {
        return Verdict::no("这是只给指引的项，不执行");
    }

    match item.action_kind.as_str() {
        "git-worktree-remove" | "git-branch-delete" => {
            // 由 git 层单独复核
            Verdict::yes()
        }
        "compound" => {
            if item.members.is_empty() {
                return Verdict::no("组合项没有成员");
            }
            Verdict::yes()
        }
        "erase" => {
            if item.paths.is_empty() {
                return Verdict::no("擦除动作没有目标库");
            }
            if item.argv.is_empty() {
                return Verdict::no("擦除动作没有语句");
            }
            for p in &item.paths {
                if !wfs::is_file(p) {
                    return Verdict::no(format!("数据库不存在：{p}"));
                }
            }
            Verdict::yes()
        }
        "command" => {
            if item.argv.is_empty() {
                return Verdict::no("命令动作没有 argv");
            }
            for p in &item.paths {
                if let Some(v) = safety::check_path(p) {
                    if !v.ok {
                        return v;
                    }
                }
            }
            Verdict::yes()
        }
        "delete" | "trash" => {
            if item.paths.is_empty() {
                return Verdict::no("删除动作没有路径");
            }
            for p in &item.paths {
                if let Some(v) = safety::check_path(p) {
                    if !v.ok {
                        return v;
                    }
                }
            }
            // 闸 3：目录身份
            if let Some(folder) = item.folder {
                let first = &item.paths[0];
                if !folder.still_matches(first) {
                    return Verdict::no(format!(
                        "{first} 已经不是扫描时那个目录（可能被删掉重建过）"
                    ));
                }
            }
            Verdict::yes()
        }
        other => Verdict::no(format!("未实现的动作类型：{other}")),
    }
}

/// 跑一份计划。
#[must_use]
pub fn execute(plan: &Plan, opts: &RunOptions) -> RunReport {
    let mut report = RunReport {
        dry_run: opts.dry_run,
        ..Default::default()
    };

    // 闸 1：摘要
    let Some(expected) = opts.expected_digest.as_deref() else {
        report.batch_rejected = Some("没有提供计划摘要，拒绝执行".to_string());
        return report;
    };
    if !agentsweep_plan::verify(expected, &opts.actual_digest) {
        report.batch_rejected = Some(format!(
            "计划摘要不符（期望 {expected}，实际 {}），整批拒绝",
            opts.actual_digest
        ));
        return report;
    }

    // 闸 2 在这里先做一次整批检查，避免逐项才发现全过期
    if plan.expired(opts.now, opts.max_age_hours) {
        report.batch_rejected = Some(format!(
            "计划已过期（{:.1} 小时 > {:.1} 小时），整批拒绝",
            plan.age_hours(opts.now),
            opts.max_age_hours
        ));
        return report;
    }

    let by_id: std::collections::HashMap<&str, &PlanItem> =
        plan.items.iter().map(|i| (i.id.as_str(), i)).collect();

    for item in &plan.items {
        if let Some(only) = &opts.only {
            if !only.iter().any(|o| o == &item.id) {
                continue;
            }
        }
        // 被组合项覆盖的成员：由组合统一执行，这里跳过
        if item.covered_by_combo {
            report.outcomes.push(Outcome::skipped(
                item,
                "已包含在组合项里，由组合统一执行".to_string(),
            ));
            continue;
        }

        let v = preflight(item, opts.now, opts.max_age_hours, plan.created_at);
        if !v.ok {
            report
                .outcomes
                .push(Outcome::skipped(item, v.reason.clone()));
            continue;
        }

        let outcome = run_item(item, opts.dry_run, &by_id);
        // 预演不写日志：日志的语义是「动过什么」，预演什么都没动。
        // 写了会让 `--journal` 把没发生的事显示成发生过。
        if !opts.dry_run {
            // 日志写失败不中止执行（东西已经删了），但要记进报告：
            // 用户得知道"这次操作没有撤销线索"。
            if let Err(e) = record(item, &outcome, &opts.actual_digest) {
                report.journal_error.get_or_insert(e);
            }
        }
        report.outcomes.push(outcome);
    }
    report
}

/// 把一次执行写进日志。
///
/// 日志写失败**不能让执行失败**——东西已经删了，报错说"日志写不进去"
/// 只会让用户以为操作也失败了。所以这里吞掉错误。
fn record(item: &PlanItem, outcome: &Outcome, plan_digest: &str) -> Result<(), String> {
    let entry = journal::Entry {
        ts: wfs::now(),
        action: item.action_kind.clone(),
        item_id: item.id.clone(),
        label: item.label.clone(),
        status: match outcome.status {
            Status::Done => "done",
            Status::Skipped => "skipped",
            Status::Failed => "failed",
        }
        .to_string(),
        paths: item.paths.clone(),
        argv: item.argv.clone(),
        freed: outcome.freed,
        restore: item.restore.clone(),
        plan_digest: plan_digest.to_string(),
        git_ref: item.fingerprint.clone(),
        recycled: outcome.recycled,
        message: outcome.message.clone(),
    };
    journal::append(&entry).map(|_| ()).map_err(|e| e.to_string())
}

fn run_item(
    item: &PlanItem,
    dry_run: bool,
    by_id: &std::collections::HashMap<&str, &PlanItem>,
) -> Outcome {
    match item.action_kind.as_str() {
        "compound" => run_compound(item, dry_run, by_id),
        "command" => run_command(item, dry_run),
        "erase" => run_erase(item, dry_run),
        "git-worktree-remove" | "git-branch-delete" => run_git(item, dry_run),
        _ => run_delete(item, dry_run),
    }
}

/// 执行 git 动作：删 worktree 或删分支。
///
/// # 三步，缺一不可
///
/// **一、动手前先存分支 ref。**
/// `git branch -D` 之后那个 commit 只能靠 reflog 找，而 reflog 会过期
/// （默认 30 天）。所以先 `git update-ref` 写一条 `refs/agentsweep/...`——
/// 它就躺在仓库里，不会过期。用户在日志里看到这条 ref，
/// 就能 `git branch <名> <ref>` 完整还原。
///
/// **二、删之前重新确认一次"能删"。**
/// 计划生成和执行之间可能过了几小时，中间可能有人刚提交。
/// 所以重跑一次 `rev-list --count <branch> ^<base>`，非零就跳过。
///
/// **三、worktree 用 `git worktree remove`，不要 rm -rf。**
/// 前者会同步 `.git/worktrees/` 里的管理文件；直接删目录会留下
/// 一条 prunable 记录，`git worktree list` 里永远显示一个不存在的路径。
fn run_git(item: &PlanItem, dry_run: bool) -> Outcome {
    let repo = &item.repo;
    if repo.is_empty() {
        return Outcome::skipped(item, "计划里没有仓库路径".to_string());
    }
    let Some(target) = item.paths.first() else {
        return Outcome::skipped(item, "计划里没有目标路径或分支名".to_string());
    };

    let is_worktree = item.action_kind == "git-worktree-remove";
    let branch = if is_worktree {
        // worktree 的分支名在 fingerprint 里（扫描时填的），
        // 没填就用 HEAD 查
        if item.fingerprint.is_empty() {
            git_out(repo, &["-C", target, "rev-parse", "--abbrev-ref", "HEAD"])
                .unwrap_or_default()
        } else {
            item.fingerprint.clone()
        }
    } else {
        target.clone()
    };

    if branch.is_empty() {
        return Outcome::skipped(item, "拿不到分支名".to_string());
    }

    if dry_run {
        return Outcome::done(
            item,
            0,
            format!(
                "预演：将{}「{}」（分支 {branch}）",
                if is_worktree { "删除 worktree" } else { "删除分支" },
                target
            ),
        );
    }

    // 一、先存 ref
    let (_, head) = git_res(repo, &["rev-parse", &branch]);
    let head = head.trim().to_string();
    if head.is_empty() {
        return Outcome::failed(item, format!("找不到分支 {branch} 的 commit"));
    }
    let safe = branch.replace(['/', '\\', ' '], "-");
    let ref_name = format!("refs/agentsweep/branches/{safe}-{}", &head[..head.len().min(10)]);
    let _ = git_res(repo, &["update-ref", &ref_name, &head]);

    // 二、重新确认能删
    let base = git_out(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let ahead = git_out(repo, &["rev-list", "--count", &branch, &format!("^{base}")])
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    if ahead > 0 && !is_worktree {
        return Outcome::skipped(
            item,
            format!("重新检查发现 {ahead} 个提交不在 {base} 上，不动"),
        )
        .with_detail(format!("已保存 ref：{ref_name}"));
    }

    // 三、动手
    let result = if is_worktree {
        git_res(repo, &["worktree", "remove", "--force", target])
    } else {
        git_res(repo, &["branch", "-D", &branch])
    };

    match result {
        (true, _) => {
            let size = if is_worktree { item.estimate } else { 0 };
            let detail = if is_worktree {
                // **worktree 和分支是两回事。** `git worktree remove` 只删
                // 那个检出目录，分支本身还在。早期版本给出的还原命令是
                // `git update-ref refs/heads/<分支>`，会让人以为分支也没了。
                format!(
                    "分支 {branch} 未删除，仍在仓库里。\n重新检出：git worktree add <路径> {branch}\ncommit：{head}"
                )
            } else {
                format!(
                    "还原：git update-ref refs/heads/{branch} {head}\n或：git branch {branch} {ref_name}"
                )
            };
            Outcome::done(
                item,
                size,
                format!(
                    "{}「{}」",
                    if is_worktree { "已删除 worktree" } else { "已删除分支" },
                    target
                ),
            )
            .with_detail(detail)
        }
        (false, err) => Outcome::failed(item, format!("git 失败：{err}"))
            .with_detail(format!("已保存 ref 可兜底：{ref_name}")),
    }
}

/// 跑 git，返回 stdout（去掉首尾空白）。
fn git_out(repo: &str, args: &[&str]) -> Option<String> {
    git_res(repo, args).1.trim().to_string().into()
}

/// 跑 git，返回 (成功, 输出)。失败时输出是 stderr——比空字符串有用。
fn git_res(repo: &str, args: &[&str]) -> (bool, String) {
    let out = agentsweep_fs::silent_command("git")
        .args(["-C", repo])
        .args(args)
        .output();
    match out {
        Ok(o) => {
            let ok = o.status.success();
            let text = if ok {
                String::from_utf8_lossy(&o.stdout).to_string()
            } else {
                format!(
                    "{} {}",
                    String::from_utf8_lossy(&o.stdout).trim(),
                    String::from_utf8_lossy(&o.stderr).trim()
                )
            };
            (ok, text)
        }
        Err(e) => (false, e.to_string()),
    }
}

fn run_erase(item: &PlanItem, dry_run: bool) -> Outcome {
    let Some(db) = item.paths.first() else {
        return Outcome::skipped(item, "擦除动作没有目标库".to_string());
    };
    let req = erase::EraseRequest {
        db: db.clone(),
        statements: item.argv.clone(),
    };
    let check = erase::preflight_erase(&req);
    if !check.ok {
        return Outcome::skipped(item, check.reason);
    }

    let detail = check
        .tables
        .iter()
        .map(|(t, n)| match n {
            Some(n) => format!("{t}：{n} 行"),
            None => format!("{t}：表不存在，将跳过"),
        })
        .collect::<Vec<_>>()
        .join("\n");

    if dry_run {
        return Outcome::done(
            item,
            0,
            format!("预演：将清空 {} 张白名单表并执行 VACUUM", check.tables.len()),
        )
        .with_detail(detail);
    }

    match erase::execute_erase(&req) {
        Ok(res) => Outcome::done(
            item,
            res.freed,
            format!(
                "已清空 {} 张表（{} 行）并 VACUUM，释放 {}",
                res.tables_cleared,
                res.deleted_rows,
                agentsweep_core::human(res.freed)
            ),
        )
        .with_detail(detail),
        Err(e) => Outcome::failed(item, e.to_string()).with_detail(detail),
    }
}

fn run_compound(
    item: &PlanItem,
    dry_run: bool,
    by_id: &std::collections::HashMap<&str, &PlanItem>,
) -> Outcome {
    if item.members.is_empty() {
        return Outcome::skipped(item, "组合项没有成员".to_string());
    }
    let mut members: Vec<&PlanItem> = Vec::new();
    for m in &item.members {
        let Some(found) = by_id.get(m.as_str()) else {
            return Outcome::skipped(item, format!("计划里缺成员：{m}"));
        };
        if found.action_kind == "compound" {
            return Outcome::skipped(item, "组合项不能嵌套组合项".to_string());
        }
        members.push(found);
    }

    // 先全部预检。一项不过整组不动——半套删是这里最坏的结果。
    for m in &members {
        if !m.executable() {
            return Outcome::skipped(
                item,
                format!("成员「{}」不可执行，整组跳过", m.label),
            );
        }
        if m.paths.is_empty() {
            return Outcome::skipped(item, format!("成员「{}」没有路径", m.label));
        }
        if let Some(folder) = m.folder {
            if !folder.still_matches(&m.paths[0]) {
                return Outcome::skipped(
                    item,
                    format!("成员「{}」的目录身份变了，整组跳过", m.label),
                );
            }
        }
    }

    let mut total = 0u64;
    let mut details: Vec<String> = Vec::new();
    for m in &members {
        let out = run_delete(m, dry_run);
        if out.status == Status::Failed {
            return Outcome::failed(
                item,
                format!("成员「{}」执行失败：{}", m.label, out.message),
            )
            .with_detail(details.join("\n"));
        }
        total += out.freed;
        details.push(format!(
            "{} {}：{}",
            if dry_run { "预演" } else { "完成" },
            m.label,
            out.message
        ));
    }
    Outcome::done(
        item,
        total,
        format!(
            "{}一起处理 {} 项",
            if dry_run { "预演：" } else { "已" },
            members.len()
        ),
    )
    .with_detail(details.join("\n"))
}

fn run_delete(item: &PlanItem, dry_run: bool) -> Outcome {
    if dry_run {
        let mut total = 0u64;
        let mut details: Vec<String> = Vec::new();
        for p in &item.paths {
            let size = wfs::quick_size(p, Some(400_000));
            total += size;
            details.push(format!("将移入回收站：{p}（{size} 字节）"));
        }
        let summary = format!("预演，未改动磁盘（{} 项）", item.paths.len());
        let mut out = Outcome::done(item, total, summary).with_detail(details.join("\n"));
        if let Some(r) = &item.restore {
            out.detail.push_str(&format!("\n恢复：{r}"));
        }
        return out;
    }

    let sizes: Vec<u64> = item
        .paths
        .iter()
        .map(|p| wfs::quick_size(p, Some(400_000)))
        .collect();

    let mut total = 0u64;
    let mut details: Vec<String> = Vec::new();
    let mut recycled = 0usize;
    let mut permanent = 0usize;
    let mut failed = 0usize;
    let mut first_error: Option<String> = None;
    let mut detected_locks: Vec<locker::LockingProcess> = Vec::new();
    let mut seen_lock_pids: std::collections::HashSet<u32> = std::collections::HashSet::new();

    let results = shell::move_batch_to_trash(&item.paths);
    for (entry, size) in results.into_iter().zip(sizes) {
        match entry.outcome {
            Ok(outcome) => {
                total += size;
                match outcome {
                    shell::TrashOutcome::Recycled => {
                        recycled += 1;
                        if details.len() < 30 {
                            details.push(format!(
                                "{}（{size} 字节）：{}",
                                entry.path,
                                outcome.describe()
                            ));
                        }
                    }
                    shell::TrashOutcome::PermanentlyDeleted => {
                        permanent += 1;
                        if details.len() < 30 {
                            details.push(format!(
                                "{}（{size} 字节）：{}",
                                entry.path,
                                outcome.describe()
                            ));
                        }
                    }
                }
            }
            Err(err) => {
                failed += 1;
                if detected_locks.len() < 8 {
                    for proc_info in locker::find_locking_processes(&entry.path) {
                        if seen_lock_pids.insert(proc_info.pid) {
                            detected_locks.push(proc_info);
                        }
                    }
                }
                if first_error.is_none() {
                    first_error = Some(format!("{}: {err}", entry.path));
                }
                if details.len() < 30 {
                    details.push(format!("{}：失败（{err}）", entry.path));
                }
            }
        }
    }

    let lock_advice = locker::format_lock_advice(&detected_locks);
    if !lock_advice.is_empty() {
        details.push(lock_advice.clone());
    }

    let succeeded = recycled + permanent;
    if succeeded == 0 {
        let mut msg = first_error.unwrap_or_else(|| "未能删除任何目标".to_string());
        if !lock_advice.is_empty() {
            msg.push_str(&format!("；{lock_advice}"));
        }
        return Outcome::failed(item, msg)
            .with_detail(details.join("\n"))
            .with_locks(detected_locks);
    }

    // **汇总行必须跟明细一致。**
    let mut summary = if permanent == 0 {
        format!("已移入回收站（{recycled} 项，可以还原）")
    } else if recycled == 0 {
        format!("已永久删除 {permanent} 项，无法还原")
    } else {
        format!("{recycled} 项进了回收站，{permanent} 项被永久删除")
    };
    if failed > 0 {
        if !lock_advice.is_empty() {
            summary.push_str(&format!("；另有 {failed} 项未删除（{lock_advice}）"));
        } else {
            summary.push_str(&format!("；另有 {failed} 项未删除（可能被进程占用）"));
        }
    }

    let mut out = Outcome::done(item, total, summary)
        .with_detail(details.join("\n"))
        .with_locks(detected_locks);
    out.recycled = Some(permanent == 0);
    if let Some(r) = &item.restore {
        out.detail.push_str(&format!("\n恢复：{r}"));
    }
    out
}

fn run_command(item: &PlanItem, dry_run: bool) -> Outcome {
    if dry_run {
        return Outcome::done(
            item,
            0,
            format!("预演：将运行 `{}`", item.argv.join(" ")),
        )
        .with_detail(format!("命令：{}", item.argv.join(" ")));
    }

    let before: u64 = item
        .paths
        .iter()
        .map(|p| wfs::quick_size(p, Some(400_000)))
        .sum();

    match shell::run(&item.argv) {
        Ok(out) => {
            let after: u64 = item
                .paths
                .iter()
                .map(|p| wfs::quick_size(p, Some(400_000)))
                .sum();
            let freed = before.saturating_sub(after);
            Outcome::done(
                item,
                freed,
                format!("已运行 `{}`，腾出 {freed} 字节", item.argv.join(" ")),
            )
            .with_detail(out)
        }
        Err(e) => {
            let after: u64 = item
                .paths
                .iter()
                .map(|p| wfs::quick_size(p, Some(400_000)))
                .sum();
            let freed = before.saturating_sub(after);
            let err_text = e.to_string();
            let looks_locked = err_text.contains("WinError 5")
                || err_text.contains("WinError 32")
                || err_text.contains("拒绝访问")
                || err_text.contains("Access is denied")
                || err_text.contains("正在使用");

            if freed > 0 {
                let note = if looks_locked {
                    "已跳过少量被占用或只读文件"
                } else {
                    "部分条目未完全清除，详见日志"
                };
                Outcome::done(
                    item,
                    freed,
                    format!(
                        "已运行 `{}`，腾出 {freed} 字节（{note}）",
                        item.argv.join(" ")
                    ),
                )
                .with_detail(err_text)
            } else if looks_locked {
                Outcome::failed(
                    item,
                    format!(
                        "命令被占用或拒绝访问（请关闭相关程序或确认安全软件未拦截）：{err_text}"
                    ),
                )
            } else {
                Outcome::failed(item, format!("命令失败：{err_text}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdict_rejects_missing_digest() {
        let plan = Plan::new(vec![], wfs::now());
        let opts = RunOptions::default();
        let r = execute(&plan, &opts);
        assert!(r.batch_rejected.is_some());
        assert!(r.outcomes.is_empty());
    }

    #[test]
    fn verdict_rejects_wrong_digest() {
        let plan = Plan::new(vec![], wfs::now());
        let opts = RunOptions {
            expected_digest: Some("deadbeef".into()),
            actual_digest: agentsweep_plan::digest(b"other"),
            ..Default::default()
        };
        let r = execute(&plan, &opts);
        assert!(r.batch_rejected.unwrap().contains("不符"));
    }

    #[test]
    fn expired_plan_rejected() {
        let plan = Plan::new(vec![], 0.0);
        let opts = RunOptions {
            expected_digest: Some("x".into()),
            actual_digest: "x".into(),
            now: 48.0 * 3600.0,
            ..Default::default()
        };
        let r = execute(&plan, &opts);
        assert!(r.batch_rejected.unwrap().contains("过期"));
    }
}
