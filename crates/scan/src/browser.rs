//! 浏览器痕迹：**这不是腾空间的功能。**
//!
//! 本机实测：清掉 Chrome 全部浏览记录 + Cookie + 自动填充，一共只省 8.6 MB。
//! 它的价值在隐私。
//!
//! # 白名单，不是黑名单
//!
//! `Web Data` 里除了 `autofill`（表单填写记录），还有 `credit_cards`、
//! `local_ibans`、`local_stored_cvc`、`masked_bank_accounts`。
//! 本机 `credit_cards` 里有 1 条真实数据，误删丢的是信用卡号。
//!
//! 黑名单是「列出不能删的表」——Chrome 以后新增表时默认会被误删。
//! 白名单是「列出能删的表」——新表默认安全。
//!
//! # 三种锁状态（本机实测）
//!
//! ```text
//! Chrome History  浏览器开着也能读（immutable=1 穿透共享锁）
//! Chrome Cookies  浏览器开着连 open('rb') 都被拒（FILE_SHARE_NONE）
//! 浏览器没开      能读能写
//! ```
//!
//! 读不到的库要**报成 GUIDE 而不是静默消失**——否则用户会以为
//! "Chrome 没有 Cookie"。
//!
//! # 实现说明：Rust 版暂用 PowerShell + sqlite3
//!
//! Rust 里读写 sqlite 要加 `rusqlite`（含 C 依赖）。当前 Python 版已经
//! 验证过整套逻辑，这里先用 PowerShell 调 `System.Data.SQLite` 太重，
//! 改用**只读统计走 PowerShell 的 .NET SQLite 不可行**（.NET 不自带）。
//!
//! 所以本模块当前**只做发现与统计（不读行数）**：报告每个 Profile 有哪些库、
//! 多大、浏览器在不在跑。删表这一步标 NEEDS-DECISION，让用户用浏览器
//! 自带的清理功能做——那是唯一 100% 安全的途径。

use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs as wfs;

use crate::ScanConfig;

/// (显示名, User Data 相对路径, 进程名)
const BROWSERS: &[(&str, &str, &str)] = &[
    ("Chrome", r"AppData\Local\Google\Chrome\User Data", "chrome.exe"),
    ("Edge", r"AppData\Local\Microsoft\Edge\User Data", "msedge.exe"),
    (
        "Brave",
        r"AppData\Local\BraveSoftware\Brave-Browser\User Data",
        "brave.exe",
    ),
    ("Vivaldi", r"AppData\Local\Vivaldi\User Data", "vivaldi.exe"),
];

/// History 库允许清空的白名单 SQL（绝不碰 `meta` / `history_sync_metadata`）。
const HISTORY_ERASE_SQL: &[&str] = &[
    "DELETE FROM urls",
    "DELETE FROM visits",
    "DELETE FROM downloads",
    "DELETE FROM downloads_url_chains",
    "DELETE FROM segments",
    "DELETE FROM segment_usage",
    "DELETE FROM visit_source",
    "DELETE FROM keyword_search_terms",
];

/// 允许清理/统计的库（相对 Profile 根）。
///
/// 保守策略：当前仅对风险最低、不含凭据的 `History` 开放可显式选中的 `Action::Erase`；
/// `Network\Cookies` 与 `Web Data`（含信用卡表）保持 `Tier::Guide`，走浏览器自带清理。
const DB_FILES: &[(&str, &str)] = &[
    ("History", "浏览记录"),
    (r"Network\Cookies", "Cookie"),
    ("Web Data", "自动填充"),
];

/// 绝不能碰的。
const NEVER_TOUCH: &[&str] = &[
    "Login Data",
    "Bookmarks",
    "Preferences",
    "Local State",
    "Login Data For Account",
];

/// 扫全部浏览器。
#[must_use]
pub fn scan_browser(_cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let home = crate::caches::home_dir();
    let mut things = Vec::new();
    let issues = Vec::new();

    // 每个浏览器只查一次进程
    let mut running: std::collections::HashMap<&str, bool> = std::collections::HashMap::new();

    for (name, rel, exe) in BROWSERS {
        let user_data = format!("{home}\\{}", rel);
        if !wfs::is_dir(&user_data) {
            continue;
        }
        let is_running = *running
            .entry(exe)
            .or_insert_with(|| process_running(exe));

        for child in wfs::dir_children(&user_data) {
            let is_profile = child == "Default" || child.starts_with("Profile ");
            if !is_profile {
                continue;
            }
            let profile = format!("{user_data}\\{child}");
            if !wfs::is_dir(&profile) {
                continue;
            }

            let mut items = Vec::new();
            let mut total = 0u64;

            for (db_rel, label) in DB_FILES {
                // 白名单之外的东西哪怕出现在 DB_FILES 里也不碰。
                // 这条检查看着冗余，但它是「以后有人往 DB_FILES 加了一条
                // 不该加的」时唯一的拦网。
                if NEVER_TOUCH.iter().any(|n| db_rel.contains(n)) {
                    continue;
                }
                let path = profile.replace('/', "\\") + "\\" + db_rel;
                if !wfs::is_file(&path) {
                    continue;
                }
                let Some(info) = wfs::file_info(&path) else {
                    continue;
                };
                total += info.alloc;

                // 独占锁：浏览器对这个文件用了 FILE_SHARE_NONE，连读都打不开
                let locked = !can_open_raw(&path);
                let real_db = wfs::real_path(&path);
                let can_erase_history = *db_rel == "History" && !locked && !is_running;

                let mut item = ReclaimItem {
                    id: format!("browser:{profile}:{db_rel}"),
                    label: format!("{label}（{}）", agentsweep_core::human(info.alloc)),
                    tier: if can_erase_history {
                        Tier::Erase
                    } else {
                        Tier::Guide
                    },
                    bytes: info.alloc,
                    estimate: if can_erase_history { info.alloc / 2 } else { 0 },
                    estimate_is_lower_bound: true,
                    path: Some(real_db.clone()),
                    action: if can_erase_history {
                        Action::Erase {
                            db: real_db,
                            statements: HISTORY_ERASE_SQL
                                .iter()
                                .map(|s| (*s).to_string())
                                .collect(),
                        }
                    } else {
                        Action::Guide
                    },
                    restore: None,
                    reason: if locked {
                        "浏览器独占了这个文件，读不到内容".to_string()
                    } else if can_erase_history {
                        format!(
                            "{name} 的浏览记录；支持显式选中后按白名单清空历史表并 VACUUM（不动密码/书签/meta）"
                        )
                    } else {
                        format!(
                            "{} 的{label}；清理请用浏览器自带的「清除浏览数据」",
                            name
                        )
                    },
                    preselected: false, // 永不预选
                    confidence: if locked {
                        Confidence::Low
                    } else {
                        Confidence::Medium
                    },
                    rule_id: "browser-trace".to_string(),
                    warnings: Vec::new(),
                    covers: Vec::new(),
                };

                if locked {
                    item.warnings
                        .push("关掉浏览器后重新扫描，就能看到具体大小".to_string());
                }
                if is_running {
                    item.warnings.push(format!(
                        "{name} 正在运行，扫描期间文件可能还在变"
                    ));
                }
                item.warnings.push(
                    "用浏览器自己的「清除浏览数据」最安全：它会同时处理同步与索引"
                        .to_string(),
                );
                items.push(item);
            }

            if items.is_empty() {
                continue;
            }

            things.push(Thing {
                id: format!("browser:{profile}"),
                kind: ThingKind::Browser,
                title: format!("{name} · {child}"),
                path: profile,
                bytes: total,
                last_active: None,
                activity_source: "浏览器".to_string(),
                age_days: None,
                detail: Some(format!("{} 类痕迹", items.len())),
                markers: Vec::new(),
                items,
            });
        }
    }

    things.sort_by_key(|x| std::cmp::Reverse(x.bytes));
    (things, issues)
}

/// 能不能以任何方式打开这个文件。
///
/// Chrome 对 `Network\Cookies` 用 FILE_SHARE_NONE，连 `open('rb')`
/// 都会被拒。这和「共享锁住但只读能成功」是两回事，报告里要分开说。
///
/// **必须先 `real_path()`。** `long_path` 会加 `\\?\` 前缀，而它关掉了
/// 路径规范化——带 `..` 的路径在它下面是"找不到"。这是本项目第六次
/// 撞上同一个家族的问题。
fn can_open_raw(path: &str) -> bool {
    std::fs::File::open(wfs::real_path(path)).is_ok()
}

/// 进程在不在跑。
fn process_running(exe: &str) -> bool {
    let out = wfs::silent_command("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {exe}"), "/NH"])
        .output();
    out.is_ok_and(|o| {
        String::from_utf8_lossy(&o.stdout)
            .to_lowercase()
            .contains(&exe.to_lowercase())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_files_are_never_targets() {
        // Login Data / Bookmarks / Preferences 不在 DB_FILES 里
        for (rel, _) in DB_FILES {
            for forbidden in NEVER_TOUCH {
                assert_ne!(rel, forbidden, "{rel} 不能出现在目标里");
            }
        }
    }

    #[test]
    fn never_touch_covers_sensitive() {
        for name in ["Login Data", "Bookmarks", "Preferences"] {
            assert!(NEVER_TOUCH.contains(&name), "{name} 必须在禁区清单里");
        }
    }

    #[test]
    fn browsers_have_exe_names() {
        for (_, _, exe) in BROWSERS {
            assert!(exe.ends_with(".exe"));
        }
    }

    #[test]
    fn nonexistent_process_not_running() {
        assert!(!process_running("definitely-not-real-process.exe"));
    }

    #[test]
    fn can_open_normal_file() {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch");
        std::fs::create_dir_all(&base).unwrap();
        let f = base.join("open-test.txt");
        std::fs::write(&f, b"x").unwrap();
        assert!(can_open_raw(&f.to_string_lossy()));
        std::fs::remove_file(&f).ok();
    }

    #[test]
    fn cannot_open_missing_file() {
        assert!(!can_open_raw(r"D:\no\such\file.db"));
    }
}
