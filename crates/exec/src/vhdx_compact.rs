//! WSL2 / Docker Desktop `.vhdx` 引导式安全压缩（绝不删除虚拟磁盘）。
//!
//! 相比手动敲多条管理员命令，这里提供两段式安全流程：
//! 1. `probe_vhdx_compact`（只读预检）：探测物理占用、运行中 WSL 发行版、Docker 进程状态，
//!    并判断系统是否有 Hyper-V `Optimize-VHD`（专业版/企业版）还是走 `diskpart` 只读挂载压缩（家庭版）。
//! 2. `run_vhdx_compact`（用户显式确认后执行）：执行 `wsl --shutdown` -> 压缩 `.vhdx` ->
//!    重新测算释放字节并写入本地日志。整个过程绝不执行任何删除或写挂载操作。

use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

use agentsweep_fs as wfs;
use serde::{Deserialize, Serialize};

use crate::journal;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VhdxCompactProbe {
    pub path: String,
    pub exists: bool,
    pub before_bytes: u64,
    pub has_optimize_vhd: bool,
    pub wsl_running: Vec<String>,
    pub docker_running: bool,
    pub recommended_method: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VhdxCompactResult {
    pub ok: bool,
    pub method: String,
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub freed_bytes: u64,
    pub message: String,
    pub detail: String,
}

fn is_valid_vhdx_path(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return false;
    }
    let p = Path::new(trimmed);
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("vhdx"))
}

fn measure_physical_bytes(path: &str) -> Option<u64> {
    if let Some(info) = wfs::file_info(path) {
        return Some(if info.alloc > 0 { info.alloc } else { info.logical });
    }
    let meta = std::fs::metadata(wfs::long_path(path)).ok()?;
    Some(meta.file_size())
}

/// 解码 `wsl.exe` 常见的 UTF-16LE 输出（含或不含 BOM）以及普通 UTF-8。
#[must_use]
pub fn decode_wsl_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let looks_utf16 = (bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE)
        || (bytes.len() >= 4 && bytes[1] == 0 && bytes[3] == 0);
    if looks_utf16 {
        let slice = if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
            &bytes[2..]
        } else {
            bytes
        };
        let u16s: Vec<u16> = slice
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s).replace('\0', "")
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn list_running_wsl_distros() -> Vec<String> {
    let mut cmd = wfs::silent_command("wsl.exe");
    cmd.args(["--list", "--running", "--quiet"]);
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    decode_wsl_output(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_docker_desktop_running() -> bool {
    let mut cmd = wfs::silent_command("tasklist.exe");
    cmd.args(["/FI", "IMAGENAME eq Docker Desktop.exe", "/NH"]);
    let Ok(out) = cmd.output() else {
        return false;
    };
    let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
    text.contains("docker desktop.exe")
}

fn has_optimize_vhd_cmdlet() -> bool {
    let mut cmd = wfs::silent_command("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "if (Get-Command Optimize-VHD -ErrorAction SilentlyContinue) { exit 0 } else { exit 1 }",
    ]);
    cmd.output().is_ok_and(|o| o.status.success())
}

/// 只读预检目标 `.vhdx` 的压缩条件（不关闭任何服务，不修改文件）。
#[must_use]
pub fn probe_vhdx_compact(path: &str) -> VhdxCompactProbe {
    let normalized = wfs::real_path(path);
    let valid = is_valid_vhdx_path(&normalized);
    let exists = valid && wfs::is_file(&normalized);
    let before_bytes = if exists {
        measure_physical_bytes(&normalized).unwrap_or(0)
    } else {
        0
    };
    let has_opt = has_optimize_vhd_cmdlet();
    let wsl_running = list_running_wsl_distros();
    let docker_running = is_docker_desktop_running();

    VhdxCompactProbe {
        path: normalized,
        exists,
        before_bytes,
        has_optimize_vhd: has_opt,
        wsl_running,
        docker_running,
        recommended_method: if has_opt {
            "optimize-vhd".to_string()
        } else {
            "diskpart".to_string()
        },
    }
}

/// 执行安全的 `.vhdx` 压缩流程（先 `wsl --shutdown`，再用 `Optimize-VHD` 或 `diskpart` 只读挂载压缩）。
#[must_use]
pub fn run_vhdx_compact(path: &str) -> VhdxCompactResult {
    let normalized = wfs::real_path(path);
    if !is_valid_vhdx_path(&normalized) {
        return VhdxCompactResult {
            ok: false,
            method: "none".to_string(),
            before_bytes: 0,
            after_bytes: 0,
            freed_bytes: 0,
            message: "安全拦截：目标路径不是 .vhdx 虚拟磁盘文件".to_string(),
            detail: normalized,
        };
    }
    if !wfs::is_file(&normalized) {
        return VhdxCompactResult {
            ok: false,
            method: "none".to_string(),
            before_bytes: 0,
            after_bytes: 0,
            freed_bytes: 0,
            message: "未找到指定的 .vhdx 文件".to_string(),
            detail: normalized,
        };
    }

    let before_bytes = measure_physical_bytes(&normalized).unwrap_or(0);

    // 1. 关闭 WSL 实例以释放 .vhdx 独占锁
    let mut shut = wfs::silent_command("wsl.exe");
    shut.arg("--shutdown");
    let _ = shut.output();
    std::thread::sleep(Duration::from_millis(1500));

    // 2. 自动选择 Optimize-VHD（专业版）或 diskpart 只读挂载压缩（全版本通用）
    let use_opt = has_optimize_vhd_cmdlet();
    let (method, ok, raw_detail) = if use_opt {
        let escaped = normalized.replace('\'', "''");
        let ps_cmd = format!("Optimize-VHD -Path '{escaped}' -Mode Full");
        let mut cmd = wfs::silent_command("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &ps_cmd]);
        match cmd.output() {
            Ok(out) => {
                let detail = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout).trim(),
                    String::from_utf8_lossy(&out.stderr).trim()
                )
                .trim()
                .to_string();
                ("optimize-vhd".to_string(), out.status.success(), detail)
            }
            Err(e) => ("optimize-vhd".to_string(), false, e.to_string()),
        }
    } else {
        let script_path = journal::state_dir().join(format!(
            "vhdx_compact_{}.txt",
            std::process::id()
        ));
        let script_body = format!(
            "select vdisk file=\"{normalized}\"\r\n\
             attach vdisk readonly\r\n\
             compact vdisk\r\n\
             detach vdisk\r\n"
        );
        if let Err(e) = std::fs::write(&script_path, script_body) {
            return VhdxCompactResult {
                ok: false,
                method: "diskpart".to_string(),
                before_bytes,
                after_bytes: before_bytes,
                freed_bytes: 0,
                message: "无法写入临时 diskpart 脚本".to_string(),
                detail: e.to_string(),
            };
        }
        let mut cmd = wfs::silent_command("diskpart.exe");
        cmd.args(["/s", &script_path.to_string_lossy()]);
        let res = match cmd.output() {
            Ok(out) => {
                let detail = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout).trim(),
                    String::from_utf8_lossy(&out.stderr).trim()
                )
                .trim()
                .to_string();
                ("diskpart".to_string(), out.status.success(), detail)
            }
            Err(e) => ("diskpart".to_string(), false, e.to_string()),
        };
        let _ = std::fs::remove_file(&script_path);
        res
    };

    let after_bytes = measure_physical_bytes(&normalized).unwrap_or(before_bytes);
    let freed_bytes = before_bytes.saturating_sub(after_bytes);

    let message = if ok {
        if freed_bytes > 0 {
            format!(
                "虚拟磁盘压缩完成，实际回收 {}",
                agentsweep_core::human(freed_bytes)
            )
        } else {
            "虚拟磁盘压缩完成（当前无更多可回收的稀疏空洞）".to_string()
        }
    } else {
        "压缩未能完成：请确认 Docker Desktop 已完全退出，并以管理员权限重试".to_string()
    };

    // 写入本地审计日志
    let _ = journal::append(&journal::Entry {
        ts: wfs::now(),
        action: "vhdx-compact".to_string(),
        item_id: format!("vhdx-compact:{normalized}"),
        label: format!(
            "虚拟磁盘压缩（{}）",
            Path::new(&normalized)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("ext4.vhdx")
        ),
        status: if ok { "done" } else { "failed" }.to_string(),
        paths: vec![normalized],
        argv: vec![method.clone()],
        freed: freed_bytes,
        restore: None,
        plan_digest: "guided-compact".to_string(),
        git_ref: String::new(),
        recycled: None,
        message: message.clone(),
    });

    VhdxCompactResult {
        ok,
        method,
        before_bytes,
        after_bytes,
        freed_bytes,
        message,
        detail: raw_detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_vhdx_path() {
        let res = run_vhdx_compact(r"C:\Windows\System32\cmd.exe");
        assert!(!res.ok);
        assert!(res.message.contains(".vhdx"));
    }

    #[test]
    fn decodes_utf16le_wsl_list() {
        let raw: Vec<u8> = "Ubuntu-24.04\r\ndocker-desktop\r\n"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let decoded = decode_wsl_output(&raw);
        assert!(decoded.contains("Ubuntu-24.04"));
        assert!(decoded.contains("docker-desktop"));
    }
}
