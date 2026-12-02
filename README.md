# Dustpan

**Windows 原生 AI 时代开发者磁盘空间分析与安全清理工具（Rust 引擎 + Tauri v2 液态玻璃桌面端）。**

灵感来自仅支持 macOS 的 [SuckMyDisk](https://github.com/kadaliao/suck-my-disk)。Dustpan 将「语义级安全判定、透明可恢复、只读先行、执行二次确认」的理念完整带到 Windows 11，专治 AI Agent 数据膨胀、沉睡项目依赖、NTFS 硬链接重复计重、AI 视频渲染中间帧与 `%TEMP%` 冗余残留。

> 当前里程碑：**`v0.1.0`** — 完整 Rust 多 crate 扫描/计划/执行引擎 + 无边框 Liquid Glass 桌面应用（CLI 与 GUI 共用核心逻辑）。

---

## 核心能力

### 1. 语义级扫描（覆盖传统清理工具盲区）
- **AI Agent 数据目录**：识别 `.claude`、`.codex`、`.gemini`、`.dsh` 等目录中的日志、恢复快照与更新备份；`sessions`、`attachments`、`vault`、`credentials` 等隐私/凭据目录在任意层级硬隔离，绝不触碰。
- **项目产物与孤儿虚拟环境**：扫描沉睡项目的 `node_modules`、`target`、`.venv`、`dist` 等可重建产物，同时检测无项目归属的孤儿 Python `venv`（默认不预选，附重建命令推测）。
- **全局开发缓存与 NTFS 同卷硬链接共享记账**：通过工具自身命令查询真实路径（`uv cache dir`、`pnpm store path`、`npm config get cache` 等，不写死路径），优先执行无损 `prune`；针对 `uv cache` / `pnpm store` 与虚拟环境之间的同卷硬链接，自动核算物理共享块并在高收益时给出组合清理（`Action::Compound`），避免重复计重与“删了没腾出空间”的陷阱。
- **系统 `%TEMP%` 三层识别**：按「文件大小 → 头尾 8 KB → 完整 SHA-256」精确去重（始终保留最新 1 份副本）、识别旧安装包与 30 天以上未访问残留，硬保护 `Diagnostics` 转储与正在被进程锁定的文件。
- **AI 视频渲染中间帧核验**：在帧序列目录邻近路径定位成片视频，优先调用 `ffprobe`，在无 `ffprobe` 环境下内置零依赖纯 Rust ISO BMFF（MP4/MOV/M4V）视频轨解析器（`moov → trak(vide) → stbl → stsz/stts`），帧数核验一致后自动降级为可安全重建。
- **Git Worktree 与已合并分支**：基于 `git merge-tree --write-tree` 识别 squash / rebase 合并形态，清理含未提交改动的 Worktree 前先写入永久 Git 快照 ref，随时可恢复。
- **浏览器历史白名单擦除**：默认永不预选；仅当目标浏览器进程关闭且文件未锁定时，开放 `History` 严格白名单表 `DELETE + VACUUM`，密码、书签、银行卡表（`credit_cards`）与 `Cookies` 永不自动删除。
- **本地大模型权重**：发现 Ollama / GGUF / Safetensors 大模型文件，始终归类为「个人文件」，永不预选。

### 2. 安全红线与四道确认机制
- **预选门禁**：只有同时满足 `可重建 + 硬证据（如锁文件）+ 沉睡 >= 30 天 + 7 天内无写入 + 体积 >= 1 MB` 才默认勾选；个人文件、模型权重、浏览器记录永不预选。
- **只读扫描 → 计划预演 → 摘要锁定 → 落盘审计**：扫描与清理完全解耦；生成带 SHA-256 摘要与 24 小时有效期的清理计划，执行前逐项预检；所有删除默认走 Windows 回收站，并实测验证回收站落点，在本地 JSONL 日志中如实区分「已移入回收站」与「已永久删除」。
- **零控制台黑框**：所有外部子进程调用在 Windows 下统一启用 `CREATE_NO_WINDOW`，桌面端全程静默流畅。

### 3. Windows 11 Liquid Glass 桌面体验
- 无边框原生阴影窗口 + 一体化液态玻璃材质，支持跟随系统深浅色与手动切换。
- 启动后静默等待用户确认目录与扫描范围，不擅自开扫。
- 加权阶段动态重分配进度条：不弹射、不硬推、不提前到 100%、不卡 99%。

---

## 项目结构

```text
.
├── crates/
│   ├── core/       # 数据模型、Tier 分级、Report 汇总与共享去重
│   ├── fs/         # Windows 长路径/短路径、NTFS 硬链接 file_id、文件锁探测、静默子进程封装
│   ├── scan/       # 8 大语义扫描器（项目、Agent、缓存+硬链接、Temp、渲染帧、模型、Worktree、浏览器）
│   ├── plan/       # 计划生成、SHA-256 摘要与 24 小时有效期校验
│   ├── exec/       # 回收站实测落点、原生命令执行、Git 快照 ref、浏览器白名单 SQLite 擦除、JSONL 日志
│   ├── index/      # Windows 目录索引与加速实验模块
│   └── cli/        # 命令行入口（agentsweep）
└── desktop/
    ├── src/        # React 19 + TypeScript + Tailwind v4 Liquid Glass 前端
    └── src-tauri/  # Tauri v2 桌面外壳（直接复用本地 Rust crates，无独立后端进程）
```

---

## 本地构建

### 环境要求
- Windows 10 / 11（x64）
- Rust 1.85+（Edition 2024）与 MSVC 工具链
- Node.js 20+ 与 pnpm 10+（仅构建桌面 GUI 时需要）
- Microsoft Edge WebView2 Runtime（Windows 11 默认自带）

### 1. 构建并运行 CLI

```powershell
cargo build --release
.\target\release\agentsweep.exe scan D:\projects --temp --caches
```

常用参数：
- `--caches`：扫描全局开发缓存与同卷硬链接共享
- `--temp`：扫描 `%TEMP%` 精确重复副本、安装包与过期残留
- `--models`：扫描本地 AI 模型权重
- `--frames`：扫描并核验视频渲染中间帧
- `--browser`：检查浏览器历史与锁定状态
- `--worktrees`：扫描 Git Worktree 与已合并分支

### 2. 构建桌面端 GUI（Tauri v2）

```powershell
cd desktop
pnpm install
pnpm build

cd src-tauri
cargo build --release
```

编译产物位于 `desktop/src-tauri/target/release/agentsweep-gui.exe`（后续版本将统一二进制命名为 `dustpan`）。

### 3. 运行测试与检查

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --lib --bins --test scan_tests
```

---

## 版本里程碑

- **`v0.1.0`**：完成 Windows Rust 核心扫描/计划/执行引擎（全部 8 大语义模块）与 Tauri v2 无边框 Liquid Glass 桌面端初版。可执行文件将通过 GitHub Releases 分发，不纳入源码仓库历史。

## License

[MIT](./LICENSE)
