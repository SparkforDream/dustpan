# Dustpan v1.0.0 稳定协议与开放插件开发规范

> 协议状态：**Frozen (v1.0.0)** — 面向长期稳定与向后兼容冻结。

Dustpan 采用**两层可扩展架构**（L1 声明式规则包 + L2 Stdio JSON 子进程插件），配合**物理只读 MCP Server** 与 **内置规则覆写层**，确保核心引擎稳定免维护后，社区仍可持续覆盖新兴 AI Agent、IDE 与本地模型生态。

---

## 一、L1 声明式规则包（`rules.d/*.toml`）

存放目录：`%LOCALAPPDATA%\Dustpan\rules.d\*.toml`（同时兼容旧版 `%LOCALAPPDATA%\Dustpan\rules.toml`）。

```toml
[[rule]]
id = "my-agent-cache"
label = "MyAgent 临时缓存"
path = "%LOCALAPPDATA%\\MyAgent\\cache"
env_var = "MY_AGENT_CACHE"
tier = "regenerable" # regenerable | yours | guide
reason = "可安全重建的缓存目录"
restore = "下次启动 MyAgent 自动重建"
```

安全约束：
1. 外部规则**永不默认预选**（`preselected = false`）。
2. 所有路径均经宿主安全护栏校验，自动拦截盘根、用户主目录、`Windows` / `System32` / `Program Files`、`.ssh` / `.aws` / `.gnupg` / 凭据库与含 `..` 的未解析路径。

---

## 二、L2 Stdio JSON 只读插件协议（`plugin-api/v1`）

存放目录：`%LOCALAPPDATA%\Dustpan\plugins\<plugin-id>\`

### 1. 清单文件 `plugin.json`

```json
{
  "api_version": "plugin-api/v1",
  "id": "sample-stale-logs",
  "name": "示例：过期日志扫描插件",
  "version": "1.0.0",
  "description": "在扫描根下只读发现归档日志目录",
  "author": "SparkforDream",
  "command": "powershell",
  "args": ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "discover.ps1"],
  "timeout_ms": 5000,
  "enabled": false
}
```

### 2. Stdin 输入（宿主 → 插件）

```json
{
  "api_version": "plugin-api/v1",
  "platform": "windows",
  "roots": ["D:\\workspace"],
  "home_dir": "C:\\Users\\Alice",
  "local_app_data": "C:\\Users\\Alice\\AppData\\Local",
  "roaming_app_data": "C:\\Users\\Alice\\AppData\\Roaming"
}
```

### 3. Stdout 输出（插件 → 宿主）

```json
{
  "api_version": "plugin-api/v1",
  "items": [
    {
      "id": "stale-log-1",
      "title": "过期归档日志",
      "label": "logs-archive",
      "path": "D:\\workspace\\logs-archive",
      "kind": "dev-cache",
      "tier": "regenerable",
      "size_bytes": 104857600,
      "reason": "由插件只读发现的归档日志目录",
      "restore": "移入回收站，可在回收站还原"
    }
  ]
}
```

### 4. 不可绕过的宿主安全红线

1. **只读发现 + 宿主代执行**：插件严禁直接删除文件，且协议物理禁止下发 `Action::Command` 或 `Action::Erase`（杜绝 RCE）。
2. **默认不启用、默认不预选**：导入的插件默认 `enabled = false`；运行产出的条目一律强制 `preselected = false`。
3. **进程沙箱限制**：Windows 下强制 `CREATE_NO_WINDOW` 无黑框运行，超时强杀（默认 `5000 ms`，硬上限 `15000 ms`），stdout 硬上限 `4 MB`。
4. **全量路径护栏**：每条输出路径都须真实存在、为绝对路径、无 `..` 且未命中系统/凭据目录，否则宿主直接拦截并写入审计日志。

---

## 三、内置规则可覆写层（`dustpan-config/v1`）

文件路径：`%LOCALAPPDATA%\Dustpan\overrides.toml`

```toml
config_version = "dustpan-config/v1"
disabled_rules = ["cargo-git"]

[[rule_overrides]]
id = "rust-target"
stale_days = 14
force_unselected = false
extra_paths = ["D:\\shared-caches\\custom-tool"]
```

---

## 四、CLI JSON 与物理只读 MCP 契约

- **CLI 报告契约**：`schema = "agentsweep.report.v1"`，`schema_version = "1.0.0"`。
- **冻结退出码**：`0` 正常；`1` 运行或 I/O 错误；`2` 参数错误或摘要校验失败；`3` 部分清理项失败。
- **物理只读 MCP Server**（`agentsweep mcp`）：编译期不依赖执行器 crate，仅暴露 7 个只读诊断工具：`dustpan_scan`、`dustpan_preview_plan`、`dustpan_volumes`、`dustpan_audit_rules`、`dustpan_heavy_uncovered`、`dustpan_duplicates`、`dustpan_list_plugins`。
