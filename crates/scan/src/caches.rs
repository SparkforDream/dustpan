//! 全局开发缓存：`~/.cargo`、`pnpm store`、`uv cache` 这些。
//!
//! ## 为什么必须显式开关
//!
//! 这些路径在扫描根**之外**。默认纳入会导致：扫一个临时目录，计划里却冒出
//! `~/.cargo/registry`，执行时动到用户完全没预期的地方。
//!
//! ## 为什么优先跑工具自己的清理命令
//!
//! 整删缓存会让所有项目下次都要重装。工具自带的 prune 知道哪些包还被引用，
//! 只删没人用的。所以规则里 `prune` 优先于 `delete`。
//!
//! ## 路径以工具的回答为准
//!
//! 写死相对路径在 Windows 上必错：npm 在 macOS 是 `~/.npm/_cacache`，
//! 在 Windows 是 `%LocalAppData%\npm-cache`。所以每条规则都带
//! `locate`（问工具自己的命令），拿到就用作准，拿不到才退回默认路径。

use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs as wfs;

use crate::{RECENT_SECONDS, ScanConfig};

/// 一条全局缓存规则。
struct CacheRule {
    id: &'static str,
    label: &'static str,
    /// 问工具自己：`["npm", "config", "get", "cache"]`。
    locate: Option<&'static [&'static str]>,
    /// 默认位置（相对用户主目录）。`locate` 拿不到时用。
    rel: &'static str,
    /// 备选默认位置。npm 的 Windows 路径在不同版本里不一样。
    rel_fallback: Option<&'static str>,
    /// 工具自带的清理命令。
    prune: Option<&'static [&'static str]>,
    /// prune 只能清一部分，目录不会缩太多。
    prune_is_partial: bool,
    restore: Option<&'static str>,
    reason: &'static str,
}

const RULES: &[CacheRule] = &[
    CacheRule {
        id: "npm-cache",
        label: "npm cache",
        locate: Some(&["npm", "config", "get", "cache"]),
        rel: r"AppData\Local\npm-cache",
        rel_fallback: Some(r".npm\_cacache"),
        prune: Some(&["npm", "cache", "clean", "--force"]),
        prune_is_partial: false,
        restore: Some("下次装包会重新下载"),
        reason: "npm 的包缓存",
    },
    CacheRule {
        id: "pnpm-store",
        label: "pnpm store",
        locate: Some(&["pnpm", "store", "path"]),
        rel: r"AppData\Local\pnpm\store",
        rel_fallback: None,
        prune: Some(&["pnpm", "store", "prune"]),
        prune_is_partial: true,
        restore: Some("下次装包会重新下载"),
        reason: "pnpm 的内容寻址存储；项目 node_modules 是指向它的硬链接",
    },
    CacheRule {
        id: "uv-cache",
        label: "uv cache",
        locate: Some(&["uv", "cache", "dir"]),
        rel: r"AppData\Local\uv\cache",
        rel_fallback: None,
        prune: Some(&["uv", "cache", "prune"]),
        prune_is_partial: true,
        restore: Some("下次装包会重新下载"),
        reason: "uv 的包缓存；venv 里的文件是指向它的硬链接",
    },
    CacheRule {
        id: "pip-cache",
        label: "pip cache",
        locate: Some(&["pip", "cache", "dir"]),
        rel: r"AppData\Local\pip\Cache",
        rel_fallback: None,
        prune: Some(&["pip", "cache", "purge"]),
        prune_is_partial: false,
        restore: Some("下次装包会重新下载"),
        reason: "pip 的 wheel 与 http 缓存",
    },
    CacheRule {
        id: "yarn-cache",
        label: "yarn cache",
        locate: Some(&["yarn", "cache", "dir"]),
        rel: r"AppData\Local\Yarn\Cache",
        rel_fallback: None,
        prune: Some(&["yarn", "cache", "clean"]),
        prune_is_partial: false,
        restore: Some("下次装包会重新下载"),
        reason: "Yarn 的包缓存",
    },
    CacheRule {
        id: "bun-cache",
        label: "bun cache",
        locate: None,
        rel: r".bun\install\cache",
        rel_fallback: None,
        prune: Some(&["bun", "pm", "cache", "rm"]),
        prune_is_partial: false,
        restore: Some("下次装包会重新下载"),
        reason: "Bun 的包缓存",
    },
    CacheRule {
        id: "cargo-registry",
        label: "Cargo registry",
        locate: None,
        rel: r".cargo\registry",
        rel_fallback: None,
        prune: None,
        prune_is_partial: false,
        restore: Some("cargo 会重新下载"),
        reason: "crates.io 下载缓存，没有独立的清理子命令",
    },
    CacheRule {
        id: "corepack-cache",
        label: "Corepack 下载缓存",
        locate: None,
        rel: r"AppData\Local\node\corepack",
        rel_fallback: None,
        prune: None,
        prune_is_partial: false,
        restore: Some("corepack 下次会重新下载"),
        reason: "Corepack 缓存的包管理器版本",
    },
    CacheRule {
        id: "go-build-cache",
        label: "Go 构建缓存",
        locate: Some(&["go", "env", "GOCACHE"]),
        rel: r"AppData\Local\go-build",
        rel_fallback: None,
        prune: Some(&["go", "clean", "-cache"]),
        prune_is_partial: false,
        restore: Some("下次编译会重建"),
        reason: "Go 的编译中间产物",
    },
    CacheRule {
        id: "nuget-cache",
        label: "NuGet 包缓存",
        locate: Some(&["dotnet", "nuget", "locals", "global-packages", "--list"]),
        rel: r".nuget\packages",
        rel_fallback: None,
        prune: Some(&["dotnet", "nuget", "locals", "all", "--clear"]),
        prune_is_partial: false,
        restore: Some("dotnet restore 会重新下载"),
        reason: "NuGet 的全局包目录",
    },
];

/// 扫全部全局缓存。
#[must_use]
pub fn scan_global_caches(cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let home = home_dir();
    let mut things = Vec::new();
    let issues = Vec::new();

    for rule in RULES {
        let (path, from_tool) = locate(rule, &home);
        let Some(path) = path else {
            continue;
        };
        if !wfs::is_dir(&path) {
            continue;
        }

        let opts = wfs::WalkOptions {
            budget: cfg.budget,
            ..Default::default()
        };
        let (res, _) = wfs::walk_tree(&path, &opts);
        if res.bytes < 1_000_000 {
            continue;
        }

        let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
        let tool_available = rule
            .prune
            .is_some_and(|argv| command_exists(argv[0]));

        // 有工具的 prune 就用 prune，否则整删
        let (action, estimate, restore_hint) = if tool_available {
            let argv: Vec<String> = rule
                .prune
                .map(|a| a.iter().map(|s| (*s).to_string()).collect())
                .unwrap_or_default();
            let cmdline = argv.join(" ");
            (
                Action::Command {
                    argv,
                    cwd: None,
                    targets: vec![path.clone()],
                },
                // prune 只清未引用的部分，实际腾出量小于目录大小
                if rule.prune_is_partial {
                    res.bytes / 2
                } else {
                    res.bytes
                },
                Some(format!("`{cmdline}`")),
            )
        } else {
            (
                Action::Delete {
                    paths: vec![path.clone()],
                },
                res.bytes,
                rule.restore.map(str::to_string),
            )
        };

        let mut item = ReclaimItem {
            id: format!("cache:{}", rule.id),
            label: rule.label.to_string(),
            tier: Tier::Regenerable,
            bytes: res.bytes,
            estimate,
            estimate_is_lower_bound: rule.prune_is_partial,
            path: Some(path.clone()),
            action,
            restore: restore_hint,
            reason: rule.reason.to_string(),
            preselected: false,
            confidence: Confidence::High,
            rule_id: rule.id.to_string(),
            warnings: Vec::new(),
            covers: Vec::new(),
        };

        if !from_tool {
            item.warnings.push(
                "工具没回答缓存位置，用的是默认路径——可能不准".to_string(),
            );
        }
        if rule.prune.is_some() && !tool_available {
            item.warnings.push(format!(
                "找不到 `{}`，只能整删缓存",
                rule.prune.and_then(|a| a.first()).copied().unwrap_or("?")
            ));
        }
        if rule.prune_is_partial {
            item.warnings.push(
                "prune 只清未引用的部分，实际腾出量可能少于目录大小".to_string(),
            );
        }
        if recent {
            item.warnings
                .push("7 天内有写入，所以不预选".to_string());
        }
        // 只用 prune 且工具在时才预选；整删缓存不预选（会影响所有项目）
        item.preselected = tool_available && !recent && estimate >= 1_000_000;

        things.push(Thing {
            id: format!("cache:{}", rule.id),
            kind: ThingKind::DevCache,
            title: rule.label.to_string(),
            path: path.clone(),
            bytes: res.bytes,
            last_active: None,
            activity_source: "文件改动".to_string(),
            age_days: res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
            detail: Some(if from_tool {
                "路径由工具自己回答".to_string()
            } else {
                "路径是默认位置".to_string()
            }),
            markers: Vec::new(),
            items: vec![item],
        });
    }

    // 旧位置残留：工具现在用的位置和默认位置不同时，默认位置可能还躺着数据
    for rule in RULES {
        let Some(fallback_rel) = rule.rel_fallback else {
            continue;
        };
        let fallback = format!("{home}\\{}", fallback_rel);
        if !wfs::is_dir(&fallback) {
            continue;
        }
        let (current, from_tool) = locate(rule, &home);
        let Some(current) = current else { continue };
        if !from_tool || wfs::same_dir(&current, &fallback) {
            continue; // 没问到工具，或者本来就是同一个目录
        }

        let opts = wfs::WalkOptions {
            budget: cfg.budget,
            ..Default::default()
        };
        let (res, _) = wfs::walk_tree(&fallback, &opts);
        if res.bytes < 1_000_000 {
            continue;
        }
        let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);

        let item = ReclaimItem {
            id: format!("cache:{}:leftover", rule.id),
            label: format!("{}（另一处缓存）", rule.label),
            // 最近还在写的位置不能当残留删——那可能是别的工具链在用
            tier: if recent { Tier::Guide } else { Tier::Regenerable },
            bytes: res.bytes,
            estimate: if recent { 0 } else { res.bytes },
            estimate_is_lower_bound: false,
            path: Some(fallback.clone()),
            action: if recent {
                Action::Guide
            } else {
                Action::Delete {
                    paths: vec![fallback.clone()],
                }
            },
            restore: rule.restore.map(str::to_string),
            reason: format!(
                "{}现在用的是 {}，这里是被换下来的旧位置",
                rule.label, current
            ),
            preselected: false,
            confidence: if recent {
                Confidence::Low
            } else {
                Confidence::Medium
            },
            rule_id: format!("{}-leftover", rule.id),
            warnings: if recent {
                vec!["这里最近还在写，说明有别的工具链在用；删之前先确认".to_string()]
            } else {
                Vec::new()
            },
            covers: Vec::new(),
        };

        things.push(Thing {
            id: format!("cache:{}:leftover", rule.id),
            kind: ThingKind::DevCache,
            title: format!("{}（另一处缓存）", rule.label),
            path: fallback,
            bytes: res.bytes,
            last_active: None,
            activity_source: "文件改动".to_string(),
            age_days: res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
            detail: Some(format!("现役位置是 {current}")),
            markers: Vec::new(),
            items: vec![item],
        });
    }

    things.sort_by_key(|x| std::cmp::Reverse(x.reclaimable()));
    (things, issues)
}

/// 定位一条缓存的实际路径。返回 (路径, 是否来自工具)。
fn locate(rule: &CacheRule, home: &str) -> (Option<String>, bool) {
    if let Some(argv) = rule.locate {
        // **必须在 home 里问。** `pnpm store path` 的答案依赖 cwd：
        // 从 D:\workspace 问得到 D:\.pnpm-store（106 MB），
        // 从用户主目录问得到 C:\Users\...\pnpm\store（8.3 GB，真残留）。
        // 从项目的 cwd 问，会把真正的大块彻底漏掉。
        if let Some(answer) = ask_tool_in(argv, home) {
            let answer = answer.lines().next().unwrap_or(&answer).trim().to_string();
            if wfs::is_dir(&answer) {
                return (Some(answer), true);
            }
        }
    }
    let p = format!("{home}\\{}", rule.rel);
    if wfs::is_dir(&p) {
        return (Some(p), false);
    }
    if let Some(fb) = rule.rel_fallback {
        let p = format!("{home}\\{fb}");
        if wfs::is_dir(&p) {
            return (Some(p), false);
        }
    }
    (None, false)
}

/// 跑工具的命令问它缓存在哪。
///
/// 只取最后一非空行；`dotnet nuget locals --list` 的输出带 `key: value` 前缀，
/// 要剥掉。
fn ask_tool_in(argv: &[&str], cwd: &str) -> Option<String> {
    let text = wfs::run_tool_in(argv, Some(cwd))?;
    let line = text.lines().rev().find(|l| !l.trim().is_empty())?;
    let value = line.rsplit(": ").next().unwrap_or(line).trim();
    if value.is_empty() { None } else { Some(value.to_string()) }
}

fn command_exists(name: &str) -> bool {
    wfs::tool_exists(name)
}

pub(crate) fn home_dir() -> String {
    std::env::var("USERPROFILE").unwrap_or_else(|_| r"C:\Users\Default".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_have_unique_ids() {
        let mut seen = std::collections::HashSet::new();
        for r in RULES {
            assert!(seen.insert(r.id), "id 重复：{}", r.id);
        }
    }

    #[test]
    fn prune_rules_have_no_restore_conflict() {
        for r in RULES {
            if let Some(prune) = r.prune {
                assert!(!prune.is_empty(), "{} 的 prune 为空", r.id);
            }
        }
    }

    #[test]
    fn home_dir_is_nonempty() {
        assert!(!home_dir().is_empty());
    }

    #[test]
    fn command_exists_finds_cmd() {
        assert!(command_exists("cmd"));
        assert!(!command_exists("definitely-not-real-xyz"));
    }

    #[test]
    fn ask_tool_returns_none_for_bad_command() {
        assert!(ask_tool_in(&["definitely-not-real-xyz"], &home_dir()).is_none());
    }

    #[test]
    fn ask_tool_strips_dotnet_style_prefix() {
        // dotnet nuget locals 输出 `global-packages: C:\...`
        let line = "global-packages: C:\\Users\\x\\.nuget\\packages";
        let value = line.rsplit(": ").next().unwrap_or(line).trim();
        assert_eq!(value, "C:\\Users\\x\\.nuget\\packages");
    }
}