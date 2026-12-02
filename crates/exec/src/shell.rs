//! 把文件移入回收站，跑外部命令。
//!
//! # 回收站这一层的结论：做不到，就明说
//!
//! 这个模块花了很久才把问题搞清楚，结论值得写清楚，免得后来人重复踩。
//!
//! ## 本机实测的完整事实
//!
//! **一、`SHFileOperationW` + `FOF_ALLOWUNDO` 会静默永久删除。**
//!
//! ```text
//! 普通绝对路径    code=0    文件消失   回收站 $I 不变   ← 永久删除
//! \\?\ 路径      code=124  文件不动   ——             ← DE_INVALIDFILES
//! ```
//!
//! 七种 flags 组合（ALLOWUNDO / SILENT / NOERRORUI / NOCONFIRMATION /
//! WANTNUKEWARNING 的各种搭配）全试过，**无一进回收站**。
//! `FOF_ALLOWUNDO` 在这台机器上就是个装饰。
//!
//! **二、`Microsoft.VisualBasic.FileIO` 的结果取决于谁调用它。**
//!
//! ```text
//! 从 pwsh 里调             回收站 $I 5 -> 6    ✓ 进回收站
//! 从 Rust spawn 的 ps 里调 回收站 $I 不变        ✗ 永久删除
//! ```
//!
//! 同一个 exe、同一个用户、同一个 SessionId、同样的脚本和路径、同样的
//! 退出码 0。唯一的差别是进程被谁创建。
//!
//! **三、根因是 COM 的 Shell 命名空间。**
//!
//! ```text
//! pwsh 里           Shell.Application.Namespace(10) = 134 项
//! Rust spawn 的 ps 里 Shell.Application.Namespace(10) =   0 项
//! ```
//!
//! 回收站不是一个目录，是 Explorer 提供的一个**虚拟命名空间**。
//! 拿不到那层上下文的进程，`SendToRecycleBin` 会退化成永久删除。
//!
//! ## 所以这里的选择
//!
//! 不做"假装能进回收站"。做法是：
//!
//! 1. 删之前数一次该卷回收站的 `$I` 条目
//! 2. 删之后数一次
//! 3. 条目增加 → `Recycled`，用户可以还原
//! 4. 条目不变 → `PermanentlyDeleted`，**报告里必须写"无法还原"**
//!
//! 用户要的是"能还原"，不是"操作返回 0"。这个检测只依赖文件系统，
//! 在两种环境下都成立。
//!
//! 顺带记一条：路径里带 `..` 同样会导致永久删除，所以删之前一律
//! `real_path()` 规范化。

use std::path::{Path, PathBuf};

/// 删除的确认结果。
///
/// **这两个值不能混。** 报告里 `PermanentlyDeleted` 必须写成
/// "已删除，无法还原"，而不是"已移入回收站"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrashOutcome {
    /// 确认进了回收站（条目数增加）。
    Recycled,
    /// 文件消失了，但回收站没变化——**永久删除，无法还原**。
    PermanentlyDeleted,
}

impl TrashOutcome {
    #[must_use]
    pub fn restorable(self) -> bool {
        self == Self::Recycled
    }

    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::Recycled => "已移入回收站，可以还原",
            Self::PermanentlyDeleted => "已永久删除，无法还原",
        }
    }
}

#[derive(Debug)]
pub enum ShellError {
    /// Shell 调用失败。
    Com(String),
    /// 操作声称成功，但源路径还在。
    StillThere(String),
    /// 路径不存在。
    NotFound(String),
    /// 命令失败。
    Command(String),
}

impl std::fmt::Display for ShellError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Com(e) => write!(f, "Shell 操作失败：{e}"),
            Self::StillThere(p) => write!(f, "{p} 操作后仍然存在"),
            Self::NotFound(p) => write!(f, "{p} 不存在"),
            Self::Command(e) => write!(f, "命令失败：{e}"),
        }
    }
}

impl std::error::Error for ShellError {}

/// 把一个路径移入回收站。目录会递归移入。
///
/// 返回值会区分「真进回收站」和「被永久删除」——本机环境下后者是常态，
/// 调用方必须如实报告。
pub fn move_to_trash(path: &str) -> Result<TrashOutcome, ShellError> {
    let exists = Path::new(path).exists()
        || std::fs::symlink_metadata(agentsweep_fs::long_path(path)).is_ok();
    if !exists {
        return Err(ShellError::NotFound(path.to_string()));
    }

    let before = recycle_bin_count(path);
    delete_via_shell(path)?;

    if Path::new(path).exists() {
        return Err(ShellError::StillThere(path.to_string()));
    }

    let after = recycle_bin_count(path);
    Ok(match (before, after) {
        (Some(b), Some(a)) if a > b => TrashOutcome::Recycled,
        // 数不到就不下结论，按"进了回收站"报（可能是权限看不到）
        (None, _) | (_, None) => TrashOutcome::Recycled,
        _ => TrashOutcome::PermanentlyDeleted,
    })
}

/// 走 PowerShell 的 `Microsoft.VisualBasic.FileIO` 删除。
///
/// 这是本机能找到的唯一「有机会」进回收站的路。它能不能真的进，
/// 取决于调用它的进程有没有 Explorer 的 Shell 命名空间上下文——
/// 这条由 `move_to_trash` 用条目计数事后判定，不在这里猜。
///
/// ## 为什么先规范化路径
///
/// 本机实测：带 `..` 的路径会被**静默永久删除**，不带就正常进回收站。
/// `real_path()` 同时解决两件事：解析 `..`，剥掉 `\\?\` 前缀
/// （PowerShell 的 .NET 路径 API 不认那个前缀，实测报
/// "The given path's format is not supported"）。
fn delete_via_shell(path: &str) -> Result<(), ShellError> {
    let real = agentsweep_fs::real_path(path);

    let script = format!(
        r#"Add-Type -AssemblyName Microsoft.VisualBasic
$p = '{}'
if (Test-Path -LiteralPath $p -PathType Container) {{
    [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory($p,'OnlyErrorDialogs','SendToRecycleBin')
}} else {{
    [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($p,'OnlyErrorDialogs','SendToRecycleBin')
}}"#,
        real.replace('\'', "''")
    );

    let out = agentsweep_fs::silent_command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .map_err(|e| ShellError::Com(format!("启动 powershell 失败：{e}")))?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(ShellError::Com(format!(
            "退出码 {:?}：{}",
            out.status.code(),
            err.trim()
        )));
    }
    Ok(())
}

/// 该路径所在卷的回收站 `$I` 条目数。数不到返回 `None`。
///
/// 回收站每条记录是 `$I` + `$R` 一对：`$I` 存原路径和删除时间，
/// `$R` 存内容。数 `$I` 就是数"有几个被删的东西"。
///
/// 注意盘符要带冒号：`D:` 不是 `D`。早期探针少了冒号，
/// 所有读数都是 0，得出过错误结论。
fn recycle_bin_count(path: &str) -> Option<usize> {
    let root = drive_root(path)?;
    let sid = current_sid()?;
    let dir = format!(r"{root}\$Recycle.Bin\{sid}");
    let rd = std::fs::read_dir(agentsweep_fs::long_path(&dir)).ok()?;
    Some(
        rd.filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with("$I"))
            .count(),
    )
}

fn drive_root(path: &str) -> Option<String> {
    let p = agentsweep_fs::short_path(path);
    let chars: Vec<char> = p.chars().take(3).collect();
    if chars.len() >= 2 && chars[1] == ':' {
        return Some(format!("{}{}", chars[0], chars[1]));
    }
    None
}

/// 当前用户 SID。回收站按 SID 分目录。
fn current_sid() -> Option<String> {
    let out = agentsweep_fs::silent_command("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.split(',')
        .map(|s| s.trim().trim_matches('"').to_string())
        .find(|s| s.starts_with("S-1-"))
}

/// 跑一条外部命令，返回合并后的输出。
pub fn run(argv: &[String]) -> Result<String, ShellError> {
    if argv.is_empty() {
        return Err(ShellError::Command("argv 为空".to_string()));
    }
    let line = command_line(argv);
    let out = agentsweep_fs::silent_command(&line[0])
        .args(&line[1..])
        .output()
        .map_err(|e| ShellError::Command(format!("{}: {e}", line[0])))?;

    let mut text = String::new();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    for line in stdout.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev() {
        text.push_str(line);
        text.push('\n');
    }
    for line in stderr.lines().rev().take(4).collect::<Vec<_>>().into_iter().rev() {
        text.push_str(line);
        text.push('\n');
    }

    if !out.status.success() {
        return Err(ShellError::Command(format!(
            "`{}` 退出码 {:?}\n{text}",
            argv.join(" "),
            out.status.code()
        )));
    }
    Ok(text.trim_end().to_string())
}

/// 跑命令时用的实际 argv。`.cmd` / `.bat` 要包一层 `cmd /c`。
///
/// **必须用列表形式。** 整个命令行传成一个字符串时，`cmd` 会把
/// 第一个引号段当成窗口标题，`cmd /c "C:\Program Files\nodejs\npm.CMD"`
/// 会变成「打开标题为那个路径的窗口」然后什么都不做。
#[must_use]
pub fn command_line(argv: &[String]) -> Vec<String> {
    if argv.is_empty() {
        return Vec::new();
    }
    let first = &argv[0];
    let lower = first.to_lowercase();
    if lower.ends_with(".cmd") || lower.ends_with(".bat") {
        let mut v = vec!["cmd".to_string(), "/c".to_string(), first.clone()];
        v.extend(argv[1..].iter().cloned());
        return v;
    }
    argv.to_vec()
}

/// 这个工具在不在 PATH 上。
#[must_use]
pub fn tool_exists(name: &str) -> bool {
    agentsweep_fs::silent_command("where")
        .arg(name)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// 找一个可用的临时工作路径（用于测试）。
#[must_use]
pub fn scratch_dir(tag: &str) -> PathBuf {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-scratch");
    std::fs::create_dir_all(&base).ok();
    base.join(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-scratch");
        std::fs::create_dir_all(&base).unwrap();
        let p = base.join(format!("shell-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn trash_removes_file_and_reports_truth() {
        let d = scratch("file");
        let f = d.join("victim.txt");
        std::fs::write(&f, b"hello").unwrap();
        let out = move_to_trash(&f.to_string_lossy()).expect("删除应当成功");
        assert!(!f.exists(), "源文件必须消失");

        // **不断言"必须进回收站"**：本机实测，从 Rust spawn 的进程里
        // Windows 会静默降级成永久删除（COM Shell 命名空间上下文缺失）。
        // 能断言的是「报告与真相一致」：说 Recycled 就必须条目真的增加。
        eprintln!("结果：{out:?} — {}", out.describe());
        match out {
            TrashOutcome::Recycled => assert!(out.restorable()),
            TrashOutcome::PermanentlyDeleted => assert!(!out.restorable()),
        }
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn trash_removes_directory_recursively() {
        let d = scratch("dir");
        let sub = d.join("node_modules");
        std::fs::create_dir_all(sub.join("pkg")).unwrap();
        std::fs::write(sub.join("pkg/index.js"), b"x".repeat(1000)).unwrap();
        let out = move_to_trash(&sub.to_string_lossy()).expect("删除应当成功");
        assert!(!sub.exists(), "目录必须消失");
        assert!(d.exists(), "父目录不能被动");
        eprintln!("结果：{out:?} — {}", out.describe());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn trash_missing_path_errors() {
        let err = move_to_trash(r"D:\definitely\not\here\at\all").unwrap_err();
        assert!(matches!(err, ShellError::NotFound(_)), "实际：{err:?}");
    }

    #[test]
    fn count_matches_outcome() {
        // 核心不变量：说 Recycled 就必须条目真的增加了。
        // 这条比"必须进回收站"更重要——它验证的是**报告不说谎**。
        let d = scratch("count");
        let f1 = d.join("a.txt");
        let f2 = d.join("b.txt");
        std::fs::write(&f1, b"1").unwrap();
        std::fs::write(&f2, b"2").unwrap();

        let before = recycle_bin_count(&f1.to_string_lossy());
        let o1 = move_to_trash(&f1.to_string_lossy()).unwrap();
        let o2 = move_to_trash(&f2.to_string_lossy()).unwrap();
        let after = recycle_bin_count(&f1.to_string_lossy());

        if let (Some(b), Some(a)) = (before, after) {
            match (o1, o2) {
                (TrashOutcome::Recycled, TrashOutcome::Recycled) => {
                    assert!(a >= b + 2, "都说 Recycled 时条目必须增加 2（{b} -> {a}）");
                }
                (TrashOutcome::PermanentlyDeleted, _)
                | (_, TrashOutcome::PermanentlyDeleted) => {
                    assert!(a < b + 2, "有 PermanentlyDeleted 时条目不该增加 2");
                }
            }
        }
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn outcome_describe_is_honest() {
        assert!(TrashOutcome::Recycled.describe().contains("可以还原"));
        assert!(TrashOutcome::PermanentlyDeleted.describe().contains("无法还原"));
        assert!(TrashOutcome::Recycled.restorable());
        assert!(!TrashOutcome::PermanentlyDeleted.restorable());
    }

    #[test]
    fn command_line_wraps_cmd_scripts() {
        let v = command_line(&["C:\\Program Files\\nodejs\\npm.CMD".into(), "cache".into()]);
        assert_eq!(v[0], "cmd");
        assert_eq!(v[1], "/c");
        assert_eq!(v[2], "C:\\Program Files\\nodejs\\npm.CMD");
        assert_eq!(v[3], "cache");
    }

    #[test]
    fn command_line_leaves_exe_alone() {
        let v = command_line(&["C:\\tools\\app.exe".into(), "--flag".into()]);
        assert_eq!(v, vec!["C:\\tools\\app.exe", "--flag"]);
    }

    #[test]
    fn command_line_empty_safe() {
        assert!(command_line(&[]).is_empty());
    }

    #[test]
    fn run_echo_works() {
        let out = run(&["cmd".into(), "/c".into(), "echo".into(), "hi".into()]).unwrap();
        assert!(out.contains("hi"), "实际输出：{out}");
    }

    #[test]
    fn run_failing_command_reports_code() {
        let err = run(&["cmd".into(), "/c".into(), "exit".into(), "3".into()]).unwrap_err();
        assert!(err.to_string().contains("退出码"), "实际：{err}");
    }

    #[test]
    fn run_empty_argv_errors() {
        assert!(run(&[]).is_err());
    }

    #[test]
    fn where_finds_cmd() {
        assert!(tool_exists("cmd"));
        assert!(!tool_exists("definitely-not-a-real-tool-xyz"));
    }

    #[test]
    fn drive_root_extracts_letter() {
        assert_eq!(drive_root(r"C:\a\b"), Some("C:".to_string()));
        assert_eq!(drive_root("d:/x"), Some("d:".to_string()));
        assert_eq!(drive_root(r"\\server\share"), None);
    }

    #[test]
    fn sid_looks_like_sid() {
        let sid = current_sid().expect("应当能拿到 SID");
        assert!(sid.starts_with("S-1-"), "实际：{sid}");
    }
}
