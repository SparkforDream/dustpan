//! 硬安全规则：这些路径永远不能碰。
//!
//! 这一层的判断必须**保守**——误拦一次只是少清一点，误放一次是不可逆的。
//! 所以这些检查不是"提醒"，是硬闸：任何一项不过，整项跳过。

use std::path::PathBuf;

/// 判定结果。`reason` 为空表示通过。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub ok: bool,
    pub reason: String,
}

impl Verdict {
    #[must_use]
    pub fn yes() -> Self {
        Self {
            ok: true,
            reason: String::new(),
        }
    }

    #[must_use]
    pub fn no(reason: impl Into<String>) -> Self {
        Self {
            ok: false,
            reason: reason.into(),
        }
    }
}

/// 系统目录：永远不碰。
///
/// 列的是**前缀**，大小写不敏感，比较前统一小写、统一反斜杠。
const SYSTEM_PREFIXES: &[&str] = &[
    r"c:\windows",
    r"c:\program files",
    r"c:\program files (x86)",
    r"c:\programdata\microsoft",
    r"c:\$recycle.bin",
    r"c:\system volume information",
    r"c:\recovery",
    r"c:\boot",
    r"c:\perflogs",
];

/// 用户主目录下几个绝对不能动的：凭据、密钥、配置。
///
/// 注意 `AppData\Roaming` 和 `AppData\Local` 本身不拦——应用数据
/// 是可选清理对象。拦的是里面那些「删了要重新登录 / 丢密钥」的。
const PROTECTED_NAMES: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".gitconfig",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".vault-token",
];

/// `check_path` 的结果语义：
///
/// - `None`：这项动作不需要路径检查（组合、git 操作）
/// - `Some(yes)`：通过
/// - `Some(no)`：拦下并给出原因
#[must_use]
pub fn check_path(path: &str) -> Option<Verdict> {
    let p = path.trim();
    if p.is_empty() {
        return Some(Verdict::no("路径为空"));
    }

    // 盘根
    if agentsweep_fs::is_volume_root(p) {
        return Some(Verdict::no(format!("{p} 是盘根，不能整个删")));
    }

    // 系统目录
    let lower = p.replace('/', r"\").to_lowercase();
    for prefix in SYSTEM_PREFIXES {
        if lower == *prefix || lower.starts_with(&format!("{prefix}\\")) {
            return Some(Verdict::no(format!("{p} 在系统目录里，不动")));
        }
    }

    // 凭据 / 密钥
    if let Some(name) = last_component(&lower) {
        if PROTECTED_NAMES.contains(&name) {
            return Some(Verdict::no(format!("{p} 是凭据/密钥目录，不动")));
        }
    }

    // 用户主目录本身
    if let Ok(home) = std::env::var("USERPROFILE") {
        let h = home.replace('/', r"\").trim_end_matches('\\').to_lowercase();
        if lower.trim_end_matches('\\') == h {
            return Some(Verdict::no("不能整个删用户主目录"));
        }
    }

    // 路径里带 `..` 的一律拒绝：那是没解析过的路径，
    // 真实目标可能与看上去不同（跟 `\\?\` 那类坑同源）
    if p.contains("..") {
        return Some(Verdict::no(format!(
            "{p} 含 `..`，路径未解析，拒绝"
        )));
    }

    Some(Verdict::yes())
}

fn last_component(path: &str) -> Option<&str> {
    path.trim_end_matches('\\').rsplit('\\').next()
}

/// 命令动作的工作目录能不能用。
///
/// 命令会在某个目录里跑，那个目录指向系统目录时一样危险——
/// 命令本身可能是对的（`npm cache clean`），但跑到系统目录里就不对了。
#[must_use]
pub fn check_command_cwd(cwd: &str) -> Verdict {
    match check_path(cwd) {
        Some(v) => v,
        None => Verdict::yes(),
    }
}

/// 这个进程在不在跑。用于「浏览器开着就别清它的库」。
#[must_use]
pub fn process_running(exe: &str) -> bool {
    // tasklist 是最轻且一定存在的途径。查不到就当"没在跑"，
    // 因为真正的写入失败会由 SQLite / 文件系统自己报出来。
    let out = agentsweep_fs::silent_command("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {exe}"), "/NH"])
        .output();
    let Ok(out) = out else {
        return false;
    };
    let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
    text.contains(&exe.to_lowercase())
}

/// 目录里有没有正在被占用的文件（复用 `agentsweep_fs::is_exclusively_openable`）。
pub use agentsweep_fs::is_exclusively_openable;

/// 把路径规范化成统一形式，便于比较。
#[must_use]
pub fn normalize(path: &str) -> PathBuf {
    PathBuf::from(path.replace('/', r"\"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_root_is_rejected() {
        assert!(!check_path("C:\\").unwrap().ok);
        assert!(!check_path("D:").unwrap().ok);
    }

    #[test]
    fn windows_dir_is_rejected() {
        for p in [
            r"C:\Windows",
            r"C:\Windows\System32",
            r"c:\windows\temp",
            r"C:\Program Files\App",
            r"C:\Program Files (x86)\App",
        ] {
            let v = check_path(p).unwrap();
            assert!(!v.ok, "{p} 应当被拦");
        }
    }

    #[test]
    fn credential_dirs_are_rejected() {
        for p in [r"C:\Users\x\.ssh", r"C:\Users\x\.aws", r"C:\Users\x\.gnupg"] {
            let v = check_path(p).unwrap();
            assert!(!v.ok, "{p} 应当被拦");
        }
    }

    #[test]
    fn normal_project_path_passes() {
        let v = check_path(r"D:\workspace\app\node_modules").unwrap();
        assert!(v.ok, "普通项目路径应当通过：{}", v.reason);
    }

    #[test]
    fn appdata_is_allowed() {
        // 应用数据是可选清理对象，不整体拦
        let v = check_path(r"C:\Users\x\AppData\Local\SomeApp\cache").unwrap();
        assert!(v.ok, "AppData 下的应用缓存应当通过：{}", v.reason);
    }

    #[test]
    fn empty_path_rejected() {
        assert!(!check_path("").unwrap().ok);
        assert!(!check_path("   ").unwrap().ok);
    }

    #[test]
    fn dotdot_path_rejected() {
        let v = check_path(r"D:\a\..\..\Windows\System32").unwrap();
        assert!(!v.ok, "含 .. 的路径必须拒绝");
    }

    #[test]
    fn verdict_ok_flag_is_readable() {
        assert!(Verdict::yes().ok);
        assert!(!Verdict::no("x").ok);
    }

    #[test]
    fn command_cwd_checks_system_dir() {
        let v = check_command_cwd(r"C:\Windows\System32");
        assert!(!v.ok);
        let v2 = check_command_cwd(r"C:\Users\x");
        assert!(v2.ok);
    }

    #[test]
    fn nonexistent_process_is_not_running() {
        assert!(!process_running("definitely-not-real-process.exe"));
    }

    #[test]
    fn exclusive_open_works_on_normal_file() {
        let dir = scratch("exclusive");
        let f = dir.join("a.txt");
        std::fs::write(&f, b"hi").unwrap();
        assert!(
            is_exclusively_openable(&f.to_string_lossy()),
            "普通文件应当能独占打开"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    fn scratch(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-scratch");
        std::fs::create_dir_all(&base).unwrap();
        let base = std::fs::canonicalize(&base).unwrap();
        let p = base.join(format!("safety-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}
