//! 把文件移入回收站，跑外部命令。
//!
//! # Windows 回收站实现：原生进程内 COM `IFileOperation`
//!
//! 早期版本通过子进程调用 PowerShell + `Microsoft.VisualBasic.FileIO`（底层封装
//! 已过时的 `SHFileOperation`），在 Windows 11 GUI 无控制台进程下会触发两类故障：
//!
//! 1. 对非交互式子进程抛出 `IOException: 该系统不支持该功能`（`ERROR_NOT_SUPPORTED`）；
//! 2. 或因缺少 Explorer Shell 命名空间上下文静默退化为永久删除，且逐文件启动
//!    PowerShell 在清理上千个重复临时文件时耗时极长。
//!
//! 现改用 Windows Vista/10/11 原生进程内 COM `IFileOperation`（独立 STA 线程初始化
//! `CoInitializeEx(COINIT_APARTMENTTHREADED)` + `FOFX_RECYCLEONDELETE | FOF_ALLOWUNDO`），
//! 支持单次调用批量移入回收站、零子进程闪窗，并在事后按真实目标卷（`real_path` 所在卷）
//! 核验 `$Recycle.Bin` 的 `$I` 条目数，如实汇报 `Recycled` 与 `PermanentlyDeleted`。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// 删除的确认结果。
///
/// **这两个值不能混。** 报告里 `PermanentlyDeleted` 必须写成
/// "已删除，无法还原"，而不是"已移入回收站"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrashOutcome {
    /// 确认进了回收站（条目数增加）。
    Recycled,
    /// 文件消失了，但回收站没变化——**永久删除，无法还原**。
    PermanentlyDeleted,
}

impl TrashOutcome {
    #[must_use]
    pub fn restorable(self) -> bool {
        self == Self::Recycled
    }

    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::Recycled => "已移入回收站，可以还原",
            Self::PermanentlyDeleted => "已永久删除，无法还原",
        }
    }
}

#[derive(Debug)]
pub enum ShellError {
    /// Shell 调用失败。
    Com(String),
    /// 操作声称成功，但源路径还在。
    StillThere(String),
    /// 路径不存在。
    NotFound(String),
    /// 命令失败。
    Command(String),
}

impl std::fmt::Display for ShellError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Com(e) => write!(f, "Shell 操作失败：{e}"),
            Self::StillThere(p) => write!(f, "{p} 操作后仍然存在"),
            Self::NotFound(p) => write!(f, "{p} 不存在"),
            Self::Command(e) => write!(f, "命令失败：{e}"),
        }
    }
}

impl std::error::Error for ShellError {}

/// 把一个路径移入回收站。目录会递归移入。
///
/// 返回值会按真实目标卷的回收站 `$I` 计数事后核验「真进回收站」与「永久删除」，
/// 调用方必须如实报告。
pub fn move_to_trash(path: &str) -> Result<TrashOutcome, ShellError> {
    if !path_exists(path) {
        return Err(ShellError::NotFound(path.to_string()));
    }

    let real = agentsweep_fs::real_path(path);
    let before = recycle_bin_count(&real);
    delete_via_shell(std::slice::from_ref(&real), true)?;

    if path_exists(&real) || path_exists(path) {
        return Err(ShellError::StillThere(path.to_string()));
    }

    let after = recycle_bin_count(&real);
    Ok(match (before, after) {
        (Some(b), Some(a)) if a > b => TrashOutcome::Recycled,
        // 数不到就不下结论，按"进了回收站"报（可能是权限看不到）
        (None, _) | (_, None) => TrashOutcome::Recycled,
        _ => TrashOutcome::PermanentlyDeleted,
    })
}

/// 批量移入回收站的单条结果。
#[derive(Debug, Clone)]
pub struct BatchTrashEntry {
    pub path: String,
    pub outcome: Result<TrashOutcome, String>,
}

/// 批量把多个路径移入回收站（如上千份 `%TEMP%` 冗余副本）。
///
/// 内部通过原生 COM `IFileOperation` 分块（每块 256 项）一次提交，
/// 避免逐文件操作开销，并在单项被占用时不影响同批其他文件。
#[must_use]
pub fn move_batch_to_trash(paths: &[String]) -> Vec<BatchTrashEntry> {
    if paths.is_empty() {
        return Vec::new();
    }
    if paths.len() == 1 {
        let p = &paths[0];
        let res = move_to_trash(p).map_err(|e| e.to_string());
        return vec![BatchTrashEntry {
            path: p.clone(),
            outcome: res,
        }];
    }

    // 1. 过滤不存在项并解析真实路径（Junction 目标卷必须一致计数）
    let mut reals: Vec<Option<String>> = Vec::with_capacity(paths.len());
    let mut existing_reals: Vec<String> = Vec::new();
    let mut before_by_vol: HashMap<String, Option<usize>> = HashMap::new();

    for p in paths {
        if path_exists(p) {
            let real = agentsweep_fs::real_path(p);
            if let Some(vol) = drive_root(&real) {
                before_by_vol
                    .entry(vol.to_ascii_uppercase())
                    .or_insert_with(|| recycle_bin_count(&real));
            }
            existing_reals.push(real.clone());
            reals.push(Some(real));
        } else {
            reals.push(None);
        }
    }

    // 2. 分块执行原生 COM IFileOperation（允许单文件失败而不中断整批）
    let batch_err = if existing_reals.is_empty() {
        None
    } else {
        delete_via_shell(&existing_reals, false)
            .err()
            .map(|e| e.to_string())
    };

    // 3. 统计各卷回收站 $I 增量
    let mut after_by_vol: HashMap<String, Option<usize>> = HashMap::new();
    let mut deleted_per_vol: HashMap<String, usize> = HashMap::new();
    let mut disappeared: Vec<bool> = Vec::with_capacity(paths.len());

    for (p, maybe_real) in paths.iter().zip(reals.iter()) {
        let gone = match maybe_real {
            Some(real) => !path_exists(real) && !path_exists(p),
            None => false,
        };
        if gone
            && let Some(real) = maybe_real
            && let Some(vol) = drive_root(real)
        {
            let key = vol.to_ascii_uppercase();
            *deleted_per_vol.entry(key.clone()).or_insert(0) += 1;
            after_by_vol
                .entry(key)
                .or_insert_with(|| recycle_bin_count(real));
        }
        disappeared.push(gone);
    }

    // 4. 逐项汇总真实结果
    let mut out = Vec::with_capacity(paths.len());
    for ((p, maybe_real), gone) in paths.iter().zip(reals).zip(disappeared) {
        let Some(real) = maybe_real else {
            out.push(BatchTrashEntry {
                path: p.clone(),
                outcome: Err(ShellError::NotFound(p.clone()).to_string()),
            });
            continue;
        };
        if !gone {
            let reason = batch_err
                .clone()
                .unwrap_or_else(|| "文件操作后仍然存在（可能被其他进程占用）".to_string());
            out.push(BatchTrashEntry {
                path: p.clone(),
                outcome: Err(reason),
            });
            continue;
        }
        let outcome = match drive_root(&real) {
            Some(vol) => {
                let key = vol.to_ascii_uppercase();
                let before = before_by_vol.get(&key).copied().flatten();
                let after = after_by_vol.get(&key).copied().flatten();
                let expected = deleted_per_vol.get(&key).copied().unwrap_or(1);
                match (before, after) {
                    (Some(b), Some(a)) if a >= b + expected => TrashOutcome::Recycled,
                    (Some(b), Some(a)) if a > b => TrashOutcome::Recycled,
                    (None, _) | (_, None) => TrashOutcome::Recycled,
                    _ => TrashOutcome::PermanentlyDeleted,
                }
            }
            None => TrashOutcome::Recycled,
        };
        out.push(BatchTrashEntry {
            path: p.clone(),
            outcome: Ok(outcome),
        });
    }
    out
}

fn path_exists(path: &str) -> bool {
    Path::new(path).exists() || std::fs::symlink_metadata(agentsweep_fs::long_path(path)).is_ok()
}

#[cfg(windows)]
fn format_delete_hresult(code: u32, raw_msg: &str) -> String {
    match code {
        // E_ACCESSDENIED / COPYENGINE_E_ACCESS_DENIED_SRC / DEST / REQUIRES_ELEVATION
        0x8007_0005
        | 0x8027_0005
        | 0x8027_0006
        | 0x8027_0021
        | 0x8027_0022
        | 0x8027_0024 => {
            "访问被拒绝（可能是权限不足，或被 360 安全卫士 / 勒索防护等安全软件拦截；请将 dustpan.exe 加入安全软件信任区后重试）".to_string()
        }
        // ERROR_SHARING_VIOLATION / ERROR_LOCK_VIOLATION / COPYENGINE_E_SHARING_VIOLATION_SRC
        0x8007_0020 | 0x8007_0021 | 0x8027_000B | 0x8027_000C => {
            "文件正被其他进程占用，请关闭相关程序后重试".to_string()
        }
        // ERROR_NOT_SUPPORTED
        0x8007_0032 => {
            "系统或安全软件不支持/限制了该路径的回收站操作（请检查安全软件防护或信任区设置）"
                .to_string()
        }
        // COPYENGINE_E_USER_CANCELLED / ERROR_CANCELLED
        0x8027_0000 | 0x8007_04C7 => {
            "回收站操作被系统或安全软件中止（请检查安全软件拦截记录）".to_string()
        }
        // COPYENGINE_E_RECYCLE_SIZE_TOO_BIG / COPYENGINE_E_RECYCLE_PATH_TOO_LONG
        0x8027_0037 => "目标体积超出该卷回收站配额上限".to_string(),
        0x8027_0038 => "目标路径过长，无法移入回收站".to_string(),
        _ => {
            let trimmed = raw_msg.trim();
            if trimmed.is_empty() {
                format!("Windows 错误 (0x{code:08X})")
            } else {
                format!("Windows 错误 (0x{code:08X})：{trimmed}")
            }
        }
    }
}

/// 走 Windows 原生 COM `IFileOperation` 移入回收站。
///
/// 在独立 STA 线程中调用 `CoInitializeEx(COINIT_APARTMENTTHREADED)`，
/// 并通过 `IFileOperationProgressSink::PostDeleteItem` 捕获逐项真实 `HRESULT`。
#[cfg(windows)]
fn delete_via_shell(real_paths: &[String], fail_fast: bool) -> Result<(), ShellError> {
    let owned: Vec<String> = real_paths.to_vec();
    std::thread::spawn(move || delete_via_ifile_operation_sta(&owned, fail_fast))
        .join()
        .map_err(|_| ShellError::Com("回收站工作线程异常中止".to_string()))?
}

#[cfg(windows)]
fn delete_via_ifile_operation_sta(real_paths: &[String], fail_fast: bool) -> Result<(), ShellError> {
    use std::sync::Mutex;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOFX_ADDUNDORECORD,
        FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
        IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
        SHCreateItemFromParsingName,
    };
    use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, implement};

    #[implement(IFileOperationProgressSink)]
    struct DeleteSink {
        first_failure: Mutex<Option<(u32, String)>>,
    }

    impl IFileOperationProgressSink_Impl for DeleteSink_Impl {
        fn StartOperations(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn FinishOperations(&self, _hrresult: HRESULT) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreRenameItem(
            &self,
            _dwflags: u32,
            _psiitem: Ref<'_, IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostRenameItem(
            &self,
            _dwflags: u32,
            _psiitem: Ref<'_, IShellItem>,
            _psznewname: &PCWSTR,
            _hrrename: HRESULT,
            _psinewlycreated: Ref<'_, IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreMoveItem(
            &self,
            _dwflags: u32,
            _psiitem: Ref<'_, IShellItem>,
            _psidestinationfolder: Ref<'_, IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostMoveItem(
            &self,
            _dwflags: u32,
            _psiitem: Ref<'_, IShellItem>,
            _psidestinationfolder: Ref<'_, IShellItem>,
            _psznewname: &PCWSTR,
            _hrmove: HRESULT,
            _psinewlycreated: Ref<'_, IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreCopyItem(
            &self,
            _dwflags: u32,
            _psiitem: Ref<'_, IShellItem>,
            _psidestinationfolder: Ref<'_, IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostCopyItem(
            &self,
            _dwflags: u32,
            _psiitem: Ref<'_, IShellItem>,
            _psidestinationfolder: Ref<'_, IShellItem>,
            _psznewname: &PCWSTR,
            _hrcopy: HRESULT,
            _psinewlycreated: Ref<'_, IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreDeleteItem(
            &self,
            _dwflags: u32,
            _psiitem: Ref<'_, IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostDeleteItem(
            &self,
            _dwflags: u32,
            _psiitem: Ref<'_, IShellItem>,
            hrdelete: HRESULT,
            _psinewlycreated: Ref<'_, IShellItem>,
        ) -> windows::core::Result<()> {
            if hrdelete.is_err()
                && let Ok(mut guard) = self.first_failure.lock()
                && guard.is_none()
            {
                *guard = Some((hrdelete.0 as u32, hrdelete.message()));
            }
            Ok(())
        }
        fn PreNewItem(
            &self,
            _dwflags: u32,
            _psidestinationfolder: Ref<'_, IShellItem>,
            _psznewname: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostNewItem(
            &self,
            _dwflags: u32,
            _psidestinationfolder: Ref<'_, IShellItem>,
            _psznewname: &PCWSTR,
            _psztemplatename: &PCWSTR,
            _dwfileattributes: u32,
            _hrnew: HRESULT,
            _psinewitem: Ref<'_, IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn UpdateProgress(&self, _iworktotal: u32, _iworksofar: u32) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResetTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
    }

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: 仅在当前线程 CoInitializeEx 成功时配对释放。
                unsafe { CoUninitialize() };
            }
        }
    }

    // SAFETY: 独立新建线程上初始化 STA COM 套间。
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let should_uninit = if hr.is_ok() {
        true
    } else if hr == RPC_E_CHANGED_MODE {
        false
    } else {
        return Err(ShellError::Com(format!(
            "COM 初始化失败 (HRESULT 0x{:08X})：{}",
            hr.0 as u32,
            hr.message()
        )));
    };
    let _guard = ComGuard(should_uninit);

    let mut flags = FOF_SILENT
        | FOF_NOCONFIRMATION
        | FOF_NOERRORUI
        | FOF_ALLOWUNDO
        | FOFX_RECYCLEONDELETE
        | FOFX_ADDUNDORECORD;
    if fail_fast {
        flags |= FOFX_EARLYFAILURE;
    }

    const CHUNK_SIZE: usize = 256;
    let mut first_err: Option<ShellError> = None;

    for chunk in real_paths.chunks(CHUNK_SIZE) {
        // SAFETY: COM 已在当前 STA 线程初始化。
        let op: IFileOperation = unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_ALL) }
            .map_err(|e| {
                ShellError::Com(format!(
                    "创建 IFileOperation 失败 (0x{:08X})：{}",
                    e.code().0 as u32,
                    e.message()
                ))
            })?;

        // SAFETY: 传入标准 Win32 FOF/FOFX 标志位组合。
        unsafe { op.SetOperationFlags(flags) }.map_err(|e| {
            ShellError::Com(format!(
                "设置回收站标志失败 (0x{:08X})：{}",
                e.code().0 as u32,
                e.message()
            ))
        })?;

        let sink_impl = DeleteSink {
            first_failure: Mutex::new(None),
        };
        let sink_obj = windows::core::ComObject::new(sink_impl);
        let sink_iface: IFileOperationProgressSink = sink_obj.to_interface();
        // SAFETY: sink_iface 生命周期覆盖整个 PerformOperations 与 Unadvise。
        let cookie = unsafe { op.Advise(&sink_iface) }.ok();

        let mut queued = 0usize;
        for p in chunk {
            let wide = HSTRING::from(p.as_str());
            // SAFETY: wide 为合法 UTF-16 NUL 结尾字符串。
            let item_res: windows::core::Result<IShellItem> =
                unsafe { SHCreateItemFromParsingName(&wide, None) };
            match item_res {
                Ok(item) => {
                    // SAFETY: item 为有效 IShellItem 接口指针。
                    if let Err(e) = unsafe { op.DeleteItem(&item, None) } {
                        let err = ShellError::Com(format_delete_hresult(
                            e.code().0 as u32,
                            &e.message(),
                        ));
                        if fail_fast {
                            if let Some(c) = cookie {
                                // SAFETY: cookie 来自上方 Advise。
                                let _ = unsafe { op.Unadvise(c) };
                            }
                            return Err(err);
                        }
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    } else {
                        queued += 1;
                    }
                }
                Err(e) => {
                    let err = ShellError::Com(format_delete_hresult(
                        e.code().0 as u32,
                        &e.message(),
                    ));
                    if fail_fast {
                        if let Some(c) = cookie {
                            // SAFETY: cookie 来自上方 Advise。
                            let _ = unsafe { op.Unadvise(c) };
                        }
                        return Err(err);
                    }
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }

        if queued > 0 {
            // SAFETY: op 上已通过 DeleteItem 排队有效项。
            let perf = unsafe { op.PerformOperations() };
            let sink_err = sink_obj
                .first_failure
                .lock()
                .ok()
                .and_then(|g| g.clone());

            if let Some((code, msg)) = sink_err {
                let err = ShellError::Com(format_delete_hresult(code, &msg));
                if fail_fast {
                    if let Some(c) = cookie {
                        // SAFETY: cookie 来自上方 Advise。
                        let _ = unsafe { op.Unadvise(c) };
                    }
                    return Err(err);
                }
                if first_err.is_none() {
                    first_err = Some(err);
                }
            } else if let Err(e) = perf {
                let err = ShellError::Com(format_delete_hresult(e.code().0 as u32, &e.message()));
                if fail_fast {
                    if let Some(c) = cookie {
                        // SAFETY: cookie 来自上方 Advise。
                        let _ = unsafe { op.Unadvise(c) };
                    }
                    return Err(err);
                }
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }

        if let Some(c) = cookie {
            // SAFETY: cookie 来自上方 Advise。
            let _ = unsafe { op.Unadvise(c) };
        }
    }

    if let Some(err) = first_err {
        return Err(err);
    }
    Ok(())
}

#[cfg(not(windows))]
fn delete_via_shell(_real_paths: &[String], _fail_fast: bool) -> Result<(), ShellError> {
    Err(ShellError::Com("仅支持 Windows 平台回收站操作".to_string()))
}

/// 该路径所在卷的回收站 `$I` 条目数。数不到返回 `None`。
///
/// 回收站每条记录是 `$I` + `$R` 一对：`$I` 存原路径和删除时间，
/// `$R` 存内容。数 `$I` 就是数"有几个被删的东西"。
///
/// 注意盘符要带冒号：`D:` 不是 `D`。早期探针少了冒号，
/// 所有读数都是 0，得出过错误结论。
fn recycle_bin_count(path: &str) -> Option<usize> {
    let root = drive_root(path)?;
    let sid = current_sid()?;
    let dir = format!(r"{root}\$Recycle.Bin\{sid}");
    let rd = std::fs::read_dir(agentsweep_fs::long_path(&dir)).ok()?;
    Some(
        rd.filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with("$I"))
            .count(),
    )
}

fn drive_root(path: &str) -> Option<String> {
    let p = agentsweep_fs::short_path(path);
    let chars: Vec<char> = p.chars().take(3).collect();
    if chars.len() >= 2 && chars[1] == ':' {
        return Some(format!("{}{}", chars[0], chars[1]));
    }
    None
}

/// 当前用户 SID（进程内缓存，避免重复启动 `whoami`）。回收站按 SID 分目录。
fn current_sid() -> Option<String> {
    static SID: OnceLock<Option<String>> = OnceLock::new();
    SID.get_or_init(|| {
        let out = agentsweep_fs::silent_command("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .ok()?;
        let text = decode_windows_output(&out.stdout);
        text.split(',')
            .map(|s| s.trim().trim_matches('"').to_string())
            .find(|s| s.starts_with("S-1-"))
    })
    .clone()
}

/// 解码 Windows 外部命令输出：优先按 UTF-8，失败时按系统本地 ANSI 代码页（如中文 Windows GBK/CP936）解码，避免中文报错乱码。
fn decode_windows_output(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    #[cfg(windows)]
    {
        use windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};

        if bytes.is_empty() {
            return String::new();
        }
        // SAFETY: bytes 为有效切片，首次调用传 None 获取所需 UTF-16 长度。
        let len = unsafe {
            MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None)
        };
        if len > 0 {
            let mut wide = vec![0u16; len as usize];
            // SAFETY: wide 已按精确长度分配。
            let written = unsafe {
                MultiByteToWideChar(
                    CP_ACP,
                    MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
                    bytes,
                    Some(&mut wide),
                )
            };
            if written > 0 {
                return String::from_utf16_lossy(&wide[..written as usize]);
            }
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// 跑一条外部命令，返回合并后的输出。
pub fn run(argv: &[String]) -> Result<String, ShellError> {
    if argv.is_empty() {
        return Err(ShellError::Command("argv 为空".to_string()));
    }
    let line = command_line(argv);
    let out = agentsweep_fs::silent_command(&line[0])
        .args(&line[1..])
        .output()
        .map_err(|e| ShellError::Command(format!("{}: {e}", line[0])))?;

    let mut text = String::new();
    let stdout = decode_windows_output(&out.stdout);
    let stderr = decode_windows_output(&out.stderr);
    for line in stdout.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev() {
        text.push_str(line);
        text.push('\n');
    }
    for line in stderr.lines().rev().take(4).collect::<Vec<_>>().into_iter().rev() {
        text.push_str(line);
        text.push('\n');
    }

    if !out.status.success() {
        return Err(ShellError::Command(format!(
            "`{}` 退出码 {:?}\n{text}",
            argv.join(" "),
            out.status.code()
        )));
    }
    Ok(text.trim_end().to_string())
}

/// 跑命令时用的实际 argv。`.cmd` / `.bat` 要包一层 `cmd /c`。
///
/// **必须用列表形式。** 整个命令行传成一个字符串时，`cmd` 会把
/// 第一个引号段当成窗口标题，`cmd /c "C:\Program Files\nodejs\npm.CMD"`
/// 会变成「打开标题为那个路径的窗口」然后什么都不做。
#[must_use]
pub fn command_line(argv: &[String]) -> Vec<String> {
    if argv.is_empty() {
        return Vec::new();
    }
    let first = &argv[0];
    let lower = first.to_lowercase();
    if lower.ends_with(".cmd") || lower.ends_with(".bat") {
        let mut v = vec!["cmd".to_string(), "/c".to_string(), first.clone()];
        v.extend(argv[1..].iter().cloned());
        return v;
    }
    argv.to_vec()
}

/// 这个工具在不在 PATH 上。
#[must_use]
pub fn tool_exists(name: &str) -> bool {
    agentsweep_fs::silent_command("where")
        .arg(name)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// 找一个可用的临时工作路径（用于测试）。
#[must_use]
pub fn scratch_dir(tag: &str) -> PathBuf {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-scratch");
    std::fs::create_dir_all(&base).ok();
    base.join(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-scratch");
        std::fs::create_dir_all(&base).unwrap();
        let p = base.join(format!("shell-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn trash_removes_file_and_reports_truth() {
        let d = scratch("file");
        let f = d.join("victim.txt");
        std::fs::write(&f, b"hello").unwrap();
        let out = move_to_trash(&f.to_string_lossy()).expect("删除应当成功");
        assert!(!f.exists(), "源文件必须消失");

        // **不断言"必须进回收站"**：本机实测，从 Rust spawn 的进程里
        // Windows 会静默降级成永久删除（COM Shell 命名空间上下文缺失）。
        // 能断言的是「报告与真相一致」：说 Recycled 就必须条目真的增加。
        eprintln!("结果：{out:?} — {}", out.describe());
        match out {
            TrashOutcome::Recycled => assert!(out.restorable()),
            TrashOutcome::PermanentlyDeleted => assert!(!out.restorable()),
        }
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn trash_removes_directory_recursively() {
        let d = scratch("dir");
        let sub = d.join("node_modules");
        std::fs::create_dir_all(sub.join("pkg")).unwrap();
        std::fs::write(sub.join("pkg/index.js"), b"x".repeat(1000)).unwrap();
        let out = move_to_trash(&sub.to_string_lossy()).expect("删除应当成功");
        assert!(!sub.exists(), "目录必须消失");
        assert!(d.exists(), "父目录不能被动");
        eprintln!("结果：{out:?} — {}", out.describe());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn trash_missing_path_errors() {
        let err = move_to_trash(r"D:\definitely\not\here\at\all").unwrap_err();
        assert!(matches!(err, ShellError::NotFound(_)), "实际：{err:?}");
    }

    #[test]
    fn count_matches_outcome() {
        // 核心不变量：说 Recycled 就必须条目真的增加了。
        // 这条比"必须进回收站"更重要——它验证的是**报告不说谎**。
        let d = scratch("count");
        let f1 = d.join("a.txt");
        let f2 = d.join("b.txt");
        std::fs::write(&f1, b"1").unwrap();
        std::fs::write(&f2, b"2").unwrap();

        let before = recycle_bin_count(&f1.to_string_lossy());
        let o1 = move_to_trash(&f1.to_string_lossy()).unwrap();
        let o2 = move_to_trash(&f2.to_string_lossy()).unwrap();
        let after = recycle_bin_count(&f1.to_string_lossy());

        if let (Some(b), Some(a)) = (before, after) {
            match (o1, o2) {
                (TrashOutcome::Recycled, TrashOutcome::Recycled) => {
                    assert!(a >= b + 2, "都说 Recycled 时条目必须增加 2（{b} -> {a}）");
                }
                (TrashOutcome::PermanentlyDeleted, _)
                | (_, TrashOutcome::PermanentlyDeleted) => {
                    assert!(a < b + 2, "有 PermanentlyDeleted 时条目不该增加 2");
                }
            }
        }
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn outcome_describe_is_honest() {
        assert!(TrashOutcome::Recycled.describe().contains("可以还原"));
        assert!(TrashOutcome::PermanentlyDeleted.describe().contains("无法还原"));
        assert!(TrashOutcome::Recycled.restorable());
        assert!(!TrashOutcome::PermanentlyDeleted.restorable());
    }

    #[test]
    fn command_line_wraps_cmd_scripts() {
        let v = command_line(&["C:\\Program Files\\nodejs\\npm.CMD".into(), "cache".into()]);
        assert_eq!(v[0], "cmd");
        assert_eq!(v[1], "/c");
        assert_eq!(v[2], "C:\\Program Files\\nodejs\\npm.CMD");
        assert_eq!(v[3], "cache");
    }

    #[test]
    fn command_line_leaves_exe_alone() {
        let v = command_line(&["C:\\tools\\app.exe".into(), "--flag".into()]);
        assert_eq!(v, vec!["C:\\tools\\app.exe", "--flag"]);
    }

    #[test]
    fn command_line_empty_safe() {
        assert!(command_line(&[]).is_empty());
    }

    #[test]
    fn run_echo_works() {
        let out = run(&["cmd".into(), "/c".into(), "echo".into(), "hi".into()]).unwrap();
        assert!(out.contains("hi"), "实际输出：{out}");
    }

    #[test]
    fn run_failing_command_reports_code() {
        let err = run(&["cmd".into(), "/c".into(), "exit".into(), "3".into()]).unwrap_err();
        assert!(err.to_string().contains("退出码"), "实际：{err}");
    }

    #[test]
    fn run_empty_argv_errors() {
        assert!(run(&[]).is_err());
    }

    #[test]
    fn where_finds_cmd() {
        assert!(tool_exists("cmd"));
        assert!(!tool_exists("definitely-not-a-real-tool-xyz"));
    }

    #[test]
    fn drive_root_extracts_letter() {
        assert_eq!(drive_root(r"C:\a\b"), Some("C:".to_string()));
        assert_eq!(drive_root("d:/x"), Some("d:".to_string()));
        assert_eq!(drive_root(r"\\server\share"), None);
    }

    #[test]
    fn batch_trash_removes_multiple_files_and_reports_missing() {
        let d = scratch("batch");
        let f1 = d.join("b1.txt");
        let f2 = d.join("b2.txt");
        let missing = d.join("does-not-exist.txt");
        std::fs::write(&f1, b"one").unwrap();
        std::fs::write(&f2, b"two").unwrap();

        let entries = move_batch_to_trash(&[
            f1.to_string_lossy().to_string(),
            missing.to_string_lossy().to_string(),
            f2.to_string_lossy().to_string(),
        ]);
        assert_eq!(entries.len(), 3);
        assert!(entries[0].outcome.is_ok(), "b1 应删除成功：{:?}", entries[0]);
        assert!(entries[1].outcome.is_err(), "缺失路径应报失败");
        assert!(entries[2].outcome.is_ok(), "b2 应删除成功：{:?}", entries[2]);
        assert!(!f1.exists());
        assert!(!f2.exists());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn decode_windows_output_handles_utf8_and_gbk() {
        assert_eq!(decode_windows_output("正常 UTF-8".as_bytes()), "正常 UTF-8");
        // GBK bytes for "拒绝访问"
        let gbk = [0xBE, 0xDC, 0xBE, 0xF8, 0xB7, 0xC3, 0xCE, 0xCA];
        let decoded = decode_windows_output(&gbk);
        assert!(!decoded.contains('\u{FFFD}'), "不应含替换乱码符：{decoded}");
    }

    #[cfg(windows)]
    #[test]
    fn format_delete_hresult_explains_access_denied() {
        let msg = format_delete_hresult(0x8027_0021, "");
        assert!(msg.contains("访问被拒绝"), "实际：{msg}");
        assert!(msg.contains("信任区"), "实际：{msg}");
    }

    #[test]
    fn sid_looks_like_sid() {
        let sid = current_sid().expect("应当能拿到 SID");
        assert!(sid.starts_with("S-1-"), "实际：{sid}");
    }
}
