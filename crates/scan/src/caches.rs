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

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs as wfs;

use crate::{RECENT_SECONDS, ScanConfig};

/// 一条全局缓存规则。
struct CacheRule {
    id: &'static str,
    label: &'static str,
    /// 优先检查的标准环境变量 `(变量名, 可选子目录)`，零子进程开销且精准识别外迁路径。
    env_vars: &'static [(&'static str, &'static str)],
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LocateSource {
    Env,
    Tool,
    Default,
}

const RULES: &[CacheRule] = &[
    CacheRule {
        id: "npm-cache",
        label: "npm cache",
        env_vars: &[("NPM_CONFIG_CACHE", ""), ("npm_config_cache", "")],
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
        env_vars: &[("PNPM_STORE_DIR", ""), ("npm_config_store_dir", "")],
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
        env_vars: &[("UV_CACHE_DIR", "")],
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
        env_vars: &[("PIP_CACHE_DIR", "")],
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
        env_vars: &[("YARN_CACHE_FOLDER", "")],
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
        env_vars: &[("BUN_INSTALL_CACHE_DIR", "")],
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
        env_vars: &[("CARGO_HOME", "registry")],
        locate: None,
        rel: r".cargo\registry",
        rel_fallback: Some(r".cargo\registry"),
        prune: None,
        prune_is_partial: false,
        restore: Some("cargo 会重新下载"),
        reason: "crates.io 下载缓存（cache / src / index），没有独立的清理子命令",
    },
    CacheRule {
        id: "cargo-git",
        label: "Cargo git 依赖缓存",
        env_vars: &[("CARGO_HOME", "git")],
        locate: None,
        rel: r".cargo\git",
        rel_fallback: Some(r".cargo\git"),
        prune: None,
        prune_is_partial: false,
        restore: Some("下次 cargo build 会重新拉取 git 依赖"),
        reason: "Cargo 拉取的 git 依赖仓库（db）与检出源码（checkouts）缓存",
    },
    CacheRule {
        id: "sccache-cache",
        label: "sccache 编译缓存",
        env_vars: &[("SCCACHE_DIR", "")],
        locate: None,
        rel: r"AppData\Local\Mozilla\sccache\cache",
        rel_fallback: Some(r".cache\sccache"),
        prune: None,
        prune_is_partial: false,
        restore: Some("下次编译时 sccache 自动重建缓存"),
        reason: "Rust / C++ 共享编译缓存（sccache），长期编译后易膨胀至数 GB",
    },
    CacheRule {
        id: "rustup-downloads",
        label: "Rustup 下载缓存",
        env_vars: &[("RUSTUP_HOME", "downloads")],
        locate: None,
        rel: r".rustup\downloads",
        rel_fallback: Some(r".rustup\downloads"),
        prune: None,
        prune_is_partial: false,
        restore: Some("rustup 下次更新工具链时会按需重新下载"),
        reason: "rustup 下载并校验工具链组件后遗留的压缩包缓存",
    },
    CacheRule {
        id: "rustup-tmp",
        label: "Rustup 临时解压残留",
        env_vars: &[("RUSTUP_HOME", "tmp")],
        locate: None,
        rel: r".rustup\tmp",
        rel_fallback: Some(r".rustup\tmp"),
        prune: None,
        prune_is_partial: false,
        restore: Some("无须恢复，仅在安装中断时残留"),
        reason: "rustup 安装或升级工具链中断后残留的临时目录",
    },
    CacheRule {
        id: "corepack-cache",
        label: "Corepack 下载缓存",
        env_vars: &[("COREPACK_HOME", "")],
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
        env_vars: &[("GOCACHE", "")],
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
        env_vars: &[("NUGET_PACKAGES", "")],
        locate: Some(&["dotnet", "nuget", "locals", "global-packages", "--list"]),
        rel: r".nuget\packages",
        rel_fallback: None,
        prune: Some(&["dotnet", "nuget", "locals", "all", "--clear"]),
        prune_is_partial: false,
        restore: Some("dotnet restore 会重新下载"),
        reason: "NuGet 的全局包目录",
    },
    CacheRule {
        id: "conda-pkgs",
        label: "Conda / Mamba 包缓存",
        env_vars: &[("CONDA_PKGS_DIRS", ""), ("MAMBA_ROOT_PREFIX", "pkgs")],
        locate: None,
        rel: r".conda\pkgs",
        rel_fallback: Some(r"anaconda3\pkgs"),
        prune: Some(&["conda", "clean", "--packages", "--tarballs", "--yes"]),
        prune_is_partial: true,
        restore: Some("下次 conda / mamba 装包会重新下载"),
        reason: "Conda / Mamba 下载压缩包与解压缓存，清理未引用项不影响已有虚拟环境",
    },
    CacheRule {
        id: "gradle-cache",
        label: "Gradle 依赖缓存",
        env_vars: &[("GRADLE_USER_HOME", "caches")],
        locate: None,
        rel: r".gradle\caches",
        rel_fallback: None,
        prune: None,
        prune_is_partial: false,
        restore: Some("下次 Gradle 构建会自动重新下载依赖"),
        reason: "Gradle 全局依赖与构建缓存，没有独立全局清理子命令",
    },
    CacheRule {
        id: "maven-repo",
        label: "Maven 本地仓库",
        env_vars: &[],
        locate: None,
        rel: r".m2\repository",
        rel_fallback: None,
        prune: None,
        prune_is_partial: false,
        restore: Some("下次 mvn 构建会自动重新下载依赖"),
        reason: "Maven 本地依赖仓库，删后下次构建重新拉取",
    },
    CacheRule {
        id: "go-mod-cache",
        label: "Go 模块缓存",
        env_vars: &[("GOMODCACHE", ""), ("GOPATH", r"pkg\mod")],
        locate: Some(&["go", "env", "GOMODCACHE"]),
        rel: r"go\pkg\mod",
        rel_fallback: None,
        prune: Some(&["go", "clean", "-modcache"]),
        prune_is_partial: false,
        restore: Some("下次 go mod download / go build 会重新拉取"),
        reason: "Go 模块下载缓存，用 go clean -modcache 可自动处理只读权限",
    },
    CacheRule {
        id: "playwright-browsers",
        label: "Playwright 浏览器内核缓存",
        env_vars: &[("PLAYWRIGHT_BROWSERS_PATH", "")],
        locate: None,
        rel: r"AppData\Local\ms-playwright",
        rel_fallback: None,
        prune: None,
        prune_is_partial: false,
        restore: Some("npx playwright install / python -m playwright install"),
        reason: "AI Agent 与自动化测试下载的 Chromium / Firefox / WebKit 浏览器副本，常残留多个旧版",
    },
    CacheRule {
        id: "puppeteer-cache",
        label: "Puppeteer 浏览器缓存",
        env_vars: &[("PUPPETEER_CACHE_DIR", "")],
        locate: None,
        rel: r".cache\puppeteer",
        rel_fallback: None,
        prune: None,
        prune_is_partial: false,
        restore: Some("npx puppeteer browsers install chrome"),
        reason: "Puppeteer 自动下载的无头浏览器副本",
    },
    CacheRule {
        id: "poetry-cache",
        label: "Poetry Python 缓存",
        env_vars: &[("POETRY_CACHE_DIR", "")],
        locate: None,
        rel: r"AppData\Local\pypoetry\Cache",
        rel_fallback: None,
        prune: None,
        prune_is_partial: false,
        restore: Some("下次 poetry install 会重新下载"),
        reason: "Poetry 下载的 wheel 与仓库索引缓存",
    },
    CacheRule {
        id: "pub-cache",
        label: "Dart / Flutter Pub 缓存",
        env_vars: &[("PUB_CACHE", "")],
        locate: None,
        rel: r"AppData\Local\Pub\Cache",
        rel_fallback: None,
        prune: None,
        prune_is_partial: false,
        restore: Some("下次 flutter pub get / dart pub get 会重新拉取"),
        reason: "Flutter / Dart 全局依赖缓存",
    },
    CacheRule {
        id: "gradle-wrapper-dists",
        label: "Gradle Wrapper 发行包缓存",
        env_vars: &[("GRADLE_USER_HOME", r"wrapper\dists")],
        locate: None,
        rel: r".gradle\wrapper\dists",
        rel_fallback: None,
        prune: None,
        prune_is_partial: false,
        restore: Some("下次 ./gradlew 会按需重新下载对应版本"),
        reason: "历史项目积累的多个 Gradle Wrapper 版本发行包",
    },
    CacheRule {
        id: "nvidia-dxcache",
        label: "NVIDIA DX / 着色器缓存",
        env_vars: &[],
        locate: None,
        rel: r"AppData\Local\NVIDIA\DXCache",
        rel_fallback: Some(r"AppData\Local\NVIDIA\GLCache"),
        prune: None,
        prune_is_partial: false,
        restore: Some("下次启动图形/CUDA 应用会自动重新编译着色器"),
        reason: "NVIDIA 驱动积累的历史 DirectX / OpenGL 着色器编译缓存",
    },
    CacheRule {
        id: "d3d-shader-cache",
        label: "DirectX 着色器缓存",
        env_vars: &[],
        locate: None,
        rel: r"AppData\Local\D3DSCache",
        rel_fallback: None,
        prune: None,
        prune_is_partial: false,
        restore: Some("Windows 与应用下次运行时自动按需重建"),
        reason: "系统 Direct3D 着色器编译缓存",
    },
    CacheRule {
        id: "android-sdk-temp",
        label: "Android SDK 下载临时缓存",
        env_vars: &[("ANDROID_HOME", "temp"), ("ANDROID_SDK_ROOT", "temp")],
        locate: None,
        rel: r"AppData\Local\Android\Sdk\temp",
        rel_fallback: Some(r".android\cache"),
        prune: None,
        prune_is_partial: false,
        restore: Some("Android Studio / sdkmanager 下次更新时自动重新下载"),
        reason: "Android SDK 安装与更新过程中残留的下载压缩包与缓存",
    },
    CacheRule {
        id: "unity-cache",
        label: "Unity 包与编辑器缓存",
        env_vars: &[("UPM_CACHE_ROOT", "")],
        locate: None,
        rel: r"AppData\Local\Unity\cache",
        rel_fallback: None,
        prune: None,
        prune_is_partial: false,
        restore: Some("Unity 打开项目时会自动重新拉取 UPM 包"),
        reason: "Unity Package Manager 全局下载缓存与资源索引",
    },
    CacheRule {
        id: "npx-mcp-cache",
        label: "npx / MCP 临时包缓存",
        env_vars: &[],
        locate: None,
        rel: r"AppData\Local\npm-cache\_npx",
        rel_fallback: Some(r".npm\_npx"),
        prune: None,
        prune_is_partial: false,
        restore: Some("下次 npx / MCP Server 启动时会自动重新拉取"),
        reason: "每次 npx -y 启动 MCP Server 或脚手架留下的孤立版本依赖，默认不会自动回收",
    },
    CacheRule {
        id: "pipx-cache",
        label: "pipx 工具下载缓存",
        env_vars: &[("PIPX_HOME", "cache")],
        locate: None,
        rel: r"AppData\Local\pipx\Cache",
        rel_fallback: Some(r".local\pipx\cache"),
        prune: None,
        prune_is_partial: false,
        restore: Some("下次 pipx install / run 会重新下载"),
        reason: "pipx 运行命令行 AI/开发工具留下的临时环境与包缓存",
    },
    CacheRule {
        id: "ruff-cache",
        label: "Ruff 检查器缓存",
        env_vars: &[("RUFF_CACHE_DIR", "")],
        locate: None,
        rel: r"AppData\Local\ruff\cache",
        rel_fallback: Some(r".cache\ruff"),
        prune: None,
        prune_is_partial: false,
        restore: Some("下次运行 ruff check/format 自动重建"),
        reason: "Python Ruff 代码检查与格式化器的全局增量缓存",
    },
    CacheRule {
        id: "deno-cache",
        label: "Deno 模块与编译缓存",
        env_vars: &[("DENO_DIR", "")],
        locate: None,
        rel: r"AppData\Local\deno",
        rel_fallback: Some(r".cache\deno"),
        prune: None,
        prune_is_partial: false,
        restore: Some("下次 deno run/cache 会自动重新下载依赖"),
        reason: "Deno 下载的远端依赖与 TypeScript 编译缓存",
    },
    CacheRule {
        id: "opencode-cache",
        label: "OpenCode 临时缓存",
        env_vars: &[],
        locate: None,
        rel: r"AppData\Local\opencode\cache",
        rel_fallback: Some(r".local\share\opencode\log"),
        prune: None,
        prune_is_partial: false,
        restore: Some("下次运行 OpenCode 自动重建，不影响会话库"),
        reason: "OpenCode AI Coding Agent 的临时缓存与滚动日志",
    },
];

/// 扫全部全局缓存（并发探测 + 多线程目录遍历）。
#[must_use]
pub fn scan_global_caches(cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    scan_global_caches_with_progress(cfg, |_, _, _| {})
}

/// 扫全部全局缓存，并在每条规则完成时通过回调回报细粒度进度 `(已完成数, 总数, 规则名)`。
pub fn scan_global_caches_with_progress<F>(
    cfg: &ScanConfig,
    on_progress: F,
) -> (Vec<Thing>, Vec<Issue>)
where
    F: Fn(usize, usize, &'static str) + Sync,
{
    let home = home_dir();
    let exclude_keys = wfs::prepare_exclude_keys(&cfg.exclude_paths);
    let total = RULES.len() + 2;
    let done_count = AtomicUsize::new(0);
    let collected: Mutex<Vec<Thing>> = Mutex::new(Vec::new());
    let progress_lock = Mutex::new(());

    std::thread::scope(|scope| {
        for rule in RULES {
            let home_ref = &home;
            let exclude_ref = &exclude_keys;
            let collected_ref = &collected;
            let done_ref = &done_count;
            let prog_ref = &on_progress;
            let lock_ref = &progress_lock;

            scope.spawn(move || {
                let found = scan_one_cache_rule(rule, home_ref, exclude_ref, cfg);
                if !found.is_empty()
                    && let Ok(mut guard) = collected_ref.lock()
                {
                    guard.extend(found);
                }
                let finished = done_ref.fetch_add(1, Ordering::Relaxed) + 1;
                if let Ok(_g) = lock_ref.lock() {
                    prog_ref(finished, total, rule.label);
                }
            });
        }

        // 专项扫描 1：Cargo 全局共享构建目录（CARGO_TARGET_DIR / ~/.cargo/config.toml [build] target-dir）
        {
            let home_ref = &home;
            let exclude_ref = &exclude_keys;
            let collected_ref = &collected;
            let done_ref = &done_count;
            let prog_ref = &on_progress;
            let lock_ref = &progress_lock;
            scope.spawn(move || {
                if let Some(thing) = scan_cargo_shared_target_dir(home_ref, exclude_ref, cfg)
                    && let Ok(mut guard) = collected_ref.lock()
                {
                    guard.push(thing);
                }
                let finished = done_ref.fetch_add(1, Ordering::Relaxed) + 1;
                if let Ok(_g) = lock_ref.lock() {
                    prog_ref(finished, total, "Cargo 共享构建目录");
                }
            });
        }

        // 专项扫描 2：Rustup 闲置历史工具链（自动保护 default_toolchain 与 overrides）
        {
            let home_ref = &home;
            let exclude_ref = &exclude_keys;
            let collected_ref = &collected;
            let done_ref = &done_count;
            let prog_ref = &on_progress;
            let lock_ref = &progress_lock;
            scope.spawn(move || {
                if let Some(thing) = scan_rustup_idle_toolchains(home_ref, exclude_ref, cfg)
                    && let Ok(mut guard) = collected_ref.lock()
                {
                    guard.push(thing);
                }
                let finished = done_ref.fetch_add(1, Ordering::Relaxed) + 1;
                if let Ok(_g) = lock_ref.lock() {
                    prog_ref(finished, total, "Rustup 历史工具链");
                }
            });
        }
    });

    let mut things = collected.into_inner().unwrap_or_default();
    things.sort_by_key(|x| std::cmp::Reverse(x.reclaimable()));
    (things, Vec::new())
}

fn scan_one_cache_rule(
    rule: &CacheRule,
    home: &str,
    exclude_keys: &[String],
    cfg: &ScanConfig,
) -> Vec<Thing> {
    let mut out = Vec::new();
    let (located_path, source) = locate(rule, home);

    if let Some(ref path) = located_path
        && wfs::is_dir(path)
        && !wfs::is_excluded(path, exclude_keys)
    {
        let opts = wfs::WalkOptions {
            budget: cfg.budget,
            ..Default::default()
        };
        let (res, _) = wfs::walk_tree_with_threads(path, &opts, 2);
        if res.bytes >= 1_000_000 {
            let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
            let tool_available = rule.prune.is_some_and(|argv| command_exists(argv[0]));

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

            if source == LocateSource::Default && rule.locate.is_some() {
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
                item.warnings.push("7 天内有写入，所以不预选".to_string());
            }
            item.preselected = tool_available && !recent && estimate >= 1_000_000;

            let detail = match source {
                LocateSource::Env => "路径来自环境变量",
                LocateSource::Tool => "路径由工具自己回答",
                LocateSource::Default => "路径是默认位置",
            };

            out.push(Thing {
                id: format!("cache:{}", rule.id),
                kind: ThingKind::DevCache,
                title: rule.label.to_string(),
                path: path.clone(),
                bytes: res.bytes,
                last_active: None,
                activity_source: "文件改动".to_string(),
                age_days: res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
                detail: Some(detail.to_string()),
                markers: Vec::new(),
                items: vec![item],
            });
        }
    }

    // 复用同一条 locate 结果检查旧位置残留（不再二次启动子进程）
    if let (Some(fallback_rel), Some(current)) = (rule.rel_fallback, located_path.as_deref())
        && source != LocateSource::Default
    {
        let fallback = format!("{home}\\{fallback_rel}");
        if wfs::is_dir(&fallback)
            && !wfs::is_excluded(&fallback, exclude_keys)
            && !wfs::same_dir(current, &fallback)
        {
            let opts = wfs::WalkOptions {
                budget: cfg.budget,
                ..Default::default()
            };
            let (res, _) = wfs::walk_tree_with_threads(&fallback, &opts, 2);
            if res.bytes >= 1_000_000 {
                let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
                let item = ReclaimItem {
                    id: format!("cache:{}:leftover", rule.id),
                    label: format!("{}（另一处缓存）", rule.label),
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

                out.push(Thing {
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
        }
    }

    out
}

/// 定位一条缓存的实际路径。优先读取环境变量，其次询问工具本身，最后回退默认目录。
fn locate(rule: &CacheRule, home: &str) -> (Option<String>, LocateSource) {
    for &(var_name, sub) in rule.env_vars {
        if let Ok(raw) = std::env::var(var_name) {
            for part in raw.split(';') {
                let trimmed = part.trim().trim_matches('"');
                if !trimmed.is_empty() {
                    let candidate = if sub.is_empty() {
                        trimmed.to_string()
                    } else {
                        format!("{}\\{sub}", trimmed.trim_end_matches(['\\', '/']))
                    };
                    if wfs::is_dir(&candidate) {
                        return (Some(candidate), LocateSource::Env);
                    }
                }
            }
        }
    }
    if rule.id == "conda-pkgs" {
        if let Some(p) = locate_conda_pkgs_from_install(home) {
            return (Some(p), LocateSource::Env);
        }
    }
    if let Some(argv) = rule.locate {
        // **必须在 home 里问。** `pnpm store path` 的答案依赖 cwd：
        // 从 D:\workspace 问得到 D:\.pnpm-store（106 MB），
        // 从用户主目录问得到 C:\Users\...\pnpm\store（8.3 GB，真残留）。
        // 从项目的 cwd 问，会把真正的大块彻底漏掉。
        if let Some(answer) = ask_tool_in(argv, home) {
            let answer = answer.lines().next().unwrap_or(&answer).trim().to_string();
            if wfs::is_dir(&answer) {
                return (Some(answer), LocateSource::Tool);
            }
        }
    }
    let p = format!("{home}\\{}", rule.rel);
    if wfs::is_dir(&p) {
        return (Some(p), LocateSource::Default);
    }
    if let Some(fb) = rule.rel_fallback {
        let p = format!("{home}\\{fb}");
        if wfs::is_dir(&p) {
            return (Some(p), LocateSource::Default);
        }
    }
    (None, LocateSource::Default)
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

/// 零子进程探测 Anaconda / Miniconda / Miniforge 安装根目录下的 `pkgs` 缓存。
fn locate_conda_pkgs_from_install(home: &str) -> Option<String> {
    let mut roots: Vec<String> = Vec::new();
    // 1. CONDA_EXE（如 D:\anaconda\Scripts\conda.exe -> D:\anaconda\pkgs）
    if let Ok(exe) = std::env::var("CONDA_EXE") {
        let p = std::path::Path::new(exe.trim().trim_matches('"'));
        if let Some(base) = p.parent().and_then(|d| d.parent()) {
            roots.push(base.join("pkgs").to_string_lossy().to_string());
        }
    }
    // 2. PATH 上的 conda 可执行文件反推根目录
    if let Some(resolved) = wfs::resolve_tool("conda") {
        if let Some(first) = resolved.first() {
            let p = std::path::Path::new(first);
            if let Some(base) = p.parent().and_then(|d| d.parent()) {
                roots.push(base.join("pkgs").to_string_lossy().to_string());
            }
        }
    }
    // 3. 常见 Windows Conda 发行版安装位置
    for rel in [
        r"miniconda3\pkgs",
        r"miniforge3\pkgs",
        r"AppData\Local\anaconda3\pkgs",
        r"AppData\Local\miniconda3\pkgs",
    ] {
        roots.push(format!("{home}\\{rel}"));
    }
    for abs in [
        r"C:\ProgramData\anaconda3\pkgs",
        r"C:\ProgramData\miniconda3\pkgs",
        r"D:\anaconda\pkgs",
        r"D:\anaconda3\pkgs",
        r"D:\miniconda3\pkgs",
    ] {
        roots.push(abs.to_string());
    }
    roots.into_iter().find(|p| wfs::is_dir(p))
}

pub(crate) fn home_dir() -> String {
    std::env::var("USERPROFILE").unwrap_or_else(|_| r"C:\Users\Default".to_string())
}

fn resolve_cargo_home(home: &str) -> String {
    std::env::var("CARGO_HOME")
        .ok()
        .map(|s| s.trim().trim_matches('"').trim_end_matches(['\\', '/']).to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!(r"{home}\.cargo"))
}

fn resolve_rustup_home(home: &str) -> String {
    std::env::var("RUSTUP_HOME")
        .ok()
        .map(|s| s.trim().trim_matches('"').trim_end_matches(['\\', '/']).to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!(r"{home}\.rustup"))
}

/// 从 Cargo `config.toml` / `config` 中零依赖提取 `[build]` 节下的 `target-dir`。
fn parse_cargo_config_target_dir(content: &str) -> Option<String> {
    let mut in_build = false;
    for raw_line in content.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            in_build = section == "build";
            continue;
        }
        if in_build
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == "target-dir"
        {
            let val = unquote_simple_toml(v.trim());
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    None
}

/// 扫描 Cargo 全局共享构建目录（`CARGO_TARGET_DIR` 或 `~/.cargo/config.toml` 的 `[build] target-dir`）。
fn scan_cargo_shared_target_dir(
    home: &str,
    exclude_keys: &[String],
    cfg: &ScanConfig,
) -> Option<Thing> {
    let (raw_path, source_desc) = if let Ok(v) = std::env::var("CARGO_TARGET_DIR") {
        let trimmed = v.trim().trim_matches('"').to_string();
        if trimmed.is_empty() {
            (locate_cargo_config_target_dir(home)?, "路径来自 ~/.cargo/config.toml")
        } else {
            (trimmed, "路径来自环境变量 CARGO_TARGET_DIR")
        }
    } else {
        (locate_cargo_config_target_dir(home)?, "路径来自 ~/.cargo/config.toml")
    };

    let resolved = expand_leading_tilde(&raw_path, home);
    // 仅接受绝对路径，跳过相对路径（如 "target"，那属于单项目局部构建产物）
    if !std::path::Path::new(&resolved).is_absolute() {
        return None;
    }
    if wfs::is_volume_root(&resolved)
        || wfs::normalize_match_key(&resolved) == wfs::normalize_match_key(home)
        || wfs::is_excluded(&resolved, exclude_keys)
        || !wfs::is_dir(&resolved)
    {
        return None;
    }

    let opts = wfs::WalkOptions {
        budget: cfg.budget,
        ..Default::default()
    };
    let (res, _) = wfs::walk_tree_with_threads(&resolved, &opts, 2);
    if res.bytes < 1_000_000 {
        return None;
    }

    let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
    let mut warnings = vec!["所有 Rust 项目共享的构建产物缓存，清空后下次编译会重新构建依赖；默认不预选".to_string()];
    if recent {
        warnings.push("7 天内有写入".to_string());
    }

    let item = ReclaimItem {
        id: "cache:cargo-target-dir".to_string(),
        label: "Cargo 全局共享构建目录".to_string(),
        tier: Tier::Regenerable,
        bytes: res.bytes,
        estimate: res.bytes,
        estimate_is_lower_bound: false,
        path: Some(resolved.clone()),
        action: Action::Delete {
            paths: vec![resolved.clone()],
        },
        restore: Some("cargo build 会按需重新编译".to_string()),
        reason: format!("由 {source_desc} 指定的 Rust 共享编译输出目录，长期开发后常膨胀至数十 GB"),
        preselected: false,
        confidence: Confidence::High,
        rule_id: "cargo-target-dir".to_string(),
        warnings,
        covers: Vec::new(),
    };

    Some(Thing {
        id: "cache:cargo-target-dir".to_string(),
        kind: ThingKind::DevCache,
        title: "Cargo 全局共享构建目录".to_string(),
        path: resolved,
        bytes: res.bytes,
        last_active: None,
        activity_source: "文件改动".to_string(),
        age_days: res.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
        detail: Some(source_desc.to_string()),
        markers: vec!["Rust".to_string()],
        items: vec![item],
    })
}

fn locate_cargo_config_target_dir(home: &str) -> Option<String> {
    let cargo_home = resolve_cargo_home(home);
    for fname in ["config.toml", "config"] {
        let p = format!(r"{cargo_home}\{fname}");
        if let Ok(content) = std::fs::read_to_string(&p) {
            if let Some(dir) = parse_cargo_config_target_dir(&content) {
                return Some(dir);
            }
        }
    }
    None
}

fn expand_leading_tilde(raw: &str, home: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix(r"~\")) {
        format!(r"{home}\{}", rest.replace('/', r"\"))
    } else if trimmed == "~" {
        home.to_string()
    } else {
        trimmed.replace('/', r"\")
    }
}

/// 从 `rustup/settings.toml` 零子进程解析受保护的现役工具链（`default_toolchain` + `[overrides]`）。
fn parse_rustup_protected_toolchains(content: &str) -> (Option<String>, std::collections::HashSet<String>) {
    let mut default_tc: Option<String> = None;
    let mut overrides: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut in_overrides = false;

    for raw_line in content.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            in_overrides = section == "overrides";
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = unquote_simple_toml(v.trim());
            if val.is_empty() {
                continue;
            }
            if !in_overrides && key == "default_toolchain" {
                default_tc = Some(val);
            } else if in_overrides {
                overrides.insert(val);
            }
        }
    }
    (default_tc, overrides)
}

/// 扫描 `%RUSTUP_HOME%\toolchains` 下的非默认历史工具链。
///
/// 安全红线：
/// 1. 永远跳过 `default_toolchain` 与 `[overrides]` 绑定的现役工具链；
/// 2. 若本机仅装了 1 个工具链，绝不列入清理建议；
/// 3. 所有闲置工具链严格 `preselected = false`，优先调用 `rustup toolchain uninstall`。
fn scan_rustup_idle_toolchains(
    home: &str,
    exclude_keys: &[String],
    cfg: &ScanConfig,
) -> Option<Thing> {
    let rustup_home = resolve_rustup_home(home);
    let toolchains_dir = format!(r"{rustup_home}\toolchains");
    if !wfs::is_dir(&toolchains_dir) || wfs::is_excluded(&toolchains_dir, exclude_keys) {
        return None;
    }

    let settings_text = std::fs::read_to_string(format!(r"{rustup_home}\settings.toml")).unwrap_or_default();
    let (default_tc, overrides) = parse_rustup_protected_toolchains(&settings_text);

    scan_rustup_toolchains_in_dir(
        &toolchains_dir,
        default_tc.as_deref(),
        &overrides,
        exclude_keys,
        cfg,
        command_exists("rustup"),
    )
}

fn scan_rustup_toolchains_in_dir(
    toolchains_dir: &str,
    default_tc: Option<&str>,
    overrides: &std::collections::HashSet<String>,
    exclude_keys: &[String],
    cfg: &ScanConfig,
    has_rustup_cli: bool,
) -> Option<Thing> {
    let mut entries: Vec<String> = wfs::dir_children(toolchains_dir)
        .into_iter()
        .filter(|name| {
            let p = format!(r"{toolchains_dir}\{name}");
            wfs::is_dir(&p) && !wfs::is_reparse_point(&p)
        })
        .collect();
    entries.sort();

    // 只有一个工具链时绝不建议删除，避免把用户唯一的 Rust 环境删光
    if entries.len() <= 1 {
        return None;
    }

    let mut items = Vec::new();
    let mut newest_overall: Option<f64> = None;
    let mut total_bytes: u64 = 0;

    for name in entries {
        let is_default = default_tc.is_some_and(|d| d.eq_ignore_ascii_case(&name));
        let is_override = overrides.iter().any(|o| o.eq_ignore_ascii_case(&name));
        if is_default || is_override {
            continue;
        }
        let full = format!(r"{toolchains_dir}\{name}");
        if wfs::is_excluded(&full, exclude_keys) {
            continue;
        }
        let opts = wfs::WalkOptions {
            budget: cfg.budget,
            ..Default::default()
        };
        let (res, _) = wfs::walk_tree_with_threads(&full, &opts, 2);
        if res.bytes < 1_000_000 {
            continue;
        }
        if res.newest > newest_overall {
            newest_overall = res.newest;
        }
        total_bytes += res.bytes;

        let recent = res.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
        let action = if has_rustup_cli {
            Action::Command {
                argv: vec![
                    "rustup".to_string(),
                    "toolchain".to_string(),
                    "uninstall".to_string(),
                    name.clone(),
                ],
                cwd: None,
                targets: vec![full.clone()],
            }
        } else {
            Action::Delete {
                paths: vec![full.clone()],
            }
        };

        let mut warnings = vec![
            "非默认历史 Rust 工具链（现役 default 与目录 overrides 已自动跳过），默认不预选".to_string(),
        ];
        if recent {
            warnings.push("7 天内有写入".to_string());
        }

        items.push(ReclaimItem {
            id: format!("cache:rustup-toolchain:{name}"),
            label: format!("Rustup 工具链：{name}"),
            tier: Tier::Regenerable,
            bytes: res.bytes,
            estimate: res.bytes,
            estimate_is_lower_bound: false,
            path: Some(full),
            action,
            restore: Some(format!("rustup toolchain install {name}")),
            reason: "未设为默认且未被项目 overrides 绑定的历史 Rustup 工具链".to_string(),
            preselected: false,
            confidence: Confidence::High,
            rule_id: "rustup-idle-toolchain".to_string(),
            warnings,
            covers: Vec::new(),
        });
    }

    if items.is_empty() {
        return None;
    }

    items.sort_by_key(|x| std::cmp::Reverse(x.bytes));
    let protected_note = match default_tc {
        Some(d) => format!("已自动保护现役默认工具链 {d}"),
        None => "仅列出非默认历史工具链".to_string(),
    };

    Some(Thing {
        id: "cache:rustup-toolchains".to_string(),
        kind: ThingKind::DevCache,
        title: "Rustup 闲置历史工具链".to_string(),
        path: toolchains_dir.to_string(),
        bytes: total_bytes,
        last_active: None,
        activity_source: "文件改动".to_string(),
        age_days: newest_overall.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
        detail: Some(protected_note),
        markers: vec!["Rust".to_string()],
        items,
    })
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut quote_ch = '"';
    let mut escaped = false;
    for (i, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes && quote_ch == '"' {
            escaped = true;
            continue;
        }
        if !in_quotes && (ch == '"' || ch == '\'') {
            in_quotes = true;
            quote_ch = ch;
        } else if in_quotes && ch == quote_ch {
            in_quotes = false;
        } else if ch == '#' && !in_quotes {
            return &line[..i];
        }
    }
    line
}

fn unquote_simple_toml(s: &str) -> String {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s[1..s.len() - 1]
            .replace("\\\\", "\\")
            .replace("\\\"", "\"")
    } else if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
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

    #[test]
    fn parses_cargo_config_shared_target_dir() {
        let toml = r#"
[net]
git-fetch-with-cli = true

[build]
target-dir = "D:\\rust-shared-target" # 共享构建目录

[term]
color = "auto"
"#;
        assert_eq!(
            parse_cargo_config_target_dir(toml).as_deref(),
            Some(r"D:\rust-shared-target")
        );
    }

    #[test]
    fn parses_rustup_settings_default_and_overrides() {
        let toml = r#"
default_toolchain = "stable-x86_64-pc-windows-msvc"
profile = "default"
version = "12"

[overrides]
"D:\\workspace\\legacy" = "1.80.0-x86_64-pc-windows-msvc"
"#;
        let (def, ov) = parse_rustup_protected_toolchains(toml);
        assert_eq!(def.as_deref(), Some("stable-x86_64-pc-windows-msvc"));
        assert!(ov.contains("1.80.0-x86_64-pc-windows-msvc"));
    }

    #[test]
    fn rustup_scanner_protects_default_and_overrides_and_lists_idle() {
        let base = std::env::temp_dir().join(format!("dustpan_rustup_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let active = base.join("stable-x86_64-pc-windows-msvc");
        let pinned = base.join("1.80.0-x86_64-pc-windows-msvc");
        let idle = base.join("nightly-2025-01-01-x86_64-pc-windows-msvc");
        for d in [&active, &pinned, &idle] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("rustc.bin"), vec![1u8; 1_200_000]).unwrap();
        }
        let mut overrides = std::collections::HashSet::new();
        overrides.insert("1.80.0-x86_64-pc-windows-msvc".to_string());
        let cfg = ScanConfig::new(vec![]);
        let thing = scan_rustup_toolchains_in_dir(
            &base.to_string_lossy(),
            Some("stable-x86_64-pc-windows-msvc"),
            &overrides,
            &[],
            &cfg,
            true,
        )
        .expect("应识别出闲置 nightly 工具链");
        assert_eq!(thing.items.len(), 1);
        assert_eq!(
            thing.items[0].id,
            "cache:rustup-toolchain:nightly-2025-01-01-x86_64-pc-windows-msvc"
        );
        assert!(!thing.items[0].preselected);
        assert!(matches!(thing.items[0].action, Action::Command { .. }));
        let _ = std::fs::remove_dir_all(&base);
    }
}