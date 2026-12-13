//! WSL2 / Docker Desktop 虚拟磁盘（`.vhdx`）只读体检。
//!
//! Windows AI 与开发机 C 盘爆红的头号隐形大户往往不是普通缓存，而是动态膨胀后
//! 不会自动缩容的 `ext4.vhdx` / `docker_data.vhdx`（动辄 30–100 GB）。
//!
//! ## 安全红线
//!
//! - 永远只产出 `Tier::Guide` + `Action::Guide`（`estimate = 0`，`preselected = false`）。
//! - 绝不尝试删除或直接挂载修改 `.vhdx`——删掉它等于抹平整个 Linux 发行版或容器卷。
//! - 仅负责零开销精准发现，并把可一键复制的 `wsl --shutdown` + `Optimize-VHD` / `diskpart`
//!   瘦身指引交给人手工核验后执行。

use std::collections::HashSet;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, Instant};

use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier, human};
use agentsweep_fs as wfs;

use crate::ScanConfig;

/// 默认虚拟磁盘列出门槛（100 MB）。低于此值的空发行版无需打扰。
pub const MIN_VHDX_BYTES: u64 = 100_000_000;

/// 一个待体检的 `.vhdx` 候选。
#[derive(Debug, Clone, PartialEq, Eq)]
struct VhdxCandidate {
    /// 人类可读的发行版或组件名（如 `Ubuntu-24.04` / `Docker Desktop`）。
    name: String,
    /// `.vhdx` 绝对路径。
    path: String,
    /// 是否属于 Docker Desktop 虚拟磁盘。
    is_docker: bool,
    /// 发现来源说明。
    source: &'static str,
}

/// 解析 `reg.exe query HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss /s` 输出，
/// 提取每个子键的 `(DistributionName, BasePath)`。
#[must_use]
pub fn parse_lxss_registry(output: &str) -> Vec<(String, String)> {
    let mut results = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut cur_base: Option<String> = None;

    let flush = |name: &mut Option<String>,
                 base: &mut Option<String>,
                 out: &mut Vec<(String, String)>| {
        if let (Some(n), Some(b)) = (name.take(), base.take()) {
            let cleaned = strip_win_prefix(&b);
            if !n.is_empty() && !cleaned.is_empty() {
                out.push((n, cleaned));
            }
        } else {
            *name = None;
            *base = None;
        }
    };

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("HKEY_") || line.starts_with("HKCU\\") {
            flush(&mut cur_name, &mut cur_base, &mut results);
            continue;
        }
        if let Some(val) = parse_reg_value(line, "DistributionName") {
            cur_name = Some(val);
        } else if let Some(val) = parse_reg_value(line, "BasePath") {
            cur_base = Some(val);
        }
    }
    flush(&mut cur_name, &mut cur_base, &mut results);
    results
}

fn parse_reg_value(line: &str, key: &str) -> Option<String> {
    let rest = line.strip_prefix(key)?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let after_key = rest.trim_start();
    // REG_SZ / REG_EXPAND_SZ 后跟空白与值
    let type_end = after_key.find(char::is_whitespace)?;
    let val = after_key[type_end..].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

fn strip_win_prefix(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"');
    let stripped = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix(r"\??\"))
        .unwrap_or(trimmed);
    stripped.trim_end_matches(['\\', '/']).to_string()
}

fn looks_like_docker(name: &str, path: &str) -> bool {
    let n = name.to_lowercase();
    let p = path.to_lowercase();
    n.contains("docker") || p.contains(r"\docker\wsl\") || p.ends_with("docker_data.vhdx")
}

/// 收集某 BasePath 目录下的 `.vhdx` 文件（仅查直接子项，不递归）。
fn collect_vhdx_in_dir(dir: &str, label: &str, source: &'static str, out: &mut Vec<VhdxCandidate>) {
    if !wfs::is_dir(dir) {
        return;
    }
    for child in wfs::dir_children(dir) {
        if child.to_lowercase().ends_with(".vhdx") {
            let full = format!("{}\\{child}", dir.trim_end_matches(['\\', '/']));
            if wfs::is_file(&full) {
                let is_docker = looks_like_docker(label, &full);
                out.push(VhdxCandidate {
                    name: label.to_string(),
                    path: full,
                    is_docker,
                    source,
                });
            }
        }
    }
}

/// 收集本机所有已知 WSL2 / Docker Desktop `.vhdx` 候选路径。
fn discover_vhdx_candidates() -> Vec<VhdxCandidate> {
    let mut out = Vec::new();

    // 1. 注册表 Lxss（权威来源，兼容已迁移至 D/E 盘的发行版）
    if let Some(reg_out) = wfs::run_tool(&[
        "reg.exe",
        "query",
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss",
        "/s",
    ]) {
        for (distro, base_path) in parse_lxss_registry(&reg_out) {
            collect_vhdx_in_dir(&base_path, &distro, "WSL 注册表", &mut out);
        }
    }

    // 2. Docker Desktop 常见独立数据盘位置（含 4.30+ 的 docker_data.vhdx）
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        let local_app = local_app.trim_end_matches(['\\', '/']);
        let docker_known = [
            (
                format!(r"{local_app}\Docker\wsl\disk\docker_data.vhdx"),
                "Docker Desktop 数据盘",
            ),
            (
                format!(r"{local_app}\Docker\wsl\data\ext4.vhdx"),
                "Docker Desktop (docker-desktop-data)",
            ),
            (
                format!(r"{local_app}\Docker\wsl\main\ext4.vhdx"),
                "Docker Desktop (docker-desktop)",
            ),
        ];
        for (p, label) in docker_known {
            if wfs::is_file(&p) {
                out.push(VhdxCandidate {
                    name: label.to_string(),
                    path: p,
                    is_docker: true,
                    source: "Docker Desktop 默认路径",
                });
            }
        }

        // 3. Store 版 WSL 发行版兜底（仅扫一层 Packages\*\LocalState\ext4.vhdx）
        let pkgs_root = format!(r"{local_app}\Packages");
        if wfs::is_dir(&pkgs_root) {
            for pkg in wfs::dir_children(&pkgs_root) {
                let candidate = format!(r"{pkgs_root}\{pkg}\LocalState\ext4.vhdx");
                if wfs::is_file(&candidate) {
                    let friendly = pkg.split('_').next().unwrap_or(&pkg);
                    out.push(VhdxCandidate {
                        name: friendly.to_string(),
                        path: candidate,
                        is_docker: false,
                        source: "Microsoft Store WSL 包目录",
                    });
                }
            }
        }
    }

    out
}

/// 构造可一键复制的压缩/瘦身指引命令。
fn build_compact_guide(path: &str, is_docker: bool) -> String {
    if is_docker {
        format!(
            "# 1. 先清理无用镜像、停止的容器与构建缓存\n\
             docker system prune -af\n\
             # 2. 退出 Docker Desktop 并关闭全部 WSL 实例\n\
             wsl --shutdown\n\
             # 3. 管理员 PowerShell 执行虚拟磁盘压缩（专业版/企业版）\n\
             Optimize-VHD -Path \"{path}\" -Mode Full\n\
             # 若提示无 Optimize-VHD（家庭版），可用管理员 CMD 运行 diskpart：\n\
             # select vdisk file=\"{path}\"\n\
             # attach vdisk readonly\n\
             # compact vdisk\n\
             # detach vdisk"
        )
    } else {
        format!(
            "# 1. 先关闭所有正在运行的 WSL 终端与服务\n\
             wsl --shutdown\n\
             # 2. 管理员 PowerShell 执行虚拟磁盘压缩（专业版/企业版）\n\
             Optimize-VHD -Path \"{path}\" -Mode Full\n\
             # 若提示无 Optimize-VHD（家庭版），可用管理员 CMD 运行 diskpart：\n\
             # select vdisk file=\"{path}\"\n\
             # attach vdisk readonly\n\
             # compact vdisk\n\
             # detach vdisk"
        )
    }
}

/// 读取单个 `.vhdx` 的物理磁盘占用、逻辑大小与最近修改时间。
fn measure_vhdx(path: &str) -> Option<(u64, u64, Option<f64>)> {
    if let Some(info) = wfs::file_info(path) {
        let physical = if info.alloc > 0 {
            info.alloc
        } else {
            info.logical
        };
        return Some((physical, info.logical, Some(info.mtime)));
    }
    let meta = std::fs::metadata(wfs::long_path(path)).ok()?;
    let logical = meta.file_size();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64());
    Some((logical, logical, mtime))
}

fn scan_candidates(candidates: Vec<VhdxCandidate>, cfg: &ScanConfig) -> Vec<Thing> {
    let exclude_keys = wfs::prepare_exclude_keys(&cfg.exclude_paths);
    let mut seen: HashSet<String> = HashSet::new();
    let mut things = Vec::new();

    for cand in candidates {
        if wfs::is_excluded(&cand.path, &exclude_keys) {
            continue;
        }
        let key = wfs::normalize_match_key(&wfs::real_path(&cand.path));
        if !seen.insert(key) {
            continue;
        }
        let Some((physical, logical, mtime)) = measure_vhdx(&cand.path) else {
            continue;
        };
        if physical < cfg.min_vhdx_bytes {
            continue;
        }

        let age_days = mtime.map(|t| ((cfg.now - t) / 86400.0).max(0.0));
        let file_name = Path::new(&cand.path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("ext4.vhdx");

        let sparse_note = if logical > physical.saturating_add(physical / 10) {
            format!("（逻辑大小 {}，NTFS 实际占用 {}）", human(logical), human(physical))
        } else {
            String::new()
        };

        let title = if cand.is_docker {
            format!("Docker 虚拟磁盘 · {}", cand.name)
        } else {
            format!("WSL2 虚拟磁盘 · {}", cand.name)
        };

        let reason = if cand.is_docker {
            format!(
                "Docker Desktop 动态虚拟磁盘 {file_name} 当前占用了 {}{}。容器与镜像删除后 .vhdx 不会自动缩容，需先 prune 再关闭 WSL 并执行压缩。",
                human(physical),
                sparse_note
            )
        } else {
            format!(
                "WSL2 发行版「{}」的动态虚拟磁盘 {file_name} 当前占用了 {}{}。Linux 内删文件后宿主机 .vhdx 不会自动归还空间，需关闭 WSL 后手动压缩。",
                cand.name,
                human(physical),
                sparse_note
            )
        };

        let slug = cand
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>();

        let item = ReclaimItem {
            id: format!("vhdx:{slug}:{file_name}"),
            label: format!("{file_name} 虚拟磁盘瘦身指引"),
            tier: Tier::Guide,
            bytes: physical,
            estimate: 0,
            estimate_is_lower_bound: false,
            path: Some(cand.path.clone()),
            action: Action::Guide,
            restore: Some(build_compact_guide(&cand.path, cand.is_docker)),
            reason,
            preselected: false,
            confidence: Confidence::High,
            rule_id: if cand.is_docker {
                "vhdx-docker".to_string()
            } else {
                "vhdx-wsl2".to_string()
            },
            warnings: vec![
                "切勿直接删除 .vhdx 文件，否则会彻底丢失该 WSL 发行版或全部 Docker 容器卷数据。".to_string(),
                "执行 wsl --shutdown 前请先保存 WSL 内未提交工作并退出 Docker Desktop。".to_string(),
            ],
            covers: Vec::new(),
        };

        let parent_dir = Path::new(&cand.path)
            .parent()
            .and_then(|p| p.to_str())
            .unwrap_or(&cand.path)
            .to_string();

        things.push(Thing {
            id: format!("vhdx:{slug}"),
            kind: ThingKind::VirtualDisk,
            title,
            path: parent_dir,
            bytes: physical,
            last_active: None,
            activity_source: cand.source.to_string(),
            age_days,
            detail: Some(format!("仅只读体检 · {file_name}")),
            markers: vec![if cand.is_docker {
                "Docker VHDX".to_string()
            } else {
                "WSL2 VHDX".to_string()
            }],
            items: vec![item],
        });
    }

    things.sort_by_key(|t| std::cmp::Reverse(t.bytes));
    things
}

/// 解析 Docker CLI 输出的体积字符串（如 `12.4GB (85%)`、`480MB`、`1.2kB`）为字节数。
#[must_use]
pub fn parse_docker_size(raw: &str) -> u64 {
    let token = raw.split_whitespace().next().unwrap_or("").trim();
    if token.is_empty() || token == "0B" {
        return 0;
    }
    let split_idx = token
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(token.len());
    let num: f64 = token[..split_idx].parse().unwrap_or(0.0);
    let unit = token[split_idx..].trim().to_ascii_lowercase();
    let mult = match unit.as_str() {
        "b" | "" => 1.0,
        "kb" | "kib" => 1_000.0,
        "mb" | "mib" => 1_000_000.0,
        "gb" | "gib" => 1_000_000_000.0,
        "tb" | "tib" => 1_000_000_000_000.0,
        _ => 1.0,
    };
    (num * mult).max(0.0) as u64
}

/// 解析 `docker system df --format "{{json .}}"` 的 NDJSON 输出，生成 BuildKit 与悬空镜像清理项。
#[must_use]
pub fn parse_docker_df_ndjson(output: &str, min_bytes: u64) -> Option<Thing> {
    let mut items = Vec::new();
    let mut total_bytes = 0u64;

    for line in output.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        let kind = val.get("Type").and_then(|v| v.as_str()).unwrap_or("");
        let reclaimable_raw = val
            .get("Reclaimable")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let size_raw = val.get("Size").and_then(|v| v.as_str()).unwrap_or("");
        let reclaimable = parse_docker_size(reclaimable_raw);
        let size = parse_docker_size(size_raw).max(reclaimable);
        if reclaimable < min_bytes {
            continue;
        }
        total_bytes = total_bytes.saturating_add(size);

        if kind.eq_ignore_ascii_case("Build Cache") {
            items.push(ReclaimItem {
                id: "docker:build-cache".to_string(),
                label: "Docker BuildKit 构建缓存".to_string(),
                tier: Tier::Regenerable,
                bytes: size,
                estimate: reclaimable,
                estimate_is_lower_bound: false,
                path: None,
                action: Action::Command {
                    argv: vec![
                        "docker".to_string(),
                        "builder".to_string(),
                        "prune".to_string(),
                        "-f".to_string(),
                    ],
                    cwd: None,
                    targets: Vec::new(),
                },
                restore: Some("下次 docker build 会按需重新构建缓存层".to_string()),
                reason: format!(
                    "docker system df 报告 Build Cache 可回收 {reclaimable_raw}，清理不影响运行中的容器与已有镜像"
                ),
                preselected: false,
                confidence: Confidence::High,
                rule_id: "docker-build-cache".to_string(),
                warnings: vec![
                    "清理后若需把宿主机 docker_data.vhdx 体积真正缩小，请在虚拟磁盘抽屉使用「引导压缩」".to_string(),
                ],
                covers: Vec::new(),
            });
        } else if kind.eq_ignore_ascii_case("Images") {
            items.push(ReclaimItem {
                id: "docker:dangling-images".to_string(),
                label: "Docker 悬空镜像层（dangling）".to_string(),
                tier: Tier::Yours,
                bytes: size,
                estimate: reclaimable,
                estimate_is_lower_bound: false,
                path: None,
                action: Action::Command {
                    argv: vec![
                        "docker".to_string(),
                        "image".to_string(),
                        "prune".to_string(),
                        "-f".to_string(),
                    ],
                    cwd: None,
                    targets: Vec::new(),
                },
                restore: Some("仅移除无标签的 <none> 悬空层，已命名镜像不受影响".to_string()),
                reason: format!(
                    "docker system df 报告镜像层有 {reclaimable_raw} 可回收；仅执行保守的 `docker image prune -f`（不加 -a）"
                ),
                preselected: false,
                confidence: Confidence::Medium,
                rule_id: "docker-dangling-images".to_string(),
                warnings: vec![
                    "仅清理无标签悬空层，实际释放量取决于悬空层占比；如需缩容宿主机磁盘请随后压缩 .vhdx".to_string(),
                ],
                covers: Vec::new(),
            });
        }
    }

    if items.is_empty() {
        return None;
    }

    Some(Thing {
        id: "docker:engine-df".to_string(),
        kind: ThingKind::VirtualDisk,
        title: "Docker 引擎缓存（在线探测）".to_string(),
        path: "docker://local-engine".to_string(),
        bytes: total_bytes,
        last_active: None,
        activity_source: "docker system df".to_string(),
        age_days: Some(0.0),
        detail: Some(format!("{} 类可回收引擎层 · 需 Docker 运行中", items.len())),
        markers: vec!["Docker Engine".to_string()],
        items,
    })
}

/// 带严格 2.5 秒超时保护的 `docker system df` 探测（守护进程未启动或卡死时秒级跳过）。
fn probe_docker_engine_df(cfg: &ScanConfig) -> Option<Thing> {
    let resolved = wfs::resolve_tool("docker")?;
    let (exe, prefix_args) = resolved.split_first()?;
    let mut cmd = wfs::silent_command(exe);
    cmd.args(prefix_args);
    cmd.args(["system", "df", "--format", "{{json .}}"]);
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::null());

    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_millis(2500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let out = child.wait_with_output().ok()?;
                let text = String::from_utf8_lossy(&out.stdout);
                return parse_docker_df_ndjson(&text, cfg.min_vhdx_bytes);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(_) => return None,
        }
    }
}

/// 扫描本机 WSL2 与 Docker Desktop 虚拟磁盘（只读体检），并在 Docker 在线时附带探测引擎缓存。
#[must_use]
pub fn scan_vhdx(cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let candidates = discover_vhdx_candidates();
    let mut things = scan_candidates(candidates, cfg);
    if let Some(docker_df) = probe_docker_engine_df(cfg) {
        things.push(docker_df);
    }
    (things, Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lxss_registry_blocks() {
        let sample = r#"
HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Lxss\{1111-2222}
    State    REG_DWORD    0x1
    DistributionName    REG_SZ    Ubuntu-24.04
    BasePath    REG_SZ    \\?\D:\WSL\Ubuntu-24.04

HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Lxss\{3333-4444}
    DistributionName    REG_SZ    docker-desktop-data
    BasePath    REG_SZ    C:\Users\dev\AppData\Local\Docker\wsl\data\
"#;
        let parsed = parse_lxss_registry(sample);
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0],
            ("Ubuntu-24.04".to_string(), r"D:\WSL\Ubuntu-24.04".to_string())
        );
        assert_eq!(
            parsed[1],
            (
                "docker-desktop-data".to_string(),
                r"C:\Users\dev\AppData\Local\Docker\wsl\data".to_string()
            )
        );
    }

    #[test]
    fn vhdx_scan_is_strictly_guide_and_respects_excludes() {
        let tmp = std::env::temp_dir().join(format!(
            "dustpan_vhdx_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let vhdx = tmp.join("ext4.vhdx");
        std::fs::write(&vhdx, vec![0u8; 4096]).unwrap();

        let mut cfg = ScanConfig::new(vec![]);
        cfg.min_vhdx_bytes = 1024;

        let cand = VhdxCandidate {
            name: "Ubuntu-Test".to_string(),
            path: vhdx.to_string_lossy().to_string(),
            is_docker: false,
            source: "测试",
        };
        let things = scan_candidates(vec![cand.clone()], &cfg);
        assert_eq!(things.len(), 1);
        assert_eq!(things[0].kind, ThingKind::VirtualDisk);
        let item = &things[0].items[0];
        assert_eq!(item.tier, Tier::Guide);
        assert_eq!(item.action, Action::Guide);
        assert_eq!(item.estimate, 0);
        assert!(!item.preselected);
        assert!(item.restore.as_deref().unwrap().contains("Optimize-VHD"));

        // 排除目录应跳过
        cfg.exclude_paths = vec![tmp.to_string_lossy().to_string()];
        let excluded = scan_candidates(vec![cand], &cfg);
        assert!(excluded.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_docker_df_sizes_and_ndjson() {
        assert_eq!(parse_docker_size("12.4GB (85%)"), 12_400_000_000);
        assert_eq!(parse_docker_size("480MB"), 480_000_000);
        assert_eq!(parse_docker_size("0B"), 0);

        let sample = r#"
{"Type":"Images","TotalCount":"6","Active":"2","Size":"14.2GB","Reclaimable":"4.5GB (31%)"}
{"Type":"Build Cache","TotalCount":"42","Active":"0","Size":"8.6GB","Reclaimable":"8.6GB (100%)"}
{"Type":"Local Volumes","TotalCount":"3","Active":"3","Size":"2.1GB","Reclaimable":"0B (0%)"}
"#;
        let thing = parse_docker_df_ndjson(sample, 100_000_000).expect("should parse docker df");
        assert_eq!(thing.items.len(), 2);
        assert!(thing.items.iter().all(|i| !i.preselected));
        assert!(thing.items.iter().any(|i| i.id == "docker:build-cache"));
        assert!(thing.items.iter().any(|i| i.id == "docker:dangling-images"));
    }
}
