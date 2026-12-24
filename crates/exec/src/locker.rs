//! Win32 占锁进程精准定位（Restart Manager `RmGetList` + NT 内核 `FileProcessIdsUsingFileInformation` 双引擎）。
//!
//! 当清理动作因文件被占用失败时，零子进程先调用 Windows 原生 `rstrtmgr.dll`
//! (`RmStartSession` / `RmRegisterResources` / `RmGetList`) 获取应用友好名称与服务名；
//! 若受限会话、64 会话上限或注册表权限导致 Restart Manager 不可用，则无缝降级到
//! `ntdll.dll` 的 `NtQueryInformationFile(FileProcessIdsUsingFileInformation)` 直接从
//! 文件系统内核驱动查出所有持锁 PID 与进程名，输出可执行的排障指引。

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// 持有目标文件句柄的一个进程。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockingProcess {
    pub pid: u32,
    pub name: String,
    pub app_type: String,
    #[serde(default)]
    pub service_name: Option<String>,
    /// 实际触发命中的样本文件路径。
    pub sample_path: String,
}

/// 生成面向用户的可读排障指引。
#[must_use]
pub fn format_lock_advice(procs: &[LockingProcess]) -> String {
    if procs.is_empty() {
        return String::new();
    }
    let summary: Vec<String> = procs
        .iter()
        .take(5)
        .map(|p| match &p.service_name {
            Some(svc) if !svc.is_empty() => format!("{} (PID {}, 服务 {svc})", p.name, p.pid),
            _ => format!("{} (PID {})", p.name, p.pid),
        })
        .collect();
    let more = if procs.len() > 5 {
        format!(" 等 {} 个进程", procs.len())
    } else {
        String::new()
    };
    format!(
        "检测到占锁进程：{}{more}。请先关闭对应终端/编辑器或停止相关服务后重试。",
        summary.join("、")
    )
}

/// 探测占用指定文件或目录的进程列表（零子进程，原生 Win32 双引擎）。
///
/// - 若目标为单个文件，直接查询该文件；
/// - 若目标为目录，广度优先抽样目录内最多 24 个无法独占打开的文件批量探测；
/// - 严格跳过云占位符与 reparse point，绝不触发 OneDrive / iCloud 下载。
#[must_use]
pub fn find_locking_processes(path: &str) -> Vec<LockingProcess> {
    #[cfg(windows)]
    {
        let targets = collect_probe_files(path, 24);
        if targets.is_empty() {
            return Vec::new();
        }
        let rm_procs = query_restart_manager(&targets);
        if !rm_procs.is_empty() {
            return rm_procs;
        }
        query_nt_file_lockers(&targets)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Vec::new()
    }
}

#[cfg(windows)]
fn collect_probe_files(path: &str, max_files: usize) -> Vec<String> {
    use std::collections::VecDeque;
    use std::path::PathBuf;

    let clean = agentsweep_fs::real_path(path);
    if agentsweep_fs::is_cloud_placeholder(&clean) {
        return Vec::new();
    }
    if agentsweep_fs::is_file(&clean) {
        return vec![clean];
    }
    if !agentsweep_fs::is_dir(&clean) {
        return Vec::new();
    }

    let mut locked_samples: Vec<String> = Vec::new();
    let mut fallback_samples: Vec<String> = Vec::new();
    let mut queue: VecDeque<PathBuf> = VecDeque::new();
    queue.push_back(PathBuf::from(agentsweep_fs::long_path(&clean)));

    let mut visited_entries = 0usize;
    const MAX_SCAN_ENTRIES: usize = 3_000;

    while let Some(dir) = queue.pop_front() {
        if locked_samples.len() >= max_files || visited_entries >= MAX_SCAN_ENTRIES {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            visited_entries += 1;
            if visited_entries > MAX_SCAN_ENTRIES || locked_samples.len() >= max_files {
                break;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            use std::os::windows::fs::MetadataExt;
            let attrs = meta.file_attributes();
            // 跳过重解析点与云占位文件，防循环与防云端回拉
            if (attrs & 0x0000_0400) != 0 || agentsweep_fs::is_cloud_placeholder_attrs(attrs) {
                continue;
            }
            let p = entry.path();
            if ft.is_dir() {
                queue.push_back(p);
            } else if ft.is_file() {
                let shown = agentsweep_fs::short_path(&p.to_string_lossy());
                if !agentsweep_fs::is_exclusively_openable(&shown) {
                    locked_samples.push(shown);
                } else if fallback_samples.len() < 8 {
                    fallback_samples.push(shown);
                }
            }
        }
    }

    if !locked_samples.is_empty() {
        locked_samples
    } else {
        fallback_samples
    }
}

#[cfg(windows)]
fn query_restart_manager(files: &[String]) -> Vec<LockingProcess> {
    use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows::Win32::System::RestartManager::{
        CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmConsole, RmCritical, RmEndSession, RmExplorer,
        RmGetList, RmMainWindow, RmOtherWindow, RmRegisterResources, RmService, RmStartSession,
    };
    use windows_core::{PCWSTR, PWSTR};

    if files.is_empty() {
        return Vec::new();
    }

    let mut session_handle: u32 = 0;
    let mut session_key = [0u16; (CCH_RM_SESSION_KEY as usize) + 1];

    // SAFETY: session_handle 与 session_key 均为有效可写缓冲区；RmStartSession 成功后必然配对 RmEndSession。
    let start_err = unsafe {
        RmStartSession(
            &mut session_handle,
            Some(0),
            PWSTR::from_raw(session_key.as_mut_ptr()),
        )
    };
    if start_err != ERROR_SUCCESS {
        return Vec::new();
    }

    struct SessionGuard(u32);
    impl Drop for SessionGuard {
        fn drop(&mut self) {
            // SAFETY: self.0 由 RmStartSession 成功返回。
            unsafe {
                let _ = RmEndSession(self.0);
            }
        }
    }
    let _guard = SessionGuard(session_handle);

    let wide_storage: Vec<Vec<u16>> = files
        .iter()
        .map(|f| {
            let norm = agentsweep_fs::real_path(f);
            norm.encode_utf16().chain(std::iter::once(0)).collect()
        })
        .collect();
    let ptrs: Vec<PCWSTR> = wide_storage
        .iter()
        .map(|w| PCWSTR::from_raw(w.as_ptr()))
        .collect();

    // SAFETY: ptrs 指向 wide_storage 内以 NUL 结尾的 UTF-16 字符串，在调用期间保持存活。
    let reg_err = unsafe { RmRegisterResources(session_handle, Some(&ptrs), None, None) };
    if reg_err != ERROR_SUCCESS {
        return Vec::new();
    }

    let mut proc_info_needed: u32 = 0;
    let mut proc_info_count: u32 = 0;
    let mut reboot_reasons: u32 = 0;

    // 第一次调用获取所需槽位数量
    // SAFETY: 传 None 查询所需数量是 Win32 RmGetList 标准用法。
    let first_err = unsafe {
        RmGetList(
            session_handle,
            &mut proc_info_needed,
            &mut proc_info_count,
            None,
            &mut reboot_reasons,
        )
    };
    if first_err == ERROR_SUCCESS && proc_info_needed == 0 {
        return Vec::new();
    }
    if first_err != ERROR_MORE_DATA && first_err != ERROR_SUCCESS {
        return Vec::new();
    }

    let capacity = (proc_info_needed as usize).clamp(1, 256);
    let mut infos: Vec<RM_PROCESS_INFO> = vec![RM_PROCESS_INFO::default(); capacity];
    proc_info_count = capacity as u32;

    // SAFETY: infos 长度至少为 proc_info_count，且每个元素已零初始化。
    let second_err = unsafe {
        RmGetList(
            session_handle,
            &mut proc_info_needed,
            &mut proc_info_count,
            Some(infos.as_mut_ptr()),
            &mut reboot_reasons,
        )
    };
    if second_err != ERROR_SUCCESS && second_err != ERROR_MORE_DATA {
        return Vec::new();
    }

    let actual_len = (proc_info_count as usize).min(infos.len());
    let sample_path = files[0].clone();
    let mut seen_pids: HashSet<u32> = HashSet::new();
    let mut out: Vec<LockingProcess> = Vec::new();

    for info in &infos[..actual_len] {
        let pid = info.Process.dwProcessId;
        if pid == 0 || !seen_pids.insert(pid) {
            continue;
        }
        let app_name = utf16_slice_to_string(&info.strAppName);
        let service = utf16_slice_to_string(&info.strServiceShortName);
        let app_type = if info.ApplicationType == RmMainWindow {
            "desktop-app"
        } else if info.ApplicationType == RmOtherWindow {
            "window-app"
        } else if info.ApplicationType == RmService {
            "windows-service"
        } else if info.ApplicationType == RmExplorer {
            "explorer"
        } else if info.ApplicationType == RmConsole {
            "console"
        } else if info.ApplicationType == RmCritical {
            "system-critical"
        } else {
            "unknown"
        };
        let display_name = if !app_name.is_empty() {
            app_name
        } else if !service.is_empty() {
            service.clone()
        } else {
            format!("PID-{pid}")
        };
        out.push(LockingProcess {
            pid,
            name: display_name,
            app_type: app_type.to_string(),
            service_name: (!service.is_empty()).then_some(service),
            sample_path: sample_path.clone(),
        });
    }

    out.sort_by_key(|p| p.pid);
    out
}

/// NT 内核兜底引擎：`NtQueryInformationFile(FileProcessIdsUsingFileInformation = 47)`。
///
/// 以 `FILE_READ_ATTRIBUTES` 零锁权限打开目标文件，即使对方以 `FILE_SHARE_NONE` 独占锁定
/// 也能成功向 NTFS 驱动查出所有持有该文件句柄的进程 PID，零子进程、零注册表写入。
#[cfg(windows)]
fn query_nt_file_lockers(files: &[String]) -> Vec<LockingProcess> {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_core::PCWSTR;

    #[repr(C)]
    struct IoStatusBlock {
        status: i32,
        _pad: u32,
        information: usize,
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationFile(
            file_handle: *mut c_void,
            io_status_block: *mut IoStatusBlock,
            file_information: *mut c_void,
            length: u32,
            file_information_class: u32,
        ) -> i32;
    }

    const FILE_PROCESS_IDS_USING_FILE_INFORMATION: u32 = 47;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = -1_073_741_820; // 0xC0000004

    let my_pid = std::process::id();
    let mut seen_pids: HashSet<u32> = HashSet::new();
    let mut out: Vec<LockingProcess> = Vec::new();

    for path in files {
        let lp = agentsweep_fs::long_path(path);
        let wide: Vec<u16> = lp.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: wide 以 NUL 结尾，FILE_READ_ATTRIBUTES 不请求读写数据权限。
        let Ok(handle) = (unsafe {
            CreateFileW(
                PCWSTR::from_raw(wide.as_ptr()),
                FILE_READ_ATTRIBUTES.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }) else {
            continue;
        };

        struct HandleGuard(HANDLE);
        impl Drop for HandleGuard {
            fn drop(&mut self) {
                // SAFETY: self.0 由 CreateFileW 成功返回。
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
        let _guard = HandleGuard(handle);

        let mut buf_size: usize = 4096;
        let mut buf: Vec<usize> = vec![0usize; buf_size / std::mem::size_of::<usize>()];
        let mut status: i32;
        loop {
            let mut iosb = IoStatusBlock {
                status: 0,
                _pad: 0,
                information: 0,
            };
            // SAFETY: buf 具备 usize 对齐与 buf_size 字节容量，handle 有效。
            status = unsafe {
                NtQueryInformationFile(
                    handle.0,
                    &mut iosb,
                    buf.as_mut_ptr().cast::<c_void>(),
                    (buf.len() * std::mem::size_of::<usize>()) as u32,
                    FILE_PROCESS_IDS_USING_FILE_INFORMATION,
                )
            };
            if status == STATUS_INFO_LENGTH_MISMATCH && buf_size < 1024 * 1024 {
                buf_size *= 2;
                buf.resize(buf_size / std::mem::size_of::<usize>(), 0);
                continue;
            }
            break;
        }

        if status < 0 || buf.is_empty() {
            continue;
        }

        // 结构体头 4 字节为 ULONG NumberOfProcessIdsInList（64 位下填充至 8 字节），紧随其后为 ULONG_PTR ProcessIdList[]
        let count = (buf[0] & 0xFFFF_FFFF) as usize;
        let available = buf.len().saturating_sub(1);
        for &raw_pid in buf[1..].iter().take(count.min(available)) {
            let pid = raw_pid as u32;
            if pid == 0 || pid == my_pid || !seen_pids.insert(pid) {
                continue;
            }
            let name = query_process_image_name(pid).unwrap_or_else(|| format!("PID-{pid}"));
            out.push(LockingProcess {
                pid,
                name,
                app_type: "process".to_string(),
                service_name: None,
                sample_path: path.clone(),
            });
        }
    }

    out.sort_by_key(|p| p.pid);
    out
}

#[cfg(windows)]
fn query_process_image_name(pid: u32) -> Option<String> {
    use std::path::Path;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows_core::PWSTR;

    // SAFETY: OpenProcess 仅请求最小只读查询权限，成功后立即配对 CloseHandle。
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR::from_raw(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok();
    unsafe {
        let _ = CloseHandle(handle);
    }
    if !ok || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&full)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .or(Some(full))
}

#[cfg(windows)]
fn utf16_slice_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch")
            .join(format!("locker-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn lock_detector_identifies_external_process_holding_exclusive_lock() {
        use std::io::BufRead;
        use std::process::Stdio;

        let dir = scratch("child-lock");
        let file_path = dir.join("locked.bin");
        std::fs::write(&file_path, b"locked-by-child").unwrap();
        let norm_path = agentsweep_fs::real_path(&file_path.to_string_lossy());
        let escaped = norm_path.replace('\'', "''");

        let ps = format!(
            "$fs = [System.IO.File]::Open('{escaped}', [System.IO.FileMode]::Open, [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None);\
             [Console]::WriteLine('LOCKED');\
             [Console]::Out.Flush();\
             [void][Console]::In.ReadLine();\
             $fs.Dispose()"
        );
        let mut child = agentsweep_fs::silent_command("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        let child_pid = child.id();
        let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut ready = String::new();
        let _ = stdout.read_line(&mut ready);
        assert!(ready.contains("LOCKED"), "子进程未成功持锁：{ready:?}");

        let procs = find_locking_processes(&norm_path);
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(b"done\n");
        }
        let _ = child.wait();
        std::fs::remove_dir_all(&dir).ok();

        assert!(
            procs.iter().any(|p| p.pid == child_pid),
            "占锁探测应当精准定位到跨进程持锁 PID {child_pid}，实际返回：{procs:?}"
        );
        let found = procs.iter().find(|p| p.pid == child_pid).unwrap();
        assert!(
            found.name.to_ascii_lowercase().contains("powershell"),
            "应解析出进程可执行名，实际={:?}",
            found
        );
        let advice = format_lock_advice(&procs);
        assert!(advice.contains(&child_pid.to_string()));
    }

    #[test]
    fn unlocked_missing_path_returns_empty() {
        let procs = find_locking_processes(r"D:\definitely\missing\dustpan-lock-test.tmp");
        assert!(procs.is_empty());
        assert!(format_lock_advice(&procs).is_empty());
    }
}
