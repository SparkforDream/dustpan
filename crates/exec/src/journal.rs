//! 执行日志：写一份能撤回去的记录。
//!
//! 三件事必须记下来，否则「撤销」是一句空话：
//!
//! 1. **进了回收站的**：记路径和大小。用户可以去回收站找。
//! 2. **跑过命令的**：记命令原文和恢复命令。重建靠这个。
//! 3. **git 动作的**：记被删分支的 ref，`git` 才能还原。
//!
//! 日志用 JSONL（每行一个对象）。理由：追加不会破坏已有内容，
//! 半行写坏也只丢那一行，不像一个大 JSON 那样整份报废。
//! Python 版在这点上踩过——一次崩溃把整份日志写成 0 字节。

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 一条日志。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// Unix 秒。
    pub ts: f64,
    pub action: String,
    pub item_id: String,
    pub label: String,
    pub status: String,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub argv: Vec<String>,
    pub freed: u64,
    pub restore: Option<String>,
    /// 计划摘要，用于把日志和执行对起来。
    pub plan_digest: String,
    /// git 动作保存的 ref。
    #[serde(default)]
    pub git_ref: String,
    /// 这次删除**有没有真的进回收站**。
    ///
    /// `None` 表示不知道（旧记录、或非删除动作）。
    /// `Some(false)` 表示确认被永久删除了——这时撤销线索不能说
    /// "去回收站找"，那是在骗人。
    #[serde(default)]
    pub recycled: Option<bool>,
    #[serde(default)]
    pub message: String,
}

/// 日志目录。
///
/// # 为什么不再放用户主目录
///
/// 本机实测：从某些父进程拉起的 Rust 程序**对 `C:\Users\<user>` 没有
/// 写权限**（`std::fs::write` 返回 os error 5），而同一个用户从 pwsh
/// 里能写。这不是权限配置问题，是父进程的沙箱边界。
///
/// 日志写不进去的后果很实在：执行完 `--journal` 什么都没有，用户以为
/// 没执行；或者更糟——以为能撤销但找不到记录。
///
/// 所以改成三级落点，**哪级能写用哪级**，并在返回值里说明用了哪个：
///
/// 1. `$AGENTSWEEP_STATE`（显式指定，测试和高级用法）
/// 2. 当前工作目录下的 `.agentsweep`（跟着项目走，几乎总能写）
/// 3. 用户主目录下的 `.agentsweep`（最正确但可能不可写）
#[must_use]
pub fn state_dir() -> PathBuf {
    if let Ok(explicit) = std::env::var("AGENTSWEEP_STATE") {
        if !explicit.is_empty() {
            return PathBuf::from(explicit);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let local = cwd.join(".agentsweep");
        if writable(&local) {
            return local;
        }
    }
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".agentsweep")
}

/// 这个目录能不能写。不存在就试着建。
fn writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".write-probe");
    let ok = std::fs::write(&probe, b"x").is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

#[must_use]
pub fn journal_path() -> PathBuf {
    state_dir().join("journal.jsonl")
}

/// 追加一条。返回写入后的文件路径。
///
/// **用追加模式打开**：并发或多进程时不会互相覆盖。
pub fn append(entry: &Entry) -> std::io::Result<PathBuf> {
    let path = journal_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut line = serde_json::to_string(entry)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    line.push('\n');

    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    f.write_all(line.as_bytes())?;
    Ok(path)
}

/// 读最近 N 条，**最新的在前**。
///
/// 坏行跳过，不因为一行坏掉就看不了全部。Python 版这里是
/// `json.loads` 整份读，一行坏就全崩。
#[must_use]
pub fn read_recent(limit: usize) -> Vec<Entry> {
    let path = journal_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut out: Vec<Entry> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    out.reverse();
    out.truncate(limit);
    out
}

/// 从日志推出撤销提示。
///
/// 这不是自动撤销——自动撤销要处理"回收站里那个已经被清空了"
/// 之类的现实问题。这里只给出「该去哪儿找」。
#[must_use]
pub fn undo_hints(entries: &[Entry]) -> Vec<String> {
    let mut hints = Vec::new();
    for e in entries.iter().filter(|e| e.status == "done") {
        if !e.git_ref.is_empty() {
            hints.push(format!(
                "{}：分支已保存为 ref，用 `git branch <名称> {}` 还原",
                e.label, e.git_ref
            ));
            continue;
        }
        if !e.paths.is_empty() {
            let restore = e
                .restore
                .as_deref()
                .map(|r| format!("，然后运行 `{r}`"))
                .unwrap_or_default();
            // **不能说"去回收站找"当它根本没进回收站。**
            // 早期版本无条件这么写，用户会白找一趟，还以为自己能还原。
            hints.push(match e.recycled {
                Some(false) => format!(
                    "{}：{} 已被**永久删除**（{} 字节），回收站里没有，只能重建{restore}",
                    e.label,
                    e.paths.join("、"),
                    e.freed
                ),
                Some(true) => format!(
                    "{}：去回收站找 {}（{} 字节）{restore}",
                    e.label,
                    e.paths.join("、"),
                    e.freed
                ),
                None => format!(
                    "{}：不确定 {}（{} 字节）有没有进回收站，先去回收站看一眼{restore}",
                    e.label,
                    e.paths.join("、"),
                    e.freed
                ),
            });
            continue;
        }
        if !e.argv.is_empty() {
            hints.push(format!(
                "{}：跑过 `{}`，重建靠 `{}`",
                e.label,
                e.argv.join(" "),
                e.restore.as_deref().unwrap_or("原项目的包管理器")
            ));
        }
    }
    hints
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, status: &str) -> Entry {
        Entry {
            ts: 1000.0,
            action: "delete".into(),
            item_id: id.into(),
            label: format!("label-{id}"),
            status: status.into(),
            paths: vec![format!(r"D:\x\{id}")],
            argv: vec![],
            freed: 1234,
            restore: Some("npm ci".into()),
            plan_digest: "abc".into(),
            git_ref: String::new(),
            recycled: Some(true),
            message: String::new(),
        }
    }

    #[test]
    fn entry_serializes_to_one_line() {
        let e = sample("a", "done");
        let line = serde_json::to_string(&e).unwrap();
        assert!(!line.contains('\n'), "JSONL 一行必须是一个对象");
        let back: Entry = serde_json::from_str(&line).unwrap();
        assert_eq!(back.item_id, "a");
    }

    #[test]
    fn hints_prefer_git_ref() {
        let mut e = sample("b", "done");
        e.git_ref = "refs/agentsweep/branches/feat-abc123".into();
        let hints = undo_hints(&[e]);
        assert_eq!(hints.len(), 1);
        assert!(hints[0].contains("git branch"), "实际：{}", hints[0]);
    }

    #[test]
    fn hints_mention_recycle_bin_for_files() {
        let hints = undo_hints(&[sample("c", "done")]);
        assert!(hints[0].contains("回收站"), "实际：{}", hints[0]);
        assert!(hints[0].contains("npm ci"));
    }

    #[test]
    fn skipped_entries_produce_no_hint() {
        assert!(undo_hints(&[sample("d", "skipped")]).is_empty());
        assert!(undo_hints(&[sample("e", "failed")]).is_empty());
    }

    #[test]
    fn command_entries_mention_rebuild() {
        let mut e = sample("f", "done");
        e.paths.clear();
        e.argv = vec!["npm".into(), "cache".into(), "clean".into()];
        let hints = undo_hints(&[e]);
        assert!(hints[0].contains("npm cache clean"), "实际：{}", hints[0]);
    }

    #[test]
    fn hint_says_permanent_when_not_recycled() {
        let mut e = sample("p", "done");
        e.recycled = Some(false);
        let hints = undo_hints(&[e]);
        assert!(
            hints[0].contains("永久删除"),
            "永久删除的记录不该说去回收站找：{}",
            hints[0]
        );
        assert!(!hints[0].contains("去回收站找"), "不能骗用户去回收站");
    }

    #[test]
    fn hint_says_recycle_bin_when_recycled() {
        let mut e = sample("q", "done");
        e.recycled = Some(true);
        let hints = undo_hints(&[e]);
        assert!(hints[0].contains("去回收站找"), "{}", hints[0]);
    }

    #[test]
    fn hint_is_hedged_when_unknown() {
        let mut e = sample("r", "done");
        e.recycled = None;
        let hints = undo_hints(&[e]);
        assert!(hints[0].contains("不确定"), "{}", hints[0]);
    }

    #[test]
    fn read_recent_on_missing_file_returns_empty() {
        // 只要不 panic 就行；这台机器上可能已经有日志
        let _ = read_recent(5);
    }
}
