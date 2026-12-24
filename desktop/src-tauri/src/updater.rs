//! Dustpan 轻量在线更新器（方案 B：免私钥 + 安装版/便携版全支持 + SHA-256 强制校验 + 国内镜像回退）。
//!
//! ## 安全与克制原则
//!
//! 1. **永不自动静默下载或打断用户**：仅在用户明确点击「立即下载并更新」时才拉取二进制。
//! 2. **强制 SHA-256 完整性校验**：下载的 `setup.exe` 或 `portable.zip` 必须与 Release 中的
//!    `SHA256SUMS.txt` 逐字节匹配；不匹配立即删除临时文件并中止，绝不执行未校验文件。
//! 3. **零黑框与双形态支持**：自动识别 NSIS 安装版（静默覆盖升级）与绿色便携版（解压自替换后重启），
//!    所有辅助进程统一 `CREATE_NO_WINDOW`。

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const GITHUB_LATEST_API: &str =
    "https://api.github.com/repos/SparkforDream/dustpan/releases/latest";
pub const GITHUB_RELEASES_PAGE: &str =
    "https://github.com/SparkforDream/dustpan/releases/latest";
pub const LANZOU_MIRROR_URL: &str = "https://wwblz.lanzouu.com/b01i62h0hi";
pub const LANZOU_PASSCODE: &str = "11";
const MIRROR_PREFIXES: &[&str] = &["https://gh-proxy.com/"];

/// 当前运行形态：NSIS 安装版或绿色便携版。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstallMode {
    Installer,
    Portable,
}

impl InstallMode {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Installer => "installer",
            Self::Portable => "portable",
        }
    }
}

/// 检查更新返回给前端的完整元数据。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckDto {
    pub has_update: bool,
    pub current_version: String,
    pub latest_version: String,
    pub release_url: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub install_mode: String,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub download_url: Option<String>,
    pub checksums_url: Option<String>,
    pub lanzou_url: String,
    pub lanzou_code: String,
    pub source: String,
}

/// 下载与安装阶段的实时进度事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateProgressEvent {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub pct: f32,
    pub message: String,
}

/// 应用更新返回给前端的结果摘要。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateApplyDto {
    pub ok: bool,
    pub install_mode: String,
    pub verified_sha256: String,
    pub downloaded_path: String,
    pub will_restart: bool,
    pub message: String,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

/// 自动识别当前进程属于 NSIS 安装版还是绿色便携版。
#[must_use]
pub fn detect_install_mode() -> InstallMode {
    let Ok(exe) = std::env::current_exe() else {
        return InstallMode::Portable;
    };
    let Some(dir) = exe.parent() else {
        return InstallMode::Portable;
    };
    detect_install_mode_in_dir(dir)
}

fn detect_install_mode_in_dir(dir: &Path) -> InstallMode {
    // NSIS 安装向导会在应用根目录写入 uninstall.exe
    if dir.join("uninstall.exe").is_file() || dir.join("Uninstall.exe").is_file() {
        return InstallMode::Installer;
    }
    let lower = dir.to_string_lossy().to_ascii_lowercase();
    if lower.contains(r"\appdata\local\dustpan")
        || lower.contains(r"\program files\dustpan")
        || lower.contains(r"\program files (x86)\dustpan")
    {
        return InstallMode::Installer;
    }
    InstallMode::Portable
}

/// 语义化版本号比对（忽略前导 `v` 与预发布后缀）。
#[must_use]
pub fn compare_semver(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| -> [u64; 3] {
        let core = s
            .trim()
            .trim_start_matches(['v', 'V'])
            .split(['-', '+'])
            .next()
            .unwrap_or("");
        let mut out = [0u64; 3];
        for (i, part) in core.split('.').take(3).enumerate() {
            out[i] = part.parse::<u64>().unwrap_or(0);
        }
        out
    };
    parse(a).cmp(&parse(b))
}

/// 解析 `SHA256SUMS.txt`（兼容 UTF-8 BOM、多空格/双空格、大小写无关文件名）。
#[must_use]
pub fn parse_sha256sums(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let clean = content.trim_start_matches('\u{feff}');
    for raw in clean.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(file) = parts.next() else {
            continue;
        };
        let norm_hash = hash.trim().to_ascii_lowercase();
        let is_hex64 = norm_hash.len() == 64 && norm_hash.bytes().all(|b| b.is_ascii_hexdigit());
        if !is_hex64 {
            continue;
        }
        let clean_name = file.trim_start_matches('*').to_ascii_lowercase();
        map.insert(clean_name, norm_hash);
    }
    map
}

/// 流式计算本地文件的真实 SHA-256（小写十六进制）。
pub fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("无法打开下载文件校验哈希：{e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取下载文件失败：{e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn select_matching_asset(assets: &[GithubAsset], mode: InstallMode) -> Option<&GithubAsset> {
    match mode {
        InstallMode::Installer => assets.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.ends_with("-setup.exe") || (n.contains("setup") && n.ends_with(".exe"))
        }),
        InstallMode::Portable => assets.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.contains("portable") && n.ends_with(".zip")
        }),
    }
    // 兜底：若目标形态缺包则尝试另一种
    .or_else(|| {
        assets.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.ends_with("-setup.exe") || (n.contains("portable") && n.ends_with(".zip"))
        })
    })
}

fn build_http_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(format!("Dustpan/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))
}

fn candidate_urls(raw_url: &str, prefer_mirror: bool) -> Vec<(String, &'static str)> {
    let mut list: Vec<(String, &'static str)> = Vec::new();
    let is_github = raw_url.starts_with("https://github.com/")
        || raw_url.starts_with("https://objects.githubusercontent.com/");
    if prefer_mirror && is_github {
        for prefix in MIRROR_PREFIXES {
            list.push((format!("{prefix}{raw_url}"), "mirror"));
        }
        list.push((raw_url.to_string(), "github"));
    } else {
        list.push((raw_url.to_string(), "github"));
        if is_github {
            for prefix in MIRROR_PREFIXES {
                list.push((format!("{prefix}{raw_url}"), "mirror"));
            }
        }
    }
    list
}

/// 查询 GitHub Releases 最新版本并返回完整更新元数据。
pub async fn check_latest_update(current_version: &str) -> Result<UpdateCheckDto, String> {
    let client = build_http_client(15)?;
    let resp = client
        .get(GITHUB_LATEST_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("连接 GitHub 检查更新失败（可使用蓝奏云分流手动检查）：{e}"))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub Releases API 返回异常状态：HTTP {}", resp.status()));
    }

    let rel: GithubRelease = resp
        .json()
        .await
        .map_err(|e| format!("解析 Release 元数据失败：{e}"))?;

    let latest_version = rel.tag_name.trim_start_matches(['v', 'V']).to_string();
    let has_update = compare_semver(&latest_version, current_version).is_gt();
    let mode = detect_install_mode();
    let matched = select_matching_asset(&rel.assets, mode);
    let checksums = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"));

    Ok(UpdateCheckDto {
        has_update,
        current_version: current_version.to_string(),
        latest_version,
        release_url: if rel.html_url.is_empty() {
            GITHUB_RELEASES_PAGE.to_string()
        } else {
            rel.html_url
        },
        release_notes: rel.body.unwrap_or_default().trim().to_string(),
        published_at: rel.published_at,
        install_mode: mode.as_str().to_string(),
        asset_name: matched.map(|a| a.name.clone()),
        asset_size: matched.map(|a| a.size),
        download_url: matched.map(|a| a.browser_download_url.clone()),
        checksums_url: checksums.map(|a| a.browser_download_url.clone()),
        lanzou_url: LANZOU_MIRROR_URL.to_string(),
        lanzou_code: LANZOU_PASSCODE.to_string(),
        source: "github".to_string(),
    })
}

fn validate_download_url(url: &str) -> Result<(), String> {
    if url.starts_with("https://") || url.starts_with("http://127.0.0.1:") {
        Ok(())
    } else {
        Err("安全拦截：仅允许通过 HTTPS 下载更新包".to_string())
    }
}

/// 下载 `SHA256SUMS.txt` 与目标更新包，并强制做本地 SHA-256 校验（不通过立即删除文件）。
pub async fn download_and_verify_package<F>(
    version: &str,
    asset_name: &str,
    download_url: &str,
    checksums_url: &str,
    prefer_mirror: bool,
    work_dir: &Path,
    mut on_progress: F,
) -> Result<(PathBuf, String), String>
where
    F: FnMut(UpdateProgressEvent),
{
    validate_download_url(download_url)?;
    validate_download_url(checksums_url)?;

    let safe_name = Path::new(asset_name)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && !s.contains(".."))
        .ok_or_else(|| "更新包文件名无效".to_string())?;

    let client = build_http_client(300)?;

    // 1. 下载 SHA256SUMS.txt
    on_progress(UpdateProgressEvent {
        stage: "checksums".to_string(),
        downloaded_bytes: 0,
        total_bytes: 0,
        pct: 2.0,
        message: "正在获取 SHA256SUMS.txt 校验清单…".to_string(),
    });

    let mut sums_text: Option<String> = None;
    let mut last_err = String::new();
    for (url, src) in candidate_urls(checksums_url, prefer_mirror) {
        match client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => match resp.text().await {
                Ok(txt) if !txt.trim().is_empty() => {
                    sums_text = Some(txt);
                    break;
                }
                Ok(_) => last_err = format!("校验清单为空 ({src})"),
                Err(e) => last_err = format!("读取校验清单失败 ({src})：{e}"),
            },
            Ok(resp) => last_err = format!("获取校验清单失败 ({src})：HTTP {}", resp.status()),
            Err(e) => last_err = format!("连接失败 ({src})：{e}"),
        }
    }
    let sums_text = sums_text
        .ok_or_else(|| format!("无法获取 SHA256SUMS.txt，为保证安全已中止更新：{last_err}"))?;

    let sums = parse_sha256sums(&sums_text);
    let expected_hash = sums
        .get(&safe_name.to_ascii_lowercase())
        .cloned()
        .ok_or_else(|| format!("SHA256SUMS.txt 中未包含 `{safe_name}` 的校验值，已拒绝下载"))?;

    // 2. 流式下载更新包并广播实时进度
    let safe_ver: String = version
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect();
    let target_dir = work_dir.join(format!("v{safe_ver}"));
    std::fs::create_dir_all(&target_dir).map_err(|e| format!("创建临时更新目录失败：{e}"))?;
    let dest_path = target_dir.join(safe_name);

    let mut downloaded_ok = false;
    let mut dl_err = String::new();
    for (url, src) in candidate_urls(download_url, prefer_mirror) {
        let resp = match client.get(&url).send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                dl_err = format!("下载通道 {src} 返回 HTTP {}", r.status());
                continue;
            }
            Err(e) => {
                dl_err = format!("下载通道 {src} 连接失败：{e}");
                continue;
            }
        };

        let total = resp.content_length().unwrap_or(0);
        let mut resp = resp;
        let mut out = std::fs::File::create(&dest_path)
            .map_err(|e| format!("创建本地临时文件失败：{e}"))?;
        let mut downloaded: u64 = 0;
        let mut last_emit: u64 = 0;
        let mut chunk_failed = false;

        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if let Err(e) = out.write_all(&chunk) {
                        dl_err = format!("写入更新包失败：{e}");
                        chunk_failed = true;
                        break;
                    }
                    downloaded = downloaded.saturating_add(chunk.len() as u64);
                    if downloaded.saturating_sub(last_emit) >= 64 * 1024 || downloaded == total {
                        last_emit = downloaded;
                        let pct = if total > 0 {
                            (5.0 + (downloaded as f32 / total as f32) * 85.0).min(90.0)
                        } else {
                            45.0
                        };
                        on_progress(UpdateProgressEvent {
                            stage: "downloading".to_string(),
                            downloaded_bytes: downloaded,
                            total_bytes: total,
                            pct,
                            message: format!(
                                "正在从 {} 下载更新包…",
                                if src == "mirror" { "国内加速源" } else { "GitHub" }
                            ),
                        });
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    dl_err = format!("下载流中断 ({src})：{e}");
                    chunk_failed = true;
                    break;
                }
            }
        }
        let _ = out.flush();
        drop(out);

        if !chunk_failed && downloaded > 0 {
            downloaded_ok = true;
            break;
        }
        let _ = std::fs::remove_file(&dest_path);
    }

    if !downloaded_ok {
        return Err(format!("下载更新包失败（可改用蓝奏云手动下载）：{dl_err}"));
    }

    // 3. 本地 SHA-256 严格核验
    on_progress(UpdateProgressEvent {
        stage: "verifying".to_string(),
        downloaded_bytes: 0,
        total_bytes: 0,
        pct: 93.0,
        message: "正在核验 SHA-256 完整性…".to_string(),
    });

    let actual_hash = compute_file_sha256(&dest_path)?;
    if actual_hash != expected_hash {
        let _ = std::fs::remove_file(&dest_path);
        return Err(format!(
            "SHA-256 校验不匹配（期望 {}…，实际 {}…），已自动删除异常文件并中止更新",
            &expected_hash[..12],
            &actual_hash[..12]
        ));
    }

    Ok((dest_path, actual_hash))
}

/// 调度静默安装或便携版自替换（Windows `CREATE_NO_WINDOW` 零黑框），返回后由上层退出当前进程。
pub fn launch_verified_update(
    downloaded_path: &Path,
    mode: InstallMode,
) -> Result<String, String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("无法获取当前程序路径：{e}"))?;
    let current_dir = current_exe
        .parent()
        .ok_or_else(|| "无法获取当前程序所在目录".to_string())?;
    let my_pid = std::process::id();
    let work_dir = downloaded_path
        .parent()
        .ok_or_else(|| "无法定位更新包临时目录".to_string())?;

    let lower_name = downloaded_path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    if lower_name.ends_with(".exe") || mode == InstallMode::Installer {
        let script_path = work_dir.join("apply-installer.ps1");
        let esc_setup = ps_escape(&downloaded_path.to_string_lossy());
        let esc_exe = ps_escape(&current_exe.to_string_lossy());
        let script = format!(
            "$ErrorActionPreference = 'SilentlyContinue'\n\
for ($i = 0; $i -lt 60; $i++) {{\n\
  if (-not (Get-Process -Id {my_pid} -ErrorAction SilentlyContinue)) {{ break }}\n\
  Start-Sleep -Milliseconds 300\n\
}}\n\
Start-Process -FilePath '{esc_setup}' -ArgumentList '/S' -Wait\n\
if (Test-Path -LiteralPath '{esc_exe}') {{\n\
  Start-Process -FilePath '{esc_exe}'\n\
}}\n"
        );
        std::fs::write(&script_path, script)
            .map_err(|e| format!("写入安装调度脚本失败：{e}"))?;

        agentsweep_fs::silent_command("powershell")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
                &script_path.to_string_lossy(),
            ])
            .spawn()
            .map_err(|e| format!("启动安装更新器失败：{e}"))?;

        Ok("已通过 SHA-256 校验，正在静默覆盖安装并自动重启…".to_string())
    } else if lower_name.ends_with(".zip") {
        // 先解压到临时目录并验证内含 dustpan.exe
        let extract_dir = work_dir.join("extracted");
        if extract_dir.exists() {
            let _ = std::fs::remove_dir_all(&extract_dir);
        }
        let esc_zip = ps_escape(&downloaded_path.to_string_lossy());
        let esc_extract = ps_escape(&extract_dir.to_string_lossy());
        let extract_cmd = format!(
            "Add-Type -AssemblyName System.IO.Compression.FileSystem; \
             [System.IO.Compression.ZipFile]::ExtractToDirectory('{esc_zip}', '{esc_extract}')"
        );
        let out = agentsweep_fs::silent_command("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &extract_cmd])
            .output()
            .map_err(|e| format!("解压便携更新包失败：{e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("解压便携更新包失败：{err}"));
        }
        if !extract_dir.join("dustpan.exe").is_file() {
            return Err("更新压缩包内缺少 dustpan.exe，已中止替换".to_string());
        }

        let script_path = work_dir.join("apply-portable.ps1");
        let esc_target_dir = ps_escape(&current_dir.to_string_lossy());
        let esc_exe = ps_escape(&current_exe.to_string_lossy());
        let script = format!(
            "$ErrorActionPreference = 'Stop'\n\
for ($i = 0; $i -lt 60; $i++) {{\n\
  if (-not (Get-Process -Id {my_pid} -ErrorAction SilentlyContinue)) {{ break }}\n\
  Start-Sleep -Milliseconds 300\n\
}}\n\
Copy-Item -Path '{esc_extract}\\*' -Destination '{esc_target_dir}' -Recurse -Force\n\
if (Test-Path -LiteralPath '{esc_exe}') {{\n\
  Start-Process -FilePath '{esc_exe}'\n\
}}\n"
        );
        std::fs::write(&script_path, script)
            .map_err(|e| format!("写入便携替换脚本失败：{e}"))?;

        agentsweep_fs::silent_command("powershell")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
                &script_path.to_string_lossy(),
            ])
            .spawn()
            .map_err(|e| format!("启动便携替换器失败：{e}"))?;

        Ok("已通过 SHA-256 校验并解压验证，正在替换便携版文件并自动重启…".to_string())
    } else {
        Err(format!("不支持的更新包格式：{lower_name}"))
    }
}

fn ps_escape(s: &str) -> String {
    s.replace('\'', "''")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::net::TcpListener;

    #[test]
    fn compare_semver_orders_versions_correctly() {
        assert!(compare_semver("1.0.1", "1.0.0").is_gt());
        assert!(compare_semver("v1.10.0", "1.2.0").is_gt());
        assert!(compare_semver("v1.0.0", "1.0.0").is_eq());
        assert!(compare_semver("0.9.9", "1.0.0").is_lt());
    }

    #[test]
    fn parse_sha256sums_handles_bom_and_case() {
        let raw = "\u{feff}8b7ccda350f5c7c0f39ba41f9a705764da77007c59e79385195bdd812e10c257  Dustpan_v1.0.1_x64-setup.exe\r\n\
                   585BC52C087C126EA0CFAEE529D76038594356A6114FE034A06445F3B9475DB4 *Dustpan_v1.0.1_windows_x64_portable.zip\n";
        let map = parse_sha256sums(raw);
        assert_eq!(
            map.get("dustpan_v1.0.1_x64-setup.exe").map(String::as_str),
            Some("8b7ccda350f5c7c0f39ba41f9a705764da77007c59e79385195bdd812e10c257")
        );
        assert_eq!(
            map.get("dustpan_v1.0.1_windows_x64_portable.zip")
                .map(String::as_str),
            Some("585bc52c087c126ea0cfaee529d76038594356a6114fe034a06445f3b9475db4")
        );
    }

    #[test]
    fn select_asset_matches_install_mode() {
        let assets = vec![
            GithubAsset {
                name: "Dustpan_v1.0.1_x64-setup.exe".into(),
                browser_download_url: "https://example.com/setup.exe".into(),
                size: 2_000_000,
            },
            GithubAsset {
                name: "Dustpan_v1.0.1_windows_x64_portable.zip".into(),
                browser_download_url: "https://example.com/portable.zip".into(),
                size: 5_000_000,
            },
        ];
        assert_eq!(
            select_matching_asset(&assets, InstallMode::Installer)
                .unwrap()
                .name,
            "Dustpan_v1.0.1_x64-setup.exe"
        );
        assert_eq!(
            select_matching_asset(&assets, InstallMode::Portable)
                .unwrap()
                .name,
            "Dustpan_v1.0.1_windows_x64_portable.zip"
        );
    }

    #[test]
    fn download_and_verify_passes_valid_and_blocks_tampered_payload() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
        let payload = b"DUSTPAN-MOCK-UPDATE-BINARY-PAYLOAD-1234567890".to_vec();
        let mut hasher = Sha256::new();
        hasher.update(&payload);
        let valid_hash: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        let bad_hash = "0".repeat(64);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let payload_clone = payload.clone();
        let valid_sums = format!("{valid_hash}  Dustpan_v1.0.1_portable.zip\n");
        let bad_sums = format!("{bad_hash}  Dustpan_v1.0.1_portable.zip\n");

        let server = std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                let _ = reader.read_line(&mut req_line);
                let body: Vec<u8> = if req_line.contains("/good-sums") {
                    valid_sums.as_bytes().to_vec()
                } else if req_line.contains("/bad-sums") {
                    bad_sums.as_bytes().to_vec()
                } else {
                    payload_clone.clone()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&body);
            }
        });

        let work = std::env::temp_dir().join(format!("dustpan-upd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);

        // 1. 合法包通过校验并产出进度事件
        let mut events = Vec::new();
        let (path, hash) = download_and_verify_package(
            "1.0.1",
            "Dustpan_v1.0.1_portable.zip",
            &format!("http://{addr}/pkg"),
            &format!("http://{addr}/good-sums"),
            false,
            &work,
            |ev| events.push(ev),
        )
        .await
        .expect("合法更新包应通过 SHA-256 校验");
        assert_eq!(hash, valid_hash);
        assert!(path.is_file());
        assert!(events.iter().any(|e| e.stage == "downloading"));
        assert!(events.iter().any(|e| e.stage == "verifying"));

        // 2. 哈希不匹配的篡改包必须被拦截并删除临时文件
        let err = download_and_verify_package(
            "1.0.2",
            "Dustpan_v1.0.1_portable.zip",
            &format!("http://{addr}/pkg"),
            &format!("http://{addr}/bad-sums"),
            false,
            &work,
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(err.contains("SHA-256 校验不匹配"), "意外错误：{err}");
        assert!(
            !work.join("v1.0.2/Dustpan_v1.0.1_portable.zip").exists(),
            "校验失败的异常更新包必须被自动删除"
        );

        let _ = server.join();
        let _ = std::fs::remove_dir_all(&work);
        });
    }
}
