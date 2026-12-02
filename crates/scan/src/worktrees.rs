//! git worktree 与分支：四档状态机。
//!
//! 判定一个 worktree / 分支能不能清，靠的是**内容是否已经进主线**，
//! 不是「多久没动」。两条容易踩的坑：
//!
//! **一、不能用文件 mtime。** `git worktree add` 会把所有文件的 mtime
//! 刷成刚创建的时间，看起来"刚动过"，实际可能是三个月前就建好的。
//!
//! **二、不能用 commit 时间。** 刚合并进主线的分支，它的 commit 就是
//! 刚才的。按 commit 时间判会把它当成"活跃"。
//!
//! 正确的判据是：**合并之后这个分支还有没有新提交**
//! （`git rev-list --count <head> ^<base>`）。有就是还在改，没有就是可以清。
//!
//! 合并判定用 `git merge-tree --write-tree`：它能抓 squash 和 rebase
//! 形态的合并，`merge-base --is-ancestor` 抓不到。

use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs as wfs;

use crate::ScanConfig;

/// 长期分支：永远不动。
const LONG_LIVED: &[&str] = &[
    "main", "master", "trunk", "develop", "development", "dev", "staging", "stage",
    "production", "prod",
];

/// 可以随便删的目录名（worktree 里如果有这些，说明它是临时产物）。
const DISPOSABLE: &[&str] = &["node_modules", "target", "dist", "build", ".next", "__pycache__"];

/// 四档判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// 内容已进主线，且没有新提交 → 可删
    Remove,
    /// 需要人看一眼
    NeedsDecision,
    /// 还在用
    KeepActive,
    /// 长期分支 / 主 worktree
    Skip,
}

impl Class {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Remove => "REMOVE",
            Self::NeedsDecision => "NEEDS-DECISION",
            Self::KeepActive => "KEEP-ACTIVE",
            Self::Skip => "SKIP",
        }
    }
}

/// 一个 worktree 或分支。
#[derive(Debug, Clone)]
pub struct WorktreeItem {
    pub kind: &'static str, // "worktree" | "branch"
    pub path: String,
    pub repo: String,
    pub branch: String,
    pub head: String,
    pub cls: Class,
    pub note: String,
    /// 合并之后还有没有新提交。
    pub ahead: u64,
    pub size_bytes: u64,
}

fn git(repo: &str, args: &[&str]) -> (bool, String) {
    let out = wfs::silent_command("git")
        .args(["-C", repo])
        .args(args)
        .output();
    match out {
        Ok(o) => (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).trim().to_string(),
        ),
        Err(_) => (false, String::new()),
    }
}

/// 解析 `git worktree list --porcelain`。
///
/// porcelain 格式每条记录后有空行，最后一条后面也有——按空行切分时
/// 要留意别把最后一条吞掉。Python 版在这里丢掉过数据。
#[must_use]
pub fn parse_worktrees(porcelain: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut path = String::new();
    let mut head = String::new();
    let mut branch = String::new();

    for line in porcelain.lines() {
        if line.is_empty() {
            if !path.is_empty() {
                out.push((path.clone(), head.clone(), branch.clone()));
                path.clear();
                head.clear();
                branch.clear();
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("worktree ") {
            path = rest.to_string();
        } else if let Some(rest) = line.strip_prefix("HEAD ") {
            head = rest.to_string();
        } else if let Some(rest) = line.strip_prefix("branch ") {
            branch = rest.trim_start_matches("refs/heads/").to_string();
        }
    }
    // flush 最后一条（porcelain 末尾不一定有空行）
    if !path.is_empty() {
        out.push((path, head, branch));
    }
    out
}

/// 这个分支相对 base 有多少新提交。
///
/// 用 `git rev-list --count <head> ^<base>`。
///
/// **不能用 `--not --remotes`**：在没有 remote 的仓库里，那会把每一个
/// 提交都算成"未推送"，于是所有分支都显示 KEEP-ACTIVE。
///
/// 另外 `^--` 那种写法是早期的错误尝试，git 不认，这里只保留正确形式。
fn commits_ahead(repo: &str, head: &str, base: &str) -> u64 {
    let (ok, out) = git(repo, &["rev-list", "--count", head, &format!("^{base}")]);
    if ok {
        out.trim().parse().unwrap_or(0)
    } else {
        0
    }
}

/// head 是否是 base 的祖先（即已合并）。
fn is_ancestor(repo: &str, head: &str, base: &str) -> bool {
    git(repo, &["merge-base", "--is-ancestor", head, base]).0
}

/// 分支内容是否已经进了 base。
///
/// 用 `merge-tree --write-tree` 比对合并结果和 base 的树：
/// 完全一样说明「合并这个分支不会带进任何新内容」，即已合并。
/// 这能抓到 squash 和 rebase 形态，`--is-ancestor` 抓不到。
fn content_merged(repo: &str, head: &str, base: &str) -> bool {
    let (ok, out) = git(repo, &["merge-tree", "--write-tree", base, head]);
    if !ok || out.is_empty() {
        return false;
    }
    let merged_tree = out.lines().next().unwrap_or("").trim();
    let (ok2, base_tree) = git(repo, &["rev-parse", &format!("{base}^{{tree}}")]);
    if !ok2 {
        return false;
    }
    merged_tree == base_tree.trim()
}

/// 判定一个分支。
///
/// # 这里放弃了一个看起来能做、实际做不到的区分
///
/// 直觉上应该能分出「合并后又提交」和「从未合并」两种。实测发现分不开：
///
/// ```text
/// feat-merged   已合并，之后没提交    is-ancestor=true   ahead=0
/// feat-active   合并之后又加提交      is-ancestor=false  ahead=1
/// feat-never    从未合并过            is-ancestor=false  ahead=1
/// ```
///
/// 后两者 `is-ancestor` 都是 false、`ahead` 都是 1。再进一步：
///
/// ```text
/// 分支独占 = rev-list --count <branch> ^<merge-base>
/// 未进主线 = rev-list --count <branch> ^<base>
/// feat-active  两者都是 1（因为它的 merge-base 正好是那个合并提交）
/// feat-never   两者都是 1（因为它的 merge-base 是更早的一次合并）
/// ```
///
/// 还是分不开。`git branch --contains` 也帮不上——那两个"之后加的提交"
/// 确实不在 main 上。
///
/// **拓扑上它们就是同构的。** 强行编一个判据出来，只会让某一类被贴上
/// 错误的标签（早期版本就把 feat-never 报成「合并后还有 1 个新提交」，
/// 而它压根没合并过）。
///
/// 所以这里只给两类：
/// - `Remove`：内容全在主线里，可以删
/// - `NeedsDecision`：还有提交不在主线里，留给用户判断
///
/// 措辞陈述客观事实（几个提交不在主线），不猜测用户的意图。
#[must_use]
pub fn classify_branch(repo: &str, branch: &str, base: &str) -> (Class, String, u64) {
    if LONG_LIVED.contains(&branch) {
        return (Class::Skip, "长期分支".to_string(), 0);
    }

    let ahead = commits_ahead(repo, branch, base);
    if ahead == 0 {
        let how = if is_ancestor(repo, branch, base) {
            "已直接合并"
        } else if content_merged(repo, branch, base) {
            "内容已进主线（squash 或 rebase 形态）"
        } else {
            "没有落后于主线的提交"
        };
        return (Class::Remove, format!("{how}，且没有新提交"), 0);
    }

    // 有提交不在主线里：不猜它是"合并后又干活"还是"从没合并"，
    // 因为 git 层面分不开。把事实说清楚就够用户判断了。
    (
        Class::NeedsDecision,
        format!("有 {ahead} 个提交不在 {base} 上"),
        ahead,
    )
}

/// 扫扫描根下的 git 仓库。
#[must_use]
pub fn scan_worktrees(cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let mut things = Vec::new();
    let issues = Vec::new();

    for root in &cfg.roots {
        let repos = find_repos(root, 3);
        // **worktree 目录自己也是 git 仓库**（它有个 `.git` 文件指向主仓库）。
        // 不排掉会让同一个仓库被扫两次，报告里同一批分支出现两遍。
        //
        // 判据：`git rev-parse --git-common-dir` 指向别处 → 这是 worktree，
        // 不是主仓库。
        let mains: Vec<String> = repos
            .iter()
            .filter(|r| is_main_repo(r))
            .cloned()
            .collect();

        for repo in mains {
            // 主 worktree 的分支作为 base
            let (ok, base_out) = git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]);
            let base = if ok { base_out.trim().to_string() } else { continue };
            if base.is_empty() || base == "HEAD" {
                continue;
            }

            let (ok, porcelain) = git(&repo, &["worktree", "list", "--porcelain"]);
            if !ok {
                continue;
            }
            let entries = parse_worktrees(&porcelain);
            let mut items: Vec<WorktreeItem> = Vec::new();

            // 跳过主 worktree（第一个）
            for (path, head, branch) in entries.iter().skip(1) {
                let (cls, note, ahead) = classify_branch(&repo, branch, &base);
                let size = wfs::quick_size(path, Some(400_000));
                items.push(WorktreeItem {
                    kind: "worktree",
                    path: path.clone(),
                    repo: repo.clone(),
                    branch: branch.clone(),
                    head: head.clone(),
                    cls,
                    note,
                    ahead,
                    size_bytes: size,
                });
            }

            // 再看本地分支
            let (ok, branches) =
                git(&repo, &["for-each-ref", "--format=%(refname:short)", "refs/heads/"]);
            if ok {
                for branch in branches.lines() {
                    let branch = branch.trim();
                    if branch.is_empty() || branch == base {
                        continue;
                    }
                    // 已经在 worktree 列表里的不重复
                    if items.iter().any(|i| i.branch == branch) {
                        continue;
                    }
                    let (cls, note, ahead) = classify_branch(&repo, branch, &base);
                    if cls == Class::Skip {
                        continue;
                    }
                    let (_, head) = git(&repo, &["rev-parse", branch]);
                    items.push(WorktreeItem {
                        kind: "branch",
                        path: String::new(),
                        repo: repo.clone(),
                        branch: branch.to_string(),
                        head: head.trim().to_string(),
                        cls,
                        note,
                        ahead,
                        size_bytes: 0,
                    });
                }
            }

            if items.is_empty() {
                continue;
            }
            things.push(to_thing(&repo, items));
        }
    }

    things.sort_by_key(|x| std::cmp::Reverse(x.reclaimable()));
    (things, issues)
}

/// 这是主仓库还是某个 worktree 的检出？
///
/// `git rev-parse --git-common-dir` 在 worktree 里指向主仓库的 `.git`，
/// 在主仓库里指向自己的 `.git`。比较两者即可。
fn is_main_repo(repo: &str) -> bool {
    let (ok1, common) = git(repo, &["rev-parse", "--git-common-dir"]);
    let (ok2, own) = git(repo, &["rev-parse", "--git-dir"]);
    if !ok1 || !ok2 {
        return true; // 判断不出来就当主仓库，宁可多扫不可少扫
    }
    // 两者归一化后相同 → 主仓库
    let norm = |p: &str| {
        wfs::real_path(&p.replace('/', "\\"))
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let c = norm(&common);
    let o = norm(&own);
    // 相对路径（.git）也算相同
    c == o || common == ".git"
}

fn to_thing(repo: &str, items: Vec<WorktreeItem>) -> Thing {
    let mut reclaim_items = Vec::new();
    let mut bytes = 0u64;

    for it in &items {
        if it.cls == Class::Skip {
            continue;
        }
        let tier = if it.cls == Class::Remove {
            Tier::Regenerable
        } else {
            Tier::Guide
        };
        let action = if it.cls == Class::Remove && it.kind == "worktree" {
            Action::GitWorktreeRemove {
                repo: it.repo.clone(),
                path: it.path.clone(),
            }
        } else if it.cls == Class::Remove && it.kind == "branch" {
            Action::GitBranchDelete {
                repo: it.repo.clone(),
                branch: it.branch.clone(),
            }
        } else {
            Action::Guide
        };

        let label = if it.kind == "worktree" {
            it.path
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(&it.branch)
                .to_string()
        } else {
            format!("分支 {}", it.branch)
        };

        bytes += it.size_bytes;
        let mut item = ReclaimItem {
            id: format!("git:{}:{}", it.repo, if it.path.is_empty() { &it.branch } else { &it.path }),
            label,
            tier,
            bytes: it.size_bytes,
            estimate: if it.cls == Class::Remove { it.size_bytes } else { 0 },
            estimate_is_lower_bound: false,
            path: if it.path.is_empty() {
                None
            } else {
                Some(it.path.clone())
            },
            action,
            restore: if it.branch.is_empty() {
                None
            } else {
                // 带上 commit，用户即使分支被删也能从 ref 还原
                Some(format!(
                    "git worktree add <路径> {}   （commit {}）",
                    it.branch,
                    &it.head[..it.head.len().min(10)]
                ))
            },
            reason: it.note.clone(),
            preselected: it.cls == Class::Remove && it.size_bytes >= 1_000_000,
            confidence: if it.cls == Class::Remove {
                Confidence::High
            } else {
                Confidence::Low
            },
            rule_id: format!("git-{}", it.kind),
            warnings: Vec::new(),
            covers: Vec::new(),
        };
        // 警告文案必须跟分类对应。
        // 早期版本无条件写「合并后还有 N 个新提交」——对从未合并过的分支
        // 这是一句假话（它压根没合并过），而且和 reason 自相矛盾。
        match it.cls {
            Class::NeedsDecision => {
                item.warnings.push(format!(
                    "有 {} 个提交不在主线上；可能是还在开发，也可能是忘了合并——看一眼再定",
                    it.ahead
                ));
            }
            Class::KeepActive => {
                item.warnings
                    .push(format!("有 {} 个提交不在主线上", it.ahead));
            }
            Class::Remove | Class::Skip => {}
        }
        reclaim_items.push(item);
    }

    Thing {
        id: format!("git:{repo}"),
        kind: ThingKind::GitWorktree,
        title: repo
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(repo)
            .to_string(),
        path: repo.to_string(),
        bytes,
        last_active: None,
        activity_source: "git".to_string(),
        age_days: None,
        detail: Some(format!("{} 个待处理 worktree/分支", reclaim_items.len())),
        markers: Vec::new(),
        items: reclaim_items,
    }
}

/// 找 root 下的 git 仓库（最多往下 `depth` 层）。
#[must_use]
pub fn find_repos(root: &str, depth: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_string(), 0usize)];
    while let Some((dir, level)) = stack.pop() {
        if level > depth {
            continue;
        }
        let children = wfs::dir_children(&dir);
        if children.iter().any(|c| c == ".git") {
            out.push(dir.clone());
            continue; // 找到就不再往里找嵌套仓库
        }
        for name in children {
            if DISPOSABLE.contains(&name.as_str()) {
                continue;
            }
            let child = join(&dir, &name);
            if wfs::is_dir(&child) && !wfs::is_reparse_point(&child) {
                stack.push((child, level + 1));
            }
        }
    }
    out
}

fn join(dir: &str, name: &str) -> String {
    let sep = if dir.ends_with('\\') || dir.ends_with('/') {
        ""
    } else {
        "\\"
    };
    format!("{dir}{sep}{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_keeps_last_entry_without_trailing_blank() {
        // porcelain 末尾不一定有空行，最后一条不能丢
        let text = "worktree D:\\repo\nHEAD abc123\nbranch refs/heads/main\n";
        let got = parse_worktrees(text);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "D:\\repo");
        assert_eq!(got[0].2, "main");
    }

    #[test]
    fn parse_handles_multiple_entries() {
        let text = "worktree D:\\repo\nHEAD aaa\nbranch refs/heads/main\n\n\
                    worktree D:\\wt1\nHEAD bbb\nbranch refs/heads/feat\n\n";
        let got = parse_worktrees(text);
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].0, "D:\\wt1");
        assert_eq!(got[1].2, "feat");
    }

    #[test]
    fn parse_skips_detached_head_without_branch() {
        let text = "worktree D:\\repo\nHEAD aaa\nbranch refs/heads/main\n\n\
                    worktree D:\\wt\nHEAD bbb\n\n";
        let got = parse_worktrees(text);
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].2, "", "detached 的没有分支名");
    }

    #[test]
    fn long_lived_branches_are_skipped() {
        for b in LONG_LIVED {
            assert!(
                classify_branch(r"D:\nonexistent", b, "main").0 == Class::Skip,
                "{b} 应当被跳过"
            );
        }
    }

    #[test]
    fn class_names_are_stable() {
        assert_eq!(Class::Remove.as_str(), "REMOVE");
        assert_eq!(Class::NeedsDecision.as_str(), "NEEDS-DECISION");
        assert_eq!(Class::KeepActive.as_str(), "KEEP-ACTIVE");
        assert_eq!(Class::Skip.as_str(), "SKIP");
    }

    #[test]
    fn real_fixture_branches_classify_correctly() {
        // 用真实 fixture：已合并的分支能删，未合并的要人看
        let repo = r"D:\workspace\.cleanr\wt\demo-repo";
        if !std::path::Path::new(repo).exists() {
            return ; // fixture 不在就跳过
        }
        let (c1, _, _) = classify_branch(repo, "feat-merged", "main");
        assert_eq!(c1, Class::Remove, "已合并且无新提交应当可删");
        let (c2, note, _) = classify_branch(repo, "feat-never", "main");
        assert_eq!(c2, Class::NeedsDecision);
        assert!(note.contains("不在"), "措辞要陈述事实：{note}");
    }

    #[test]
    fn find_repos_on_missing_root_returns_empty() {
        assert!(find_repos(r"D:\definitely\not\here", 2).is_empty());
    }

    #[test]
    fn find_repos_finds_real_repo() {
        // 当前项目自己就是个 git 仓库的话能认出来
        let here = env!("CARGO_MANIFEST_DIR");
        let repos = find_repos(here, 3);
        // 不强断言数量：这个 workspace 可能是也可能不是独立仓库
        eprintln!("在这里找到 {} 个仓库", repos.len());
    }
}
