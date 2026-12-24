# Changelog

## [1.0.0] - 2026-12-24

Dustpan 首个长期稳定终版，合入原 v0.6.0 – v1.0.0 全部核心能力与 2025–2026 AI Agent / 本地模型生态覆盖，冻结 `agentsweep.report.v1`、`plugin-api/v1`、`dustpan-config/v1` 与物理只读 MCP 契约。

### 新增与升级
1. **Rust 全栈清理与嵌套子项目发现**：支持 `cargo-git`、`sccache-cache`、`rustup-downloads`、`rustup-tmp`、共享 `CARGO_TARGET_DIR` 与 Rustup 闲置工具链（自动保护默认工具链与 `[overrides]`）；修复外层项目命中后漏扫嵌套子项目（如 Tauri `desktop/src-tauri/target`）的问题。
2. **2025–2026 AI Agent 与本地模型生态补齐**：新增 Antigravity / Gemini CLI `.token-monitor/rpc-cache/v1`、LM Studio 安全缓存/日志（严禁触碰模型权重）、OpenCode 临时缓存、Ruff 与 Deno 全局缓存，并强化 `PROTECTED` 保护清单。
3. **物理只读 MCP Server（`agentsweep mcp`）**：编译期不引入执行器 crate，提供 7 个纯只读诊断工具：`dustpan_scan`、`dustpan_preview_plan`、`dustpan_volumes`、`dustpan_audit_rules`、`dustpan_heavy_uncovered`、`dustpan_duplicates`、`dustpan_list_plugins`。
4. **开放插件体系（L1 `rules.d/*.toml` + L2 `plugin-api/v1`）**：支持模块化规则目录启停/导入，以及任意语言 Stdio JSON 只读发现插件（`CREATE_NO_WINDOW`、超时强杀、4MB 输出上限、宿主全量路径护栏、强制不预选、物理禁止下发命令动作），附带示例插件 `examples/plugins/sample-stale-logs`。
5. **规则外大户透视与热力树图（`heavy`）**：只读钻取内置规则之外的大目录与大文件，支持交互式 TreeMap 钻取、资源管理器定位与一键生成 `rules.d/*.toml` 草稿。
6. **Win32 双引擎占锁进程定位（`locks`）**：删除遇占用失败时零子进程调用 Win32 Restart Manager (`RmGetList`) + NT 内核 `NtQueryInformationFile(FileProcessIdsUsingFileInformation)` 精准报出持锁进程名与 PID，证据抽屉支持一键探测。
7. **跨目录重复大文件三段式去重（`dupes`）**：同体积分组 → 首尾 64KB 抽样 → 全量 SHA-256 精确校验，自动跳过云占位符与同 inode 硬链接，绝不默认预选。
8. **可选无感磁盘水位哨兵（`sentinel`）**：默认关闭，支持通过 Windows 任务计划程序注册每周只读体检并在超阈值时发克制 Toast 提醒，绝不常驻进程、绝不自动删除。
9. **中 / 英双语国际化（i18n）与空间回血成就总览**：界面支持跟随系统 / 简体中文 / English 实时切换；清理日志页新增累计释放量、日趋势柱图、大类分布与 4 级里程碑成就。
10. **极端 Windows 文件系统边界硬化与内置规则覆写层（`overrides.toml`）**：修复 OneDrive / iCloud 云占位符属性位防止触发回拉下载，补齐超长路径（>280 字符）、Unicode/Emoji、NTFS Junction 自循环与只读文件魔鬼回归套件；新增 `.github/workflows/{ci,release}.yml`、Scoop 与 Winget 打包清单。
11. **应用内在线检查与一键更新（免私钥双形态 + SHA-256 强制核验）**：启动静默检查（仅顶栏徽标提醒，可关闭），自动识别 NSIS 安装版（静默覆盖重启）与绿色便携版（解压自替换重启），下载全程带进度条与 `SHA256SUMS.txt` 逐字节校验，内置国内加速源回退与蓝奏云兜底入口。

## [0.5.0] - 2026-12-05
- Ollama 孤儿 Blob 检测、IDE 过时扩展清理、Docker `df` 只读探测、命令面板（`Ctrl+K`）。

## [0.4.0] - 2026-12-05
- WSL2 / Docker VHDX 压缩引导向导、空间趋势对比、自定义外部 `rules.toml`。
