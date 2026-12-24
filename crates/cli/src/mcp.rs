//! Dustpan 内置只读 MCP Server（`agentsweep mcp` · stdio JSON-RPC 2.0）。
//!
//! ## 安全铁律（编译期物理隔离）
//!
//! 本模块刻意**不依赖、不导入 `agentsweep_exec`**，仅暴露 4 个只读诊断工具：
//! - `dustpan_scan`：只读扫描工作区与开发缓存，返回结构化报告
//! - `dustpan_preview_plan`：纯内存构建清理预演计划，零落盘、零删除
//! - `dustpan_volumes`：实时查询本机 Windows 固定磁盘余量
//! - `dustpan_audit_rules`：校验 `rules.toml` 与 `rules.d/*.toml` 规则包状态
//!
//! AI Agent 仅可读取诊断信息与提议清理项，确认与执行权永远锁在用户手中。

use std::io::{BufRead, Write};

use agentsweep_core::{Report, human};
use agentsweep_plan::build_plan;
use agentsweep_scan::{
    DEFAULT_DUPLICATE_MIN_BYTES, DEFAULT_HEAVY_MIN_BYTES, ScanConfig, default_custom_rules_dir,
    default_custom_rules_path, default_plugins_dir, list_custom_rule_packs, list_plugins, scan,
    scan_duplicate_files, scan_heavy_uncovered,
};
use serde_json::{Value, json};

const SUPPORTED_PROTOCOL_VERSION: &str = "2024-11-05";
const MCP_SCHEMA_VERSION: &str = "dustpan.mcp.v1";

/// 在标准输入/输出上启动只读 MCP 服务循环。
pub fn serve_stdio() -> Result<(), String> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve(stdin.lock(), stdout.lock())
}

/// 泛型读写流版本，便于单元测试直接用内存缓冲验证完整 JSON-RPC 会话。
pub fn serve<R: BufRead, W: Write>(reader: R, mut writer: W) -> Result<(), String> {
    for line_res in reader.lines() {
        let line = line_res.map_err(|e| format!("读取 MCP stdin 失败：{e}"))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(reply) = handle_raw_message(trimmed) {
            let encoded =
                serde_json::to_string(&reply).map_err(|e| format!("序列化 MCP 响应失败：{e}"))?;
            writeln!(writer, "{encoded}").map_err(|e| format!("写入 MCP stdout 失败：{e}"))?;
            writer
                .flush()
                .map_err(|e| format!("刷新 MCP stdout 失败：{e}"))?;
        }
    }
    Ok(())
}

/// 处理单条 JSON-RPC 2.0 消息；通知类（无 `id`）按规范返回 `None`。
#[must_use]
pub fn handle_raw_message(raw: &str) -> Option<Value> {
    let req: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(err) => {
            return Some(jsonrpc_error(
                Value::Null,
                -32700,
                format!("Parse error: {err}"),
            ));
        }
    };

    let id = req.get("id").cloned();
    let Some(method) = req.get("method").and_then(Value::as_str) else {
        return id.map(|req_id| jsonrpc_error(req_id, -32600, "Invalid Request: missing method".into()));
    };

    // JSON-RPC Notification：无 id 字段时不返回响应
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let req_id = id.unwrap_or(Value::Null);
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "initialize" => {
            let client_ver = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(SUPPORTED_PROTOCOL_VERSION);
            let negotiated = match client_ver {
                "2025-03-26" | "2024-11-05" => client_ver,
                _ => SUPPORTED_PROTOCOL_VERSION,
            };
            Some(jsonrpc_ok(
                req_id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": "dustpan",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": "Dustpan MCP Server is strictly read-only. Use dustpan_scan, dustpan_preview_plan, dustpan_volumes, and dustpan_audit_rules for disk diagnostics; deletion must always be confirmed and executed locally by the user."
                }),
            ))
        }
        "ping" => Some(jsonrpc_ok(req_id, json!({}))),
        "tools/list" => Some(jsonrpc_ok(req_id, json!({ "tools": tool_definitions() }))),
        "tools/call" => Some(handle_tool_call(req_id, &params)),
        _ => Some(jsonrpc_error(
            req_id,
            -32601,
            format!("Method not found: {method}"),
        )),
    }
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn tool_definitions() -> Value {
    let ro_annotations = json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    });

    json!([
        {
            "name": "dustpan_scan",
            "description": "Read-only semantic disk scan for AI Agent caches, Rust/Cargo/Rustup caches, developer build artifacts, local models, and custom rules. Never deletes files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "roots": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Workspace root directories to scan for project build artifacts (optional)."
                    },
                    "include_caches": { "type": "boolean", "default": true, "description": "Include global dev caches (Cargo, Rustup, sccache, pnpm, uv, Conda, Go, Gradle, Maven, etc.)." },
                    "include_models": { "type": "boolean", "default": false, "description": "Include local LLM model weights (Ollama, HuggingFace, LM Studio)." },
                    "include_frames": { "type": "boolean", "default": false, "description": "Include render frame sequences." },
                    "include_browser": { "type": "boolean", "default": false, "description": "Include browser privacy traces (never preselected)." },
                    "include_worktrees": { "type": "boolean", "default": false, "description": "Include Git worktrees and merged branches." },
                    "include_temp": { "type": "boolean", "default": false, "description": "Include Windows Temp leftovers." },
                    "include_vhdx": { "type": "boolean", "default": false, "description": "Include read-only WSL2 / Docker VHDX inspection." },
                    "agent_home": { "type": "boolean", "default": false, "description": "Scan only AI Agent & AI IDE home directories." },
                    "exclude_paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Directories to exclude from scanning."
                    },
                    "custom_model_dirs": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Additional local model directories."
                    },
                    "max_things": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "default": 50,
                        "description": "Maximum number of top items (sorted by reclaimable size) to include."
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "dustpan_preview_plan",
            "description": "Build a dry-run cleanup plan in memory without touching the filesystem. Returns exact target paths, actions, reclaimable bytes, and restore hints.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "roots": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Workspace roots to scan before generating the preview plan."
                    },
                    "include_caches": { "type": "boolean", "default": true },
                    "include_models": { "type": "boolean", "default": false },
                    "include_worktrees": { "type": "boolean", "default": false },
                    "include_temp": { "type": "boolean", "default": false },
                    "include_vhdx": { "type": "boolean", "default": false },
                    "select_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Explicit item IDs from dustpan_scan to include in the dry-run plan (defaults to preselected items if omitted)."
                    },
                    "exclude_paths": {
                        "type": "array",
                        "items": { "type": "string" }
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "dustpan_volumes",
            "description": "Query real-time Windows fixed drive capacity, used bytes, and free space via native Win32 API.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "dustpan_audit_rules",
            "description": "Audit external declarative rule files (rules.toml and rules.d/*.toml) for safety compliance, enable status, and current disk usage.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "custom_rules_path": {
                        "type": "string",
                        "description": "Optional override path for legacy rules.toml."
                    },
                    "custom_rules_dir": {
                        "type": "string",
                        "description": "Optional override directory for rules.d/*.toml packs."
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "dustpan_heavy_uncovered",
            "description": "Read-only directory heavyweight breakdown for folders and large files outside built-in rules. Never deletes files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "root": { "type": "string", "description": "Directory path to inspect." },
                    "covered_paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional already-covered paths to exclude from uncovered breakdown."
                    },
                    "exclude_paths": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "top_n": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 },
                    "min_mb": { "type": "integer", "minimum": 0, "default": 10 }
                },
                "required": ["root"],
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "dustpan_duplicates",
            "description": "Read-only 3-stage exact SHA-256 duplicate large file scanner across roots. Skips cloud placeholders and hardlinks; never deletes files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "roots": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Directories to scan for duplicate large files."
                    },
                    "exclude_paths": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "min_mb": { "type": "integer", "minimum": 1, "default": 32 },
                    "max_groups": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 }
                },
                "required": ["roots"],
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "dustpan_list_plugins",
            "description": "List installed Dustpan L2 discovery-only plugins (plugin-api/v1) with validation and enabled status.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "plugins_dir": {
                        "type": "string",
                        "description": "Optional override plugins directory."
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        }
    ])
}

fn handle_tool_call(req_id: Value, params: &Value) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return jsonrpc_error(req_id, -32602, "Invalid params: missing tool name".into());
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let payload = match name {
        "dustpan_scan" => Ok(tool_scan(&args)),
        "dustpan_preview_plan" => Ok(tool_preview_plan(&args)),
        "dustpan_volumes" => Ok(tool_volumes()),
        "dustpan_audit_rules" => Ok(tool_audit_rules(&args)),
        "dustpan_heavy_uncovered" => tool_heavy_uncovered(&args),
        "dustpan_duplicates" => tool_duplicates(&args),
        "dustpan_list_plugins" => Ok(tool_list_plugins(&args)),
        _ => Err(format!(
            "Unknown or disallowed tool '{name}'. Dustpan MCP server only exposes read-only diagnostic tools: dustpan_scan, dustpan_preview_plan, dustpan_volumes, dustpan_audit_rules, dustpan_heavy_uncovered, dustpan_duplicates, dustpan_list_plugins."
        )),
    };

    match payload {
        Ok(data) => {
            let text = serde_json::to_string_pretty(&data).unwrap_or_else(|_| "{}".to_string());
            jsonrpc_ok(
                req_id,
                json!({
                    "content": [
                        {
                            "type": "text",
                            "text": text
                        }
                    ],
                    "structuredContent": data,
                    "isError": false
                }),
            )
        }
        Err(msg) => jsonrpc_ok(
            req_id,
            json!({
                "content": [
                    {
                        "type": "text",
                        "text": msg
                    }
                ],
                "isError": true
            }),
        ),
    }
}

fn parse_string_array(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_bool(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn build_scan_config(args: &Value) -> ScanConfig {
    let roots = parse_string_array(args, "roots");
    let mut cfg = ScanConfig::new(roots);
    cfg.include_caches = parse_bool(args, "include_caches", true);
    cfg.include_models = parse_bool(args, "include_models", false);
    cfg.include_frames = parse_bool(args, "include_frames", false);
    cfg.include_browser = parse_bool(args, "include_browser", false);
    cfg.include_worktrees = parse_bool(args, "include_worktrees", false);
    cfg.include_temp = parse_bool(args, "include_temp", false);
    cfg.include_vhdx = parse_bool(args, "include_vhdx", false);
    cfg.agent_home = parse_bool(args, "agent_home", false);
    cfg.exclude_paths = parse_string_array(args, "exclude_paths");
    cfg.custom_model_dirs = parse_string_array(args, "custom_model_dirs");
    cfg
}

fn tool_scan(args: &Value) -> Value {
    let cfg = build_scan_config(args);
    let max_things = args
        .get("max_things")
        .and_then(Value::as_u64)
        .map_or(50, |n| n.clamp(1, 200) as usize);

    let report = scan(&cfg);
    let totals = report.totals();
    let truncated = report.things.len() > max_things;
    let things: Vec<&agentsweep_core::Thing> = report.things.iter().take(max_things).collect();

    json!({
        "schema": Report::SCHEMA,
        "schema_version": Report::SCHEMA_VERSION,
        "mcp_schema": MCP_SCHEMA_VERSION,
        "read_only": true,
        "as_of": report.as_of,
        "roots": report.roots,
        "scanned_dirs": report.scanned_dirs,
        "scanned_files": report.scanned_files,
        "totals": {
            "things": totals.things,
            "items": totals.items,
            "bytes": totals.bytes,
            "reclaimable": totals.reclaimable,
            "reclaimable_human": human(totals.reclaimable),
            "preselected": totals.preselected,
            "preselected_human": human(totals.preselected)
        },
        "truncated": truncated,
        "issues": report.issues,
        "things": things
    })
}

fn tool_preview_plan(args: &Value) -> Value {
    let cfg = build_scan_config(args);
    let select_ids = parse_string_array(args, "select_ids");
    let report = scan(&cfg);
    let selected_slice = if select_ids.is_empty() {
        None
    } else {
        Some(select_ids.as_slice())
    };
    let plan = build_plan(&report, selected_slice, "");
    let total_estimate = plan.total_estimate();

    json!({
        "schema": plan.schema,
        "schema_version": Report::SCHEMA_VERSION,
        "mcp_schema": MCP_SCHEMA_VERSION,
        "read_only": true,
        "dry_run": true,
        "item_count": plan.items.len(),
        "total_estimate": total_estimate,
        "total_estimate_human": human(total_estimate),
        "items": plan.items,
        "next_step_notice": "MCP 仅提供只读诊断与预演，不包含任何删除工具；请用户在 Dustpan 桌面端或本地 CLI 核对后手动执行。"
    })
}

fn tool_volumes() -> Value {
    let volumes = agentsweep_fs::list_fixed_volumes();
    let enriched: Vec<Value> = volumes
        .into_iter()
        .map(|v| {
            json!({
                "drive": v.drive,
                "total_bytes": v.total_bytes,
                "free_bytes": v.free_bytes,
                "used_bytes": v.used_bytes,
                "used_pct": v.used_pct,
                "total_human": human(v.total_bytes),
                "free_human": human(v.free_bytes),
                "used_human": human(v.used_bytes)
            })
        })
        .collect();

    json!({
        "mcp_schema": MCP_SCHEMA_VERSION,
        "read_only": true,
        "volume_count": enriched.len(),
        "volumes": enriched
    })
}

fn tool_audit_rules(args: &Value) -> Value {
    let mut cfg = ScanConfig::new(Vec::new());
    if let Some(p) = args.get("custom_rules_path").and_then(Value::as_str) {
        if !p.trim().is_empty() {
            cfg.custom_rules_path = Some(p.trim().to_string());
        }
    }
    if let Some(d) = args.get("custom_rules_dir").and_then(Value::as_str) {
        if !d.trim().is_empty() {
            cfg.custom_rules_dir = Some(d.trim().to_string());
        }
    }
    let rules_path = cfg
        .custom_rules_path
        .clone()
        .unwrap_or_else(default_custom_rules_path);
    let rules_dir = cfg
        .custom_rules_dir
        .clone()
        .unwrap_or_else(default_custom_rules_dir);
    let packs = list_custom_rule_packs(&cfg);
    let total_rules: usize = packs.iter().map(|p| p.rule_count).sum();
    let total_bytes: u64 = packs.iter().filter(|p| p.enabled).map(|p| p.total_bytes).sum();

    json!({
        "mcp_schema": MCP_SCHEMA_VERSION,
        "read_only": true,
        "rules_path": rules_path,
        "rules_dir": rules_dir,
        "pack_count": packs.len(),
        "total_rules": total_rules,
        "enabled_total_bytes": total_bytes,
        "enabled_total_human": human(total_bytes),
        "packs": packs
    })
}

fn tool_heavy_uncovered(args: &Value) -> Result<Value, String> {
    let root = args
        .get("root")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing required argument 'root'".to_string())?;
    let covered = parse_string_array(args, "covered_paths");
    let excludes = parse_string_array(args, "exclude_paths");
    let top_n = args
        .get("top_n")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 50) as usize;
    let min_bytes = args
        .get("min_mb")
        .and_then(Value::as_u64)
        .map(|mb| mb.saturating_mul(1024 * 1024))
        .unwrap_or(DEFAULT_HEAVY_MIN_BYTES);
    let report = scan_heavy_uncovered(root, &covered, &excludes, 2, top_n, min_bytes);
    Ok(json!({
        "mcp_schema": MCP_SCHEMA_VERSION,
        "read_only": true,
        "report": report,
    }))
}

fn tool_duplicates(args: &Value) -> Result<Value, String> {
    let roots = parse_string_array(args, "roots");
    if roots.is_empty() {
        return Err("Missing required non-empty array argument 'roots'".to_string());
    }
    let excludes = parse_string_array(args, "exclude_paths");
    let min_bytes = args
        .get("min_mb")
        .and_then(Value::as_u64)
        .map(|mb| mb.saturating_mul(1024 * 1024))
        .unwrap_or(DEFAULT_DUPLICATE_MIN_BYTES);
    let max_groups = args
        .get("max_groups")
        .and_then(Value::as_u64)
        .unwrap_or(30)
        .clamp(1, 100) as usize;
    let report = scan_duplicate_files(&roots, &excludes, min_bytes, max_groups);
    Ok(json!({
        "mcp_schema": MCP_SCHEMA_VERSION,
        "read_only": true,
        "report": report,
    }))
}

fn tool_list_plugins(args: &Value) -> Value {
    let dir = args
        .get("plugins_dir")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let plugins = list_plugins(dir);
    json!({
        "mcp_schema": MCP_SCHEMA_VERSION,
        "read_only": true,
        "plugins_dir": dir.map(str::to_string).unwrap_or_else(|| default_plugins_dir().to_string_lossy().to_string()),
        "plugin_count": plugins.len(),
        "plugins": plugins,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn mcp_handshake_and_tools_list_are_strictly_read_only() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
            "\n"
        );
        let mut out = Vec::new();
        serve(Cursor::new(input.as_bytes()), &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        // notifications/initialized 不产生响应，故总计 3 条响应
        assert_eq!(lines.len(), 3);

        let init: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "dustpan");

        let tools_resp: Value = serde_json::from_str(lines[1]).unwrap();
        let tools = tools_resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 7);
        let names: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "dustpan_scan",
                "dustpan_preview_plan",
                "dustpan_volumes",
                "dustpan_audit_rules",
                "dustpan_heavy_uncovered",
                "dustpan_duplicates",
                "dustpan_list_plugins"
            ]
        );
        for tool in tools {
            assert_eq!(tool["annotations"]["readOnlyHint"], Value::Bool(true));
            assert_eq!(tool["annotations"]["destructiveHint"], Value::Bool(false));
        }

        let ping_resp: Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(ping_resp["id"], 3);
    }

    #[test]
    fn mcp_blocks_unknown_or_destructive_tool_calls() {
        let req = r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"dustpan_delete","arguments":{}}}"#;
        let resp = handle_raw_message(req).unwrap();
        assert_eq!(resp["result"]["isError"], Value::Bool(true));
        let msg = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(msg.contains("read-only"));
    }

    #[test]
    fn mcp_volumes_and_audit_and_scan_preview_work_without_mutation() {
        let tmp = std::env::temp_dir().join(format!("dustpan_mcp_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let proj = tmp.join("rust_proj");
        std::fs::create_dir_all(proj.join("target/debug")).unwrap();
        std::fs::write(proj.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::fs::write(proj.join("Cargo.lock"), "# lock").unwrap();
        std::fs::write(proj.join("target/debug/app.bin"), vec![1u8; 6_000_000]).unwrap();

        // 1. dustpan_volumes
        let vol_req = r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"dustpan_volumes","arguments":{}}}"#;
        let vol_resp = handle_raw_message(vol_req).unwrap();
        assert_eq!(vol_resp["result"]["isError"], Value::Bool(false));
        assert!(vol_resp["result"]["structuredContent"]["volume_count"].as_u64().unwrap() >= 1);

        // 2. dustpan_scan（只扫临时目录，关闭全局缓存保持确定性）
        let scan_req = json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "dustpan_scan",
                "arguments": {
                    "roots": [tmp.to_string_lossy()],
                    "include_caches": false
                }
            }
        });
        let scan_resp = handle_raw_message(&scan_req.to_string()).unwrap();
        assert_eq!(scan_resp["result"]["isError"], Value::Bool(false));
        let sc = &scan_resp["result"]["structuredContent"];
        assert_eq!(sc["schema_version"], Report::SCHEMA_VERSION);
        assert_eq!(sc["read_only"], Value::Bool(true));
        let item_id = sc["things"][0]["items"][0]["id"].as_str().unwrap().to_string();

        // 3. dustpan_preview_plan 显式选中 item_id，验证只读且文件未被删除
        let plan_req = json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "dustpan_preview_plan",
                "arguments": {
                    "roots": [tmp.to_string_lossy()],
                    "include_caches": false,
                    "select_ids": [item_id]
                }
            }
        });
        let plan_resp = handle_raw_message(&plan_req.to_string()).unwrap();
        assert_eq!(plan_resp["result"]["isError"], Value::Bool(false));
        assert_eq!(plan_resp["result"]["structuredContent"]["item_count"], 1);
        assert_eq!(plan_resp["result"]["structuredContent"]["dry_run"], Value::Bool(true));
        assert!(proj.join("target/debug/app.bin").exists(), "MCP 绝不能修改或删除任何文件");

        // 4. dustpan_audit_rules（指向空 rules.d）
        let audit_req = json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "dustpan_audit_rules",
                "arguments": {
                    "custom_rules_path": tmp.join("none.toml").to_string_lossy(),
                    "custom_rules_dir": tmp.join("rules.d").to_string_lossy()
                }
            }
        });
        let audit_resp = handle_raw_message(&audit_req.to_string()).unwrap();
        assert_eq!(audit_resp["result"]["isError"], Value::Bool(false));
        assert_eq!(audit_resp["result"]["structuredContent"]["pack_count"], 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
