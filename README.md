<div align="center">

<img src="desktop/src-tauri/icons/128x128.png" width="72" alt="Dustpan logo" />

<h1>Dustpan</h1>

<p><b>Windows 10 / 11 原生 AI 时代开发者磁盘空间分析与安全清理工具</b></p>

<p>
  <b>简体中文</b> · <a href="./README_EN.md">English</a>
</p>

<p>
  <a href="https://github.com/SparkforDream/dustpan/releases/latest"><img src="https://img.shields.io/github/v/release/SparkforDream/dustpan?style=flat-square&label=Release&color=0078D4" alt="Latest Release" /></a>
  <a href="https://github.com/SparkforDream/dustpan/releases"><img src="https://img.shields.io/github/downloads/SparkforDream/dustpan/total?style=flat-square&label=Downloads&color=2ea44f" alt="Downloads" /></a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D4?style=flat-square&logo=windows&logoColor=white" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Core-Rust-b7410e?style=flat-square&logo=rust&logoColor=white" alt="Rust Core" />
  <img src="https://img.shields.io/badge/Desktop-Tauri%20v2-24c8db?style=flat-square&logo=tauri&logoColor=white" alt="Tauri v2" />
  <a href="./LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0-blue?style=flat-square" alt="AGPL-3.0 License" /></a>
  <a href="https://space.bilibili.com/178820690"><img src="https://img.shields.io/badge/Bilibili-%E4%B8%BB%E9%A1%B5-FB7299?style=flat-square&logo=bilibili&logoColor=white" alt="Bilibili" /></a>
</p>

<p>
  <a href="#下载与安装">下载安装</a> ·
  <a href="#为什么需要-dustpan">核心场景</a> ·
  <a href="#八大语义扫描模块">扫描模块</a> ·
  <a href="#界面预览">界面预览</a> ·
  <a href="#安全设计">安全设计</a> ·
  <a href="#开发者与本地构建">CLI 与构建</a>
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.webp" />
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.webp" />
  <img src="docs/assets/hero-dark.webp" alt="Dustpan Liquid Glass 桌面界面预览" width="920" />
</picture>

<p><sub>无边框 Windows 11 Liquid Glass 液态玻璃桌面端 · 自动随系统切换深浅色主题</sub></p>

</div>

---

## 为什么需要 Dustpan

现代 Windows 开发与 AI 工作流产生的磁盘膨胀，往往落在传统清理工具看不懂的盲区里：

- **AI Agent 数据膨胀，但隐私和日志混在一起**：`.claude`、`.codex`、`.gemini`、`.dsh` 目录动辄占满几十 GB，删怕丢掉会话与凭据，不删又持续膨胀。
- **删了虚拟环境，硬盘空间却没腾出来**：`uv`、`pnpm` 广泛使用 NTFS 同卷硬链接，只删单个 `.venv` 或 `node_modules` 往往无法释放物理磁盘块。
- **视频与 AI 创作残留海量中间帧**：成千上万张渲染帧序列散落在工程旁，不核对成片视频很难判断能否安全清理。
- **沉睡项目与 `%TEMP%` 长期堆积**：老项目依赖、孤儿虚拟环境、重复临时文件和旧安装包越积越多，却缺少可靠证据判断哪些能放心移除。

Dustpan 围绕 **只读先行、证据可视、安全分级、二次确认** 四项原则构建，把每一份可释放空间背后的依据摆在眼前，再由你决定是否清理。

---

## 下载与安装

前往 **[GitHub Releases](https://github.com/SparkforDream/dustpan/releases/latest)** 获取最新版本（Windows 10 / 11 x64，需系统内置 Microsoft Edge WebView2 Runtime）；国内用户也可通过 **[蓝奏云分流](https://wwblz.lanzouu.com/b01i62h0hi)**（提取码：`11`）免梯子直接下载：

| 分发包 | 推荐场景 | 说明 |
| --- | --- | --- |
| **`Dustpan_v1.0.0_x64-setup.exe`** | **一键安装（推荐）** | 中文安装向导（内嵌 GNU AGPL-3.0 协议），安装到当前用户目录，自动创建桌面与开始菜单快捷方式，支持从 Windows 设置标准卸载；启动应用时自动请求管理员权限 |
| **`Dustpan_v1.0.0_windows_x64_portable.zip`** | **绿色便携版** | 解压即用，内置桌面端 `dustpan.exe`、命令行/MCP 引擎 `agentsweep.exe` 与官方示例插件 `examples/` |
| **`SHA256SUMS.txt`** | **完整性校验** | 对应发布文件的 SHA-256 校验值 |

---

## 机制对比：语义清理 vs 传统目录清理

| 维度 | 传统通用清理 / 体积排序工具 | Dustpan |
| --- | --- | --- |
| **识别粒度** | 按扩展名、缓存路径或文件夹体积粗筛 | 8 大语义扫描器，结合锁文件、活跃时间、Git 状态与文件头内容判定 |
| **AI Agent 隐私边界** | 无法区分会话凭据与可删日志 | `sessions`、`attachments`、`vault`、`credentials` 任意层级硬隔离，绝不触碰 |
| **NTFS 硬链接计重** | 重复统计逻辑大小，常出现“删完没腾出空间” | 基于 NTFS `file_id` 核算同卷物理共享块，高收益时给出组合清理方案 |
| **视频渲染中间帧** | 只能靠人工逐个文件夹核对 | `ffprobe` + 内置零依赖纯 Rust MP4/MOV 视频轨解析器，核验成片帧数一致后再降级 |
| **默认勾选与删除** | 往往一键全选直接清空 | 严格 5 项预选门禁；默认走 Windows 回收站并实测验证落点，写入 JSONL 审计日志 |
| **桌面运行体验** | 启动自动全盘狂扫或频繁弹出黑框 | 启动静默等待用户确认目录；所有子进程统一 `CREATE_NO_WINDOW` 零黑框 |

---

## 八大语义扫描模块

| 扫描模块 | 识别对象 | 核心机制与安全边界 |
| --- | --- | --- |
| **AI Agent 数据** | `.claude`、`.codex`、`.gemini`、`.dsh` 日志、恢复快照与更新备份 | `sessions`、`attachments`、`vault`、`credentials` 等隐私与凭据目录任意层级硬隔离 |
| **项目产物与孤儿环境** | 沉睡项目 `node_modules`、`target`、`.venv`、`dist` 及无项目归属的孤儿 `venv` | 校验锁文件与活跃时间分级；孤儿虚拟环境默认不预选，附带重建命令推测 |
| **全局缓存与硬链接** | `uv`、`pnpm`、`npm`、`pip`、`cargo` 等全局开发缓存 | 通过工具自身命令查询真实缓存路径，优先无损 `prune`；同卷硬链接核算物理共享块并在高收益时提供组合清理（`Action::Compound`） |
| **`%TEMP%` 精准去重** | 系统临时目录重复副本、旧安装包与 30 天以上过期残留 | 按「文件大小 → 头尾 8 KB → 完整 SHA-256」三层核验，始终保留最新 1 份副本；硬保护 `Diagnostics` 与被进程锁定的文件 |
| **视频渲染中间帧** | AI 视频与剪辑工作流残留的帧序列目录 | 邻近路径匹配成片视频，优先 `ffprobe`，无环境时自动启用纯 Rust ISO BMFF（MP4 / MOV / M4V）帧数核验 |
| **Git Worktree 与分支** | 遗留的 Git Worktree 与已合并分支 | 基于 `git merge-tree --write-tree` 识别 squash / rebase 合并；清理含未提交改动的 Worktree 前先写入永久 Git 快照 ref，随时可恢复 |
| **本地大模型权重** | Ollama、GGUF、Safetensors 等模型权重文件 | 始终归类为「个人文件」，永不预选，仅清晰呈现空间占用 |
| **浏览器历史清理** | Chrome / Edge 等本地 `History` 数据库 | 永不预选；仅当目标浏览器关闭且文件未锁定时开放白名单表 `DELETE + VACUUM`，密码、书签、银行卡与 `Cookies` 永不自动删除 |
| **大户透视与重复大文件** | 规则外未知大目录/大文件、跨目录重复权重与归档 | 交互式 TreeMap 钻取、一键生成 `rules.d/*.toml` 草稿；三段式 SHA-256 去重自动跳过云占位符与硬链接，永不预选 |
| **开放扩展与只读 MCP** | `rules.d/*.toml`、`overrides.toml`、`plugin-api/v1`、`agentsweep mcp` | 物理只读 MCP Server（7 个诊断工具）；L2 Stdio JSON 插件强制只读、默认停用、超时强杀与宿主路径护栏；可选每周只读水位哨兵与中/英双语界面 |

---

## 界面预览

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/assets/evidence-drawer.webp" alt="证据抽屉与硬链接共享分析" />
      <br />
      <sub><b>证据抽屉与共享块分析</b>：每项扫描结果均可查看路径、判定依据、重建命令与 NTFS 共享详情</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/assets/plan-modal.webp" alt="清理计划预览与二次确认" />
      <br />
      <sub><b>计划锁定与二次确认</b>：执行前逐项核对操作类型与预计释放空间，拒绝盲删</sub>
    </td>
  </tr>
</table>

---

## 安全设计

1. **只读扫描 → 计划预演 → 摘要锁定 → 落盘审计**：扫描与清理完全解耦；每次执行前生成带 **SHA-256 摘要** 与 **24 小时有效期** 的清理计划，执行瞬间再次逐项预检文件状态。
2. **五项硬性预选门禁**：只有同时满足 `可重建 + 硬证据（如锁文件）+ 沉睡 >= 30 天 + 7 天内无写入 + 体积 >= 1 MB` 的条目才会默认勾选。个人文件、大模型权重、孤儿虚拟环境、浏览器数据**永不预选**。
3. **回收站实测落点**：文件删除默认走 Windows 回收站，并在完成后实测核验目标是否真的进入回收站，在本地 JSONL 审计日志中如实区分「已移入回收站」与「已永久删除」。
4. **全程原生静默**：所有外部命令调用在 Windows 下统一启用 `CREATE_NO_WINDOW`，桌面端不闪烁任何命令行黑框；软件启动后停留在手动配置页，不擅自开始扫描。

---

## 开发者与本地构建

Dustpan 采用多 crate Rust 引擎 + Tauri v2 前端架构，桌面端与 CLI 共用同一套核心逻辑，无独立常驻后台进程。

<details>
<summary><b>展开查看：CLI 命令行用法</b></summary>

```powershell
# 扫描指定工作目录，同时检查系统 %TEMP% 与全局开发缓存
.\agentsweep.exe scan D:\projects --temp --caches
```

常用扫描开关：

| 参数 | 说明 |
| --- | --- |
| `--caches` | 扫描全局开发缓存与同卷 NTFS 硬链接共享 |
| `--temp` | 扫描 `%TEMP%` 精确重复副本、安装包与过期残留 |
| `--models` | 扫描本地 AI 大模型权重 |
| `--frames` | 扫描并核验视频渲染中间帧 |
| `--browser` | 检查浏览器历史体积与进程锁定状态 |
| `--worktrees` | 扫描 Git Worktree 与已合并分支 |

</details>

<details>
<summary><b>展开查看：源码目录结构</b></summary>

```text
.
├── crates/
│   ├── core/       # 数据模型、Tier 分级、Report 汇总与共享块去重
│   ├── fs/         # Windows 长短路径规范化、NTFS 硬链接 file_id、文件锁探测、静默子进程封装
│   ├── scan/       # 8 大语义扫描器（项目、Agent、缓存+硬链接、Temp、渲染帧、模型、Worktree、浏览器）
│   ├── plan/       # 清理计划生成、SHA-256 摘要与 24 小时有效期校验
│   ├── exec/       # 回收站落点核验、原生命令执行、Git 快照 ref、浏览器白名单 SQLite 擦除、JSONL 日志
│   ├── index/      # Windows 目录索引与扫描加速实验模块
│   └── cli/        # 命令行入口（agentsweep）
└── desktop/
    ├── src/        # React 19 + TypeScript + Tailwind v4 Liquid Glass 前端
    └── src-tauri/  # Tauri v2 桌面外壳（直接复用本地 Rust crates）
```

</details>

<details>
<summary><b>展开查看：从源码构建、打包与运行测试</b></summary>

**环境要求**：Windows 10 / 11 (x64)、Rust 1.85+ (Edition 2024) + MSVC 工具链、Node.js 20+ 与 pnpm 10+（打包安装程序另需 `cargo install tauri-cli`）。

```powershell
# 1. 构建 CLI -> target/release/agentsweep.exe
cargo build --release

# 2. 构建桌面端 GUI -> desktop/src-tauri/target/release/dustpan.exe
cd desktop
pnpm install
pnpm build
cd src-tauri
cargo build --release

# 3. 打包 Windows NSIS 一键安装程序 -> desktop/src-tauri/target/release/bundle/nsis/
cargo tauri build --bundles nsis

# 4. 运行静态检查与单元测试
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --lib --bins --test scan_tests
```

</details>

---

## 版本记录

- **[`v0.5.0`](https://github.com/SparkforDream/dustpan/releases/tag/v0.5.0)**：深度解析 Ollama OCI 清单引用计数并无损清理未引用孤儿 Blob（单模型仅调 `ollama rm`、永不预选）；支持 HuggingFace 按仓库、大权重目录按单文件拆细展示及 `.incomplete` / `.part` / `-partial` 断传残片清理；新增 2.5 秒超时保护的 Docker BuildKit 与无标签悬空镜像在线探针（绝不附带 `-a`）；扩展 OpenCode、Goose、Roo Code、Cline、Antigravity IDE、IDE `extensions/.obsolete` 废弃扩展、npx MCP、pipx、NVIDIA DXCache、DirectX Shader、Android SDK Temp 与 Unity 缓存；桌面端新增 `Ctrl+K` 全局命令面板、脱敏 Markdown 体检报告导出、顶栏快捷预设切换、SVG 空间趋势折线图、Win32 固定盘实时余量条、日志多维筛选与脱敏 CSV/JSON 账单导出、`rules.toml` 可视化三态审计与 `dustpan-config/v1` 配置导入导出。
- **[`v0.4.0`](https://github.com/SparkforDream/dustpan/releases/tag/v0.4.0)**：新增 WSL2 / Docker 虚拟磁盘引导式无损压缩向导（自动检测运行实例，匹配 Pro 版 `Optimize-VHD` 或家庭版 `diskpart` 只读压缩，绝不删除原 `.vhdx`）；新增本地脱敏空间快照与暴涨大户 Diff 追踪（记录最近 30 次扫描变化，CLI 同步支持）；新增声明式外部规则扩展 `%LOCALAPPDATA%\Dustpan\rules.toml`（敏感目录硬拦截、强制永不预选）；新增多工作区扫描预设与二期缓存识别（Playwright、Puppeteer、Poetry、Flutter Pub、Gradle Wrapper、Kiro IDE 与 JetBrains 旧版缓存）；补齐 Scoop / Winget 分发清单模板、GitHub Issue 模板与 `CONTRIBUTING.md`。
- **[`v0.3.0`](https://github.com/SparkforDream/dustpan/releases/tag/v0.3.0)**：新增 WSL2 / Docker Desktop 虚拟磁盘（`.vhdx`）只读体检与一键复制瘦身指引；开发缓存扩展至 Conda/Mamba `pkgs`、Gradle、Maven 与 Go Module Cache，支持自定义本地模型仓；新增 Cursor / VS Code / Windsurf / Trae 的 AppData 安全缓存扫描（硬规则隔离配置与会话）；分类页支持按体积/闲置/安全等级排序、批量快选与行内快捷定位/忽略，总览页新增扫描耗时与历史累计释放战绩。
- **[`v0.2.0`](https://github.com/SparkforDream/dustpan/releases/tag/v0.2.0)**：全面重构底层文件系统遍历引擎（零额外系统调用 NTFS 元数据直读 + 多线程并发调度 + 纯 Rust 内存工具解析），开发缓存全量扫描提速 **15x–23x**；新增目录白名单（忽略列表）、主流 AI/开发环境变量感知、清理后 0ms 增量刷新、一键回收站、脱敏诊断摘要与轻量版本更新检查，NSIS 安装包同步内嵌 GNU AGPL-3.0。
- **[`v0.1.1`](https://github.com/SparkforDream/dustpan/releases/tag/v0.1.1)**：底层删除引擎升级为 Windows 原生进程内 COM `IFileOperation` 分块批量移入回收站（彻底消除 PowerShell 非交互式报错与中文乱码）、双击启动自动请求管理员权限（UAC）、修复 Junction 跨盘回收站计数并增加清晰的 HRESULT 中文诊断提示。
- **[`v0.1.0`](https://github.com/SparkforDream/dustpan/releases/tag/v0.1.0)**：首个公开发行版，包含 8 大语义扫描与执行引擎、无边框 Liquid Glass 桌面端、CLI 工具及 Windows NSIS 一键安装程序。

## 作者与交流

更多演示视频、开发动态与效率工具分享，欢迎访问作者的 [B 站个人主页](https://space.bilibili.com/178820690)。

## License

[GNU AGPL-3.0](./LICENSE)
