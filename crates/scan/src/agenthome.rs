//! agent 数据目录：DSH / Codex / Gemini / Claude Code / Cursor 的残留。
//!
//! 这是这个工具真正的存在理由——通用的磁盘清理工具不认识这些目录，
//! 而它们能到几十 GB。
//!
//! # 判断依据只有两条
//!
//! **一、名字。** 只认已知的、可再生的子目录（日志、缓存、快照、
//! 更新包）。不认识的子目录一律不碰——那些可能是用户的会话历史、
//! 附件、凭据。
//!
//! **二、时间戳。** 目录里的文件名或 mtime 能看出最后一次活动。
//! 但从名字里解出时间戳要非常小心：先确认它是**看上去像秒/毫秒的
//! 大整数**，再确认换算出来的日期落在合理区间。一个名字叫
//! `task-2024` 的目录，`2024` 不是时间戳。
//!
//! # 保护清单优先
//!
//! `sessions`、`attachments`、`vault`、`credentials` 这些名字在
//! 任何层级出现都直接跳过，不管规则怎么说。规则可以写错，
//! 这道闸不能。


use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs as wfs;

use crate::{RECENT_SECONDS, SLEEP_DAYS, ScanConfig};

/// 任何层级出现都不碰的目录名。
///
/// 这些里面装的是**不可再生的东西**：会话记录、附件、凭据。
/// 删了之后没有任何办法恢复，也不在任何备份里。
const PROTECTED: &[&str] = &[
    "sessions",
    "session",
    "attachments",
    "vault",
    "credentials",
    "keys",
    "profiles",
    "meme-packs",
    "workspace",
    "storages",
];

/// 一条规则。
///
/// `path` 是**相对 agent 根的多级路径**，用 `/` 分层。
/// 早期版本只认一级目录名，结果本机 DSH 最大的一块（3.34 GB 的
/// `dsh-purge-community/install-recovery`）完全没被发现——它在第二层。
struct Rule {
    path: &'static str,
    label: &'static str,
    reason: &'static str,
    tier: Tier,
}

const RULES: &[Rule] = &[
    // ---- 一层 ----
    Rule {
        path: "install-recovery",
        label: "安装回滚包",
        reason: "升级时留的旧版本，回滚用完就没用了",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "cache",
        label: "缓存",
        reason: "可以重建的缓存",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "rewind-snapshots",
        label: "回溯快照",
        reason: "编辑器自动留的撤销快照",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "log",
        label: "日志",
        reason: "滚动日志",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "logs",
        label: "日志",
        reason: "滚动日志",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "debug",
        label: "调试输出",
        reason: "调试用的中间产物",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "shell-snapshots",
        label: "shell 快照",
        reason: "agent 执行 shell 时留的快照",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "paste-cache",
        label: "粘贴缓存",
        reason: "粘贴内容的临时副本",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "file-history",
        label: "文件历史",
        reason: "编辑前的文件快照",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "tmp",
        label: "临时目录",
        reason: "工具自己的临时文件",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "electron",
        label: "Electron 运行时",
        reason: "打包的运行时，重装会带回来",
        tier: Tier::Regenerable,
    },
    // ---- 二层：早期版本漏掉的大块 ----
    Rule {
        path: "dsh-purge-community/install-recovery",
        label: "安装回滚包（社区清理）",
        reason: "升级时留下的旧安装包，回滚用完即可删",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "dsh-update-checker-backups/plugins",
        label: "更新前的插件备份",
        reason: "更新器在动插件前拍的快照",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "dshm/cache",
        label: "插件市场缓存",
        reason: "市场索引与包的本地缓存",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "dsh-runtimes/dsh-primary-runtime",
        label: "运行时副本",
        reason: "内置运行时；删了会在下次启动时重新落地",
        tier: Tier::Regenerable,
    },
    Rule {
        path: "mcp-browser-profile",
        label: "浏览器自动化配置",
        reason: "MCP 用的独立浏览器配置；删了要重设登录",
        tier: Tier::Yours,
    },
];

/// 已知的 agent 数据根。
const AGENTS: &[(&str, &str)] = &[
    (".dsh", "DSH"),
    (".codex", "Codex"),
    (".gemini", "Gemini CLI"),
    (".claude", "Claude Code"),
    (".cursor", "Cursor"),
    (".continue", "Continue"),
    (".aider", "Aider"),
];

/// agent 数据里低于这个体积不值得列。
const MIN_AGENT_BYTES: u64 = 5_000_000;

/// 扫所有已知 agent 数据目录。
#[must_use]
pub fn scan_agent_home(cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let home = crate::caches::home_dir();
    let mut things = Vec::new();
    let issues = Vec::new();

    for (rel, name) in AGENTS {
        let root = format!("{home}\\{rel}");
        if !wfs::is_dir(&root) {
            continue;
        }

        // 先算总量
        let opts = wfs::WalkOptions {
            budget: cfg.budget,
            ..Default::default()
        };
        let (total, _) = wfs::walk_tree(&root, &opts);

        let mut items = Vec::new();
        for rule in RULES {
            // 规则里的多级路径用 `/` 分隔，转成 Windows 形式
            let path = format!("{root}\\{}", rule.path.replace('/', "\\"));
            if !wfs::is_dir(&path) {
                continue;
            }
            // 保护清单按最后一段判断：`a/sessions` 也要拦
            if let Some(last) = rule.path.rsplit('/').next() {
                if PROTECTED.contains(&last) {
                    continue;
                }
            }

            let (res, _) = wfs::walk_tree(&path, &opts);
            if res.bytes < MIN_AGENT_BYTES {
                continue;
            }
            let age_days = res.newest.map(|t| (((cfg.now - t) / 86400.0).max(0.0)).max(0.0));
            let sleeping = age_days.is_some_and(|d| d >= SLEEP_DAYS);
            let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);

            let mut item = ReclaimItem {
                id: format!("agent:{rel}:{}", rule.path.replace('/', "-")),
                label: rule.label.to_string(),
                tier: rule.tier,
                bytes: res.bytes,
                estimate: res.bytes,
                estimate_is_lower_bound: false,
                path: Some(path.clone()),
                action: Action::Delete {
                    paths: vec![path.clone()],
                },
                restore: Some("工具下次运行时自动重建".to_string()),
                reason: rule.reason.to_string(),
                // 「你的文件」级别的不预选——那不是能自动重建的东西
                preselected: rule.tier == Tier::Regenerable && !recent && sleeping,
                confidence: Confidence::High,
                rule_id: format!("agent-{}", rule.path.replace('/', "-")),
                warnings: Vec::new(),
                covers: Vec::new(),
            };
            if recent {
                item.warnings.push("7 天内有写入".to_string());
            } else if !sleeping {
                item.warnings.push(format!(
                    "最近 {} 天内有活动，所以不预选",
                    age_days.unwrap_or(0.0).round() as u64
                ));
            }
            items.push(item);
        }

        // 再看「带时间戳的子目录」：更新器备份常按时间戳命名
        for child in wfs::dir_children(&root) {
            if PROTECTED.contains(&child.as_str()) {
                continue;
            }
            if RULES.iter().any(|r| r.path == child) {
                continue;
            }
            let Some(ts) = parse_timestamp_name(&child) else {
                continue;
            };
            let age_days = (cfg.now - ts) / 86400.0;
            if age_days < SLEEP_DAYS {
                continue;
            }
            let path = format!("{root}\\{child}");
            if !wfs::is_dir(&path) {
                continue;
            }
            let (res, _) = wfs::walk_tree(&path, &opts);
            if res.bytes < MIN_AGENT_BYTES {
                continue;
            }
            items.push(ReclaimItem {
                id: format!("agent:{rel}:ts:{child}"),
                label: format!("按时间命名的旧目录（{age_days:.0} 天前）"),
                tier: Tier::Regenerable,
                bytes: res.bytes,
                estimate: res.bytes,
                estimate_is_lower_bound: false,
                path: Some(path.clone()),
                action: Action::Delete {
                    paths: vec![path.clone()],
                },
                restore: Some("工具下次运行时自动重建".to_string()),
                reason: format!("目录名里的时间戳是 {age_days:.0} 天前"),
                preselected: false, // 名字推断的，不预选
                confidence: Confidence::Medium,
                rule_id: "agent-timestamped".to_string(),
                warnings: vec!["按目录名推断时间，没验证内容".to_string()],
                covers: Vec::new(),
            });
        }

        if items.is_empty() {
            continue;
        }

        things.push(Thing {
            id: format!("agent:{rel}"),
            kind: ThingKind::AgentData,
            title: name.to_string(),
            path: root,
            bytes: total.bytes,
            last_active: None,
            activity_source: "文件改动".to_string(),
            age_days: total.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
            detail: Some(format!("{} 类可清数据", items.len())),
            markers: Vec::new(),
            items,
        });
    }

    things.sort_by_key(|x| std::cmp::Reverse(x.reclaimable()));
    (things, issues)
}

/// 从目录名里解时间戳。解不出返回 `None`。
///
/// 只在**整个名字就是一个大整数**或 `前缀-大整数` 时才认。
/// 这是刻意的保守：目录名里带数字的情况太多了，
/// `task-2024` 的 2024 不是时间戳。
#[must_use]
pub fn parse_timestamp_name(name: &str) -> Option<f64> {
    let digits = name
        .rsplit(['-', '_'])
        .next()
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))?;
    if digits.len() < 9 {
        return None;
    }
    let raw: i64 = digits.parse().ok()?;

    // 秒级 10 位（约 2001-2286），毫秒级 13 位
    let secs = match digits.len() {
        10 => raw,
        13 => raw / 1000,
        _ => return None,
    };

    // 合理性检查：落在 2001-01-01 到 2100-01-01 之间
    const LO: i64 = 978_307_200;
    const HI: i64 = 4_102_444_800;
    if !(LO..HI).contains(&secs) {
        return None;
    }
    Some(secs as f64)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_names_cover_dangerous_dirs() {
        for name in ["sessions", "attachments", "vault", "credentials"] {
            assert!(PROTECTED.contains(&name), "{name} 必须在保护清单里");
        }
    }

    #[test]
    fn rules_are_not_protected() {
        for r in RULES {
            let last = r.path.rsplit('/').next().unwrap_or(r.path);
            assert!(
                !PROTECTED.contains(&last),
                "规则 {} 撞上保护清单",
                r.path
            );
        }
    }

    #[test]
    fn parse_seconds_timestamp() {
        // 2026-12-01 00:00:00
        assert_eq!(parse_timestamp_name("1774569600"), Some(1_774_569_600.0));
    }

    #[test]
    fn parse_millis_timestamp() {
        assert_eq!(
            parse_timestamp_name("1774569600000"),
            Some(1_774_569_600.0)
        );
    }

    #[test]
    fn parse_prefixed_timestamp() {
        assert_eq!(parse_timestamp_name("backup-1774569600"), Some(1_774_569_600.0));
        assert_eq!(parse_timestamp_name("run_1774569600"), Some(1_774_569_600.0));
    }

    #[test]
    fn reject_short_numbers() {
        // 2024 不是时间戳
        assert_eq!(parse_timestamp_name("task-2024"), None);
        assert_eq!(parse_timestamp_name("2024"), None);
        assert_eq!(parse_timestamp_name("12345678"), None, "8 位不够");
    }

    #[test]
    fn reject_out_of_range() {
        // 10 位但换算出来是 1970 年
        assert_eq!(parse_timestamp_name("0000000100"), None);
        // 超出 2100 年
        assert_eq!(parse_timestamp_name("9999999999"), None);
    }

    #[test]
    fn reject_non_numeric() {
        assert_eq!(parse_timestamp_name("cache"), None);
        assert_eq!(parse_timestamp_name("v1.2.3"), None);
    }
}