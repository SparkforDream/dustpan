//! SQLite 擦除：浏览器痕迹的白名单事务删除与 VACUUM。
//!
//! # 硬安全边界（白名单而非黑名单）
//!
//! - 绝不触碰 `Login Data`、`Bookmarks`、`Preferences`、`Local State`、`Login Data For Account`
//! - 绝不触碰 `credit_cards`、`local_ibans`、`local_stored_cvc`、`masked_bank_accounts`、
//!   `meta`、`history_sync_metadata`、`logins`
//! - 仅接受形如 `DELETE FROM <table>` 且 `<table>` 命中显式白名单的单条语句
//! - 传给 SQLite 的路径一律经 `agentsweep_fs::real_path()` 剥离 `\\?\` 前缀
//! - 执行前强制校验文件可独占打开（浏览器关闭），在 `BEGIN IMMEDIATE ... COMMIT` 后执行 `VACUUM`

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use thiserror::Error;

/// History 库允许清空的表白名单。
pub const HISTORY_ALLOWED_TABLES: &[&str] = &[
    "urls",
    "visits",
    "downloads",
    "downloads_url_chains",
    "segments",
    "segment_usage",
    "visit_source",
    "keyword_search_terms",
];

/// Cookies 库允许清空的表白名单。
pub const COOKIES_ALLOWED_TABLES: &[&str] = &["cookies"];

/// Web Data 库允许清空的表白名单（严禁包含任何银行卡/凭据表）。
pub const WEBDATA_ALLOWED_TABLES: &[&str] = &[
    "autofill",
    "autofill_profiles",
    "autofill_profile_names",
    "autofill_profile_emails",
    "autofill_profile_phones",
];

/// 绝对禁止触碰的敏感文件名。
const FORBIDDEN_DB_NAMES: &[&str] = &[
    "login data",
    "login data for account",
    "bookmarks",
    "preferences",
    "local state",
];

/// 绝对禁止触碰的敏感表名（双重兜底）。
const FORBIDDEN_TABLES: &[&str] = &[
    "credit_cards",
    "local_ibans",
    "local_stored_cvc",
    "masked_bank_accounts",
    "meta",
    "history_sync_metadata",
    "logins",
];

/// 擦除执行错误。
#[derive(Debug, Error)]
pub enum EraseError {
    #[error("预检未通过：{0}")]
    PreflightFailed(String),
    #[error("SQLite 执行失败：{0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("读取文件大小失败：{0}")]
    Io(#[from] std::io::Error),
}

/// 一次擦除请求。
#[derive(Debug, Clone)]
pub struct EraseRequest {
    pub db: String,
    /// 每一条都在一个显式事务里跑（仅允许白名单 `DELETE FROM <table>`）。
    pub statements: Vec<String>,
}

/// 预检结果。
#[derive(Debug, Clone)]
pub struct EraseCheck {
    pub ok: bool,
    pub reason: String,
    /// 每张表的行数（表存在且可读时为 `Some(n)`）。
    pub tables: Vec<(String, Option<u64>)>,
}

/// 擦除执行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EraseOutcome {
    /// 实际回收的字节数（执行前后文件大小差）。
    pub freed: u64,
    /// 实际删除的总行数。
    pub deleted_rows: usize,
    /// 实际执行了清理的表数量。
    pub tables_cleared: usize,
}

/// 校验语句与目标库是否全部落在白名单安全边界内。
fn validate_request(req: &EraseRequest) -> Result<Vec<String>, String> {
    if req.statements.is_empty() {
        return Err("没有语句".to_string());
    }

    let db_name = Path::new(&req.db)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase();

    if FORBIDDEN_DB_NAMES.contains(&db_name.as_str()) {
        return Err(format!("禁止触碰敏感浏览器文件：{db_name}"));
    }

    let mut validated_tables = Vec::with_capacity(req.statements.len());
    for raw in &req.statements {
        let trimmed = raw.trim().trim_end_matches(';').trim();
        // 严禁多语句注入、注释或任意条件之外的 DDL
        if trimmed.contains(';') || trimmed.contains("--") || trimmed.contains("/*") {
            return Err(format!("拒绝不安全的 SQL 语句：{raw}"));
        }
        let Some(table) = exact_delete_table(trimmed) else {
            return Err(format!("只允许纯 `DELETE FROM <table>` 语句：{raw}"));
        };
        let lower = table.to_lowercase();
        if FORBIDDEN_TABLES.contains(&lower.as_str()) {
            return Err(format!("禁止触碰受保护表：{table}"));
        }
        let allowed = match db_name.as_str() {
            "history" => HISTORY_ALLOWED_TABLES.contains(&lower.as_str()),
            "cookies" => COOKIES_ALLOWED_TABLES.contains(&lower.as_str()),
            "web data" => WEBDATA_ALLOWED_TABLES.contains(&lower.as_str()),
            _ => {
                HISTORY_ALLOWED_TABLES.contains(&lower.as_str())
                    || COOKIES_ALLOWED_TABLES.contains(&lower.as_str())
                    || WEBDATA_ALLOWED_TABLES.contains(&lower.as_str())
            }
        };
        if !allowed {
            return Err(format!("表 `{table}` 不在 `{db_name}` 的允许白名单内"));
        }
        validated_tables.push(table.to_string());
    }
    Ok(validated_tables)
}

/// 严格匹配 `DELETE FROM <table>`（不允许附带其它子句）。
fn exact_delete_table(stmt: &str) -> Option<&str> {
    let mut parts = stmt.split_whitespace();
    let p0 = parts.next()?;
    let p1 = parts.next()?;
    let table = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if !p0.eq_ignore_ascii_case("DELETE") || !p1.eq_ignore_ascii_case("FROM") {
        return None;
    }
    if table.is_empty()
        || !table
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    Some(table)
}

/// 预检一个擦除请求。只读，不改任何东西。
#[must_use]
pub fn preflight_erase(req: &EraseRequest) -> EraseCheck {
    let validated = match validate_request(req) {
        Ok(v) => v,
        Err(reason) => {
            return EraseCheck {
                ok: false,
                reason,
                tables: Vec::new(),
            };
        }
    };

    // SQLite URI 不认 \\?\ 前缀，统一先 real_path()
    let real = agentsweep_fs::real_path(&req.db);
    if !Path::new(&real).exists() {
        return EraseCheck {
            ok: false,
            reason: format!("库文件不存在：{}", req.db),
            tables: Vec::new(),
        };
    }
    if is_locked(&real) {
        return EraseCheck {
            ok: false,
            reason: "库被独占锁定（浏览器开着），不能动".to_string(),
            tables: Vec::new(),
        };
    }

    let conn = Connection::open_with_flags(&real, OpenFlags::SQLITE_OPEN_READ_ONLY).ok();
    let tables = validated
        .into_iter()
        .map(|t| {
            let count = conn.as_ref().and_then(|c| count_rows_conn(c, &t));
            (t, count)
        })
        .collect();

    EraseCheck {
        ok: true,
        reason: String::new(),
        tables,
    }
}

/// 执行浏览器 SQLite 白名单擦除（`BEGIN IMMEDIATE` + 逐表清理 + `COMMIT` + `VACUUM`）。
pub fn execute_erase(req: &EraseRequest) -> Result<EraseOutcome, EraseError> {
    let check = preflight_erase(req);
    if !check.ok {
        return Err(EraseError::PreflightFailed(check.reason));
    }

    let real = agentsweep_fs::real_path(&req.db);
    let before_bytes = std::fs::metadata(&real)?.len();

    let mut deleted_rows = 0usize;
    let mut tables_cleared = 0usize;

    {
        let conn = Connection::open(&real)?;
        conn.busy_timeout(Duration::from_millis(500))?;
        conn.execute_batch("BEGIN IMMEDIATE;")?;

        let run_result: Result<(), rusqlite::Error> = (|| {
            for (table, _) in &check.tables {
                if !table_exists(&conn, table)? {
                    continue;
                }
                let sql = format!("DELETE FROM \"{table}\"");
                let changed = conn.execute(&sql, [])?;
                deleted_rows += changed;
                tables_cleared += 1;
            }
            conn.execute_batch("COMMIT;")?;
            Ok(())
        })();

        if let Err(e) = run_result {
            let _ = conn.execute_batch("ROLLBACK;");
            return Err(EraseError::Sqlite(e));
        }

        // VACUUM 必须在事务外执行，把释放的空闲页真正还给文件系统
        conn.execute_batch("VACUUM;")?;
    }

    let after_bytes = std::fs::metadata(&real)?.len();
    Ok(EraseOutcome {
        freed: before_bytes.saturating_sub(after_bytes),
        deleted_rows,
        tables_cleared,
    })
}

/// 从 `DELETE FROM xxx ...` 里抠表名。
#[must_use]
pub fn table_name(stmt: &str) -> Option<&str> {
    let upper = stmt.to_uppercase();
    let idx = upper.find("DELETE FROM ")?;
    let rest = &stmt[idx + "DELETE FROM ".len()..];
    let end = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(rest.len());
    if end == 0 {
        None
    } else {
        Some(&rest[..end])
    }
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, rusqlite::Error> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )?;
    Ok(exists)
}

fn count_rows_conn(conn: &Connection, table: &str) -> Option<u64> {
    if !table_exists(conn, table).ok()? {
        return None;
    }
    let sql = format!("SELECT COUNT(*) FROM \"{table}\"");
    let count: i64 = conn.query_row(&sql, [], |row| row.get(0)).ok()?;
    u64::try_from(count).ok()
}

/// 库能不能以独占方式打开。
fn is_locked(db: &str) -> bool {
    !agentsweep_fs::is_exclusively_openable(db)
}

/// 擦除动作给人的指引。
#[must_use]
pub fn guidance(browser: &str) -> String {
    format!(
        "用 {browser} 自己的「清除浏览数据」：它会同时处理索引、WAL 和云端同步；\
         直接改数据库会让浏览器里的旧记录还在显示"
    )
}

/// 擦除动作是否支持自动化执行（仅限显式选中的白名单项，永不预选）。
#[must_use]
pub fn is_automatable() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn scratch_db(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch")
            .join(format!("erase-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap();
        PathBuf::from(agentsweep_fs::short_path(&dir.to_string_lossy())).join(name)
    }

    #[test]
    fn extract_table_name() {
        assert_eq!(table_name("DELETE FROM urls"), Some("urls"));
        assert_eq!(
            table_name("DELETE FROM visits WHERE id > 0"),
            Some("visits")
        );
        assert_eq!(table_name("DELETE FROM autofill"), Some("autofill"));
    }

    #[test]
    fn extract_table_name_rejects_non_delete() {
        assert_eq!(table_name("SELECT * FROM urls"), None);
        assert_eq!(table_name(""), None);
    }

    #[test]
    fn extract_table_name_handles_lowercase() {
        assert_eq!(table_name("delete from urls"), Some("urls"));
    }

    #[test]
    fn preflight_rejects_missing_db() {
        let req = EraseRequest {
            db: r"D:\no\such\History".to_string(),
            statements: vec!["DELETE FROM urls".to_string()],
        };
        let c = preflight_erase(&req);
        assert!(!c.ok);
        assert!(c.reason.contains("不存在"));
    }

    #[test]
    fn preflight_rejects_empty_statements() {
        let req = EraseRequest {
            db: "History".to_string(),
            statements: Vec::new(),
        };
        assert!(!preflight_erase(&req).ok);
    }

    #[test]
    fn whitelist_blocks_credit_cards_and_meta_and_login_data() {
        let db = scratch_db("Web Data");
        let conn = Connection::open(&db).unwrap();
        conn.execute("CREATE TABLE credit_cards (guid TEXT)", []).unwrap();
        drop(conn);

        let bad_card = EraseRequest {
            db: db.to_string_lossy().to_string(),
            statements: vec!["DELETE FROM credit_cards".to_string()],
        };
        assert!(!preflight_erase(&bad_card).ok);

        let bad_file = EraseRequest {
            db: db.with_file_name("Login Data").to_string_lossy().to_string(),
            statements: vec!["DELETE FROM urls".to_string()],
        };
        assert!(!preflight_erase(&bad_file).ok);

        let bad_inject = EraseRequest {
            db: db.to_string_lossy().to_string(),
            statements: vec!["DELETE FROM autofill; DROP TABLE credit_cards".to_string()],
        };
        assert!(!preflight_erase(&bad_inject).ok);

        let _ = std::fs::remove_dir_all(db.parent().unwrap());
    }

    #[test]
    fn execute_erase_clears_rows_preserves_meta_and_shrinks_file() {
        let db = scratch_db("History");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE urls (id INTEGER PRIMARY KEY, url TEXT, title TEXT);
                 CREATE TABLE visits (id INTEGER PRIMARY KEY, url INTEGER);
                 CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
                 INSERT INTO meta VALUES ('version', '68');",
            )
            .unwrap();
            let big = "x".repeat(4096);
            let mut stmt = conn
                .prepare("INSERT INTO urls (url, title) VALUES (?1, ?2)")
                .unwrap();
            for i in 0..80 {
                stmt.execute((format!("https://example.com/{i}"), &big))
                    .unwrap();
            }
            conn.execute("INSERT INTO visits (url) VALUES (1)", [])
                .unwrap();
        }

        let before = std::fs::metadata(&db).unwrap().len();
        let req = EraseRequest {
            db: db.to_string_lossy().to_string(),
            statements: vec![
                "DELETE FROM urls".to_string(),
                "DELETE FROM visits".to_string(),
                // 不存在的表应容忍跳过，不报错
                "DELETE FROM keyword_search_terms".to_string(),
            ],
        };

        let pre = preflight_erase(&req);
        assert!(pre.ok);
        assert_eq!(pre.tables[0], ("urls".to_string(), Some(80)));
        assert_eq!(pre.tables[1], ("visits".to_string(), Some(1)));
        assert_eq!(pre.tables[2], ("keyword_search_terms".to_string(), None));

        let out = execute_erase(&req).unwrap();
        assert_eq!(out.deleted_rows, 81);
        assert_eq!(out.tables_cleared, 2);
        assert!(out.freed > 0, "VACUUM 后文件应当明显变小");

        let after = std::fs::metadata(&db).unwrap().len();
        assert!(after < before);

        // 验证 urls/visits 清零且 meta 完好无损
        let conn = Connection::open(&db).unwrap();
        let urls_left: i64 = conn
            .query_row("SELECT COUNT(*) FROM urls", [], |r| r.get(0))
            .unwrap();
        let meta_val: String = conn
            .query_row("SELECT value FROM meta WHERE key='version'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(urls_left, 0);
        assert_eq!(meta_val, "68");

        drop(conn);
        let _ = std::fs::remove_dir_all(db.parent().unwrap());
    }

    #[test]
    fn automatable_is_true() {
        assert!(is_automatable());
    }

    #[test]
    fn guidance_names_the_browser() {
        assert!(guidance("Chrome").contains("Chrome"));
        assert!(guidance("Edge").contains("清除浏览数据"));
    }
}
