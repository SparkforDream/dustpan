# Contributing to Dustpan

欢迎为 **Dustpan** 贡献新规则、Bug 修复或界面优化！本项目的核心原则是 **「宁少勿错、证据可核验、安全可撤回」**。

## 1. 本地开发环境

需要 Windows 10/11、Rust 工具链（`cargo` / `clippy`）、Node.js 20+ 与 `pnpm`。

```powershell
# 运行 Rust 引擎全部测试与严格 Lint
cargo test --workspace --lib --bins --test scan_tests
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --manifest-path desktop/src-tauri/Cargo.toml -- -D warnings

# 启动桌面端前端类型检查与构建
cd desktop
pnpm install
pnpm build
```

## 2. 如何新增一条清理规则（最推荐的贡献方式）

Dustpan 的绝大多数规则都是声明式数据表，改动只需十几行代码：

1. **项目级构建产物**（如 `node_modules` / `target` / `.venv`）：编辑 `crates/scan/src/rules.rs` 的 `ARTIFACT_RULES`。每条规则**必须**提供 `inner`（产物内自证文件）或 `parent_marker`（项目根特征文件），绝不凭目录名盲猜。
2. **全局开发缓存**（如 Conda / Gradle / Playwright）：编辑 `crates/scan/src/caches.rs` 的 `RULES`。优先填写 `env_vars` 感知外迁路径；若工具有官方 `prune`/`clean` 命令，优先填 `prune` 而非整目录删除。
3. **AI Agent 与 AI IDE 残留**：编辑 `crates/scan/src/agenthome.rs`。严禁触碰 `User`、`globalStorage`、`workspaceStorage`、`sessions`、`credentials`、`Cookies` 等任何用户状态或登录态目录，并确保单测 `ide_rules_never_touch_user_state` 与 `rules_are_not_protected` 通过。
4. **本地模型权重**：编辑 `crates/scan/src/models.rs`。所有模型项**永远锁定 `Tier::Yours` 且 `preselected: false`**。
5. **自定义外部规则（免编译测试）**：也可以在 `%LOCALAPPDATA%\Dustpan\rules.toml` 中编写个人规则进行验证。

## 3. 安全红线（PR 必检）

- `Tier::Guide` 永远不可执行、不可计入可释放字节。
- 模型与浏览器记录永远不得默认预选。
- Windows 子进程一律通过 `agentsweep_fs::silent_command` 启动（保持 `CREATE_NO_WINDOW`，禁止弹出黑框）。
- 所有文件删除必须经 `real_path()` 归一化，并优先走原生 COM `IFileOperation` 移入回收站。

## 4. License

本项目采用 [GNU AGPL-3.0](./LICENSE)。提交 PR 即表示你同意你的贡献按相同许可证发布。
