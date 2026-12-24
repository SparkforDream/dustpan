//! Windows 文件系统底层：长路径、精确占用、硬链接身份、目录遍历。
//!
//! 这个 crate 存在的唯一理由是 Python 版在这里踩了坑，Rust 要一次做对。
//!
//! ## 三个必须记住的事实
//!
//! **一、必须用 `GetFileInformationByHandle` 拿 inode，不能用 `std::os::windows::fs::MetadataExt`。**
//! 那三个方法（`volume_serial_number` / `file_index` / `number_of_links`）在
//! Rust 1.100 仍是 `windows_by_handle` nightly 特性。稳定途径是自己开句柄问系统。
//! 顺带说：CPython 的 `DirEntry.stat()` 在 `\\?\` 前缀下同样拿不到这三个值
//! （全返回 0），所以 Python 版必须改用 `os.stat` —— 同一个坑。
//!
//! **二、`\\?\` 前缀要先转斜杠再加。**
//! 顺序反了会得到无效的 `\\?\C:/Users/...`，`stat` 静默返回"不存在"。
//!
//! **三、`GetCompressedFileSizeW` 逐文件调用太慢。**
//! 实测 637k 文件耗 85 秒。所以只对压缩/稀疏/云占位文件问它，其余按簇取整。

use std::collections::{HashMap, HashSet};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetCompressedFileSizeW,
    GetDiskFreeSpaceExW, GetDiskFreeSpaceW, GetDriveTypeW, GetFileInformationByHandle,
    GetLogicalDrives,
};

/// 需要精确占用时才问 `GetCompressedFileSizeW` 的属性位。
const ATTR_READONLY: u32 = 0x0000_0001;
const ATTR_SPARSE: u32 = 0x0000_0200;
const ATTR_REPARSE_POINT: u32 = 0x0000_0400;
const ATTR_COMPRESSED: u32 = 0x0000_0800;
/// Windows 标准 `FILE_ATTRIBUTE_OFFLINE`（原 0x10000 为 VIRTUAL，已修正）。
const ATTR_OFFLINE: u32 = 0x0000_1000;
const ATTR_RECALL_ON_OPEN: u32 = 0x0004_0000;
const ATTR_UNPINNED: u32 = 0x0010_0000;
const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

const CLOUD_PLACEHOLDER_MASK: u32 =
    ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS;

const NEEDS_EXACT: u32 = ATTR_SPARSE | ATTR_COMPRESSED | CLOUD_PLACEHOLDER_MASK;

/// 判定给定 Windows 文件属性位是否代表云占位文件（OneDrive / iCloud Files On-Demand）。
///
/// 对这类文件**严禁打开读取内容**，否则 Windows 云过滤驱动会自动从云端回拉下载。
#[must_use]
pub const fn is_cloud_placeholder_attrs(attrs: u32) -> bool {
    (attrs & CLOUD_PLACEHOLDER_MASK) != 0
        || ((attrs & ATTR_UNPINNED) != 0 && (attrs & ATTR_OFFLINE) != 0)
}

/// 通过 `symlink_metadata` 只读检查路径是否为云占位文件（不打开文件内容句柄）。
#[must_use]
pub fn is_cloud_placeholder(path: &str) -> bool {
    std::fs::symlink_metadata(long_path(path))
        .is_ok_and(|m| is_cloud_placeholder_attrs(m.file_attributes()))
}

/// 检查路径是否带 Windows 只读属性。
#[must_use]
pub fn is_readonly(path: &str) -> bool {
    std::fs::symlink_metadata(long_path(path))
        .is_ok_and(|m| (m.file_attributes() & ATTR_READONLY) != 0)
}

/// 把路径转成 `\\?\` 长路径形式。
///
/// # 这个函数处理了一个反复出问题的地方
///
/// `\\?\` 关掉了 Windows 的**全部路径规范化**：不解析 `..`、不解析
/// 相对路径、不认正斜杠。所以 `\\?\D:\a\..\b` 会被当作字面路径查找，
/// 结果就是"找不到"。
///
/// 这个坑在项目里以五种不同面貌出现过：
///
/// 1. 本函数早期版本先加前缀后转斜杠 → `\\?\C:/Users/...` 无效
/// 2. SQLite URI 不认 `\\?\` 前缀（报 "unable to open database file"）
/// 3. `canonicalize(long_path(p))` 在 `p` 含 `..` 时失败
/// 4. PowerShell 的 .NET 路径 API 不认 `\\?\`（报格式不支持）
/// 5. 带 `..` 的路径交给 Shell 删除 → **静默永久删除**而非进回收站
///
/// 所以这里做的是：**路径里只要有 `..`，就先解析掉**。解析顺序是
/// `canonicalize`（正确，能处理 junction）→ 词法消解（够用）→
/// 原样返回且**不加前缀**（让系统自己去规范化）。
///
/// 最后那个兜底很关键：宁可失去长路径支持，也不要给出一个会让
/// 系统"找不到"的路径——那种失败是静默的，会一路传导成错误结论。
#[must_use]
pub fn long_path(path: &str) -> String {
    if path.starts_with(r"\\?\") {
        return path.to_string();
    }
    // 顺序很重要：先转反斜杠，再判断 `..`，最后加前缀
    let normalized = path.replace('/', r"\");

    // 含 `..` 的路径必须先解析：`\\?\` 下面它不会被解释
    let resolved = if has_dotdot(&normalized) {
        match resolve_dotdot(&normalized) {
            Some(p) => p,
            // 解析不掉就不加前缀，交给系统
            None => return normalized,
        }
    } else {
        normalized
    };

    if let Some(rest) = resolved.strip_prefix(r"\\") {
        return format!(r"\\?\UNC\{rest}");
    }
    format!(r"\\?\{resolved}")
}

/// 路径里有没有 `..` 组件。
fn has_dotdot(path: &str) -> bool {
    path.split('\\').any(|c| c == "..")
}

/// 解析路径里的 `..`。
///
/// 先用 `canonicalize`（能正确处理 junction 和符号链接），
/// 失败则退回词法消解（只删组件，不碰磁盘）。
fn resolve_dotdot(path: &str) -> Option<String> {
    if let Ok(p) = std::fs::canonicalize(path) {
        let s = p.to_string_lossy().to_string();
        return Some(short_path(&s));
    }
    lexical_resolve(path)
}

/// 纯词法消解 `..` 与 `.`，不访问磁盘。
///
/// 对符号链接不精确——但被调用时 `canonicalize` 已经失败，
/// 说明这个路径本来就不存在于磁盘上，只有词法一条路。
fn lexical_resolve(path: &str) -> Option<String> {
    let is_unc = path.starts_with(r"\\");
    let mut out: Vec<&str> = Vec::new();
    for part in path.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                if out.is_empty() {
                    return None; // 已经到根还往上走，路径本身有问题
                }
                out.pop();
            }
            other => out.push(other),
        }
    }
    if out.is_empty() {
        return None;
    }
    let joined = out.join("\\");
    Some(if is_unc {
        format!(r"\\{joined}")
    } else {
        joined
    })
}

/// 去掉 `\\?\` 前缀，返回普通路径。
///
/// 混用两种形式会让"同一个目录"比不出相等——Python 版就因此在
/// "邻居章不抢成片"上出过 bug。
#[must_use]
pub fn short_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        return rest.to_string();
    }
    path.to_string()
}

/// 簇大小缓存。同一卷反复问 `GetDiskFreeSpaceW` 是浪费。
fn cluster_size(path: &str) -> u64 {
    use std::sync::{Mutex, OnceLock};

    static CACHE: OnceLock<Mutex<std::collections::HashMap<String, u64>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));

    let key = drive_root(path);
    if let Ok(guard) = cache.lock()
        && let Some(&v) = guard.get(&key)
    {
        return v;
    }

    let wide = to_wide(&key);
    let mut sectors = 0u32;
    let mut bytes_per_sector = 0u32;
    let mut free_clusters = 0u32;
    let mut total_clusters = 0u32;
    // SAFETY: wide 以 NUL 结尾，四个 out 指针都指向栈上有效 u32。
    let ok = unsafe {
        GetDiskFreeSpaceW(
            wide.as_ptr(),
            &mut sectors,
            &mut bytes_per_sector,
            &mut free_clusters,
            &mut total_clusters,
        )
    };
    let size = if ok == 0 {
        4096
    } else {
        u64::from(sectors) * u64::from(bytes_per_sector)
    };
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, size);
    }
    size
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn drive_root(path: &str) -> String {
    let p = short_path(path);
    let chars: Vec<char> = p.chars().take(3).collect();
    if chars.len() >= 2 && chars[1] == ':' {
        return format!("{}{}\\", chars[0], chars[1]);
    }
    if p.starts_with(r"\\") {
        let parts: Vec<&str> = p.splitn(4, '\\').collect();
        if parts.len() >= 4 {
            return format!(r"\\{}\{}\", parts[2], parts[3]);
        }
    }
    p
}

/// 一个文件的身份与占用。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileInfo {
    pub path: String,
    /// 卷序列号。与 `index` 合起来唯一确定一个 inode。
    pub volume: u64,
    pub index: u64,
    /// 这个 inode 在磁盘上有几个名字。>1 就是硬链接。
    pub links: u64,
    /// 实际占用的磁盘字节（稀疏/压缩文件小于逻辑大小）。
    pub alloc: u64,
    pub logical: u64,
    pub mtime: f64,
}

impl FileInfo {
    /// 硬链接身份键。同一 inode 的所有名字拿到同一个键。
    #[must_use]
    pub fn key(&self) -> (u64, u64) {
        (self.volume, self.index)
    }
}

/// 开一个句柄问系统的身份信息。
///
/// 目录必须带 `FILE_FLAG_BACKUP_SEMANTICS`，否则 `CreateFileW` 会失败。
fn handle_info(path: &str) -> Option<(u64, u64, u64)> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(long_path(path))
        .ok()?;
    let handle = file.as_raw_handle() as HANDLE;
    // SAFETY: handle 来自刚打开的 File，在作用域内有效；
    // info 是栈上有效结构，函数返回前不会失效。
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    if ok == 0 {
        return None;
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some((u64::from(info.dwVolumeSerialNumber), index, u64::from(info.nNumberOfLinks)))
}

pub fn mtime_of(meta: &std::fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64())
}

/// 精确占用。只对压缩/稀疏/云占位文件问系统，其余按簇取整。
fn alloc_size(path: &str, meta: &std::fs::Metadata, cluster: u64) -> u64 {
    let attrs = meta.file_attributes();
    if attrs & NEEDS_EXACT != 0 {
        let wide = to_wide(&long_path(path));
        let mut high = 0u32;
        // SAFETY: wide 以 NUL 结尾，high 指向栈上有效 u32。
        let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &mut high) };
        let exact = (u64::from(high) << 32) | u64::from(low);
        if is_cloud_placeholder_attrs(attrs) {
            // 纯云端占位文件的本地物理占用为 0；绝不退回逻辑大小虚报，更不打开文件
            return if exact == u32::MAX as u64 { 0 } else { exact };
        }
        if exact != u32::MAX as u64 && exact > 0 {
            return exact;
        }
    }
    let size = meta.file_size();
    if size == 0 {
        return 0;
    }
    size.div_ceil(cluster) * cluster
}

/// 读一个路径的完整信息。拿不到 inode 信息时返回 `None`。
#[must_use]
pub fn file_info(path: &str) -> Option<FileInfo> {
    let meta = std::fs::symlink_metadata(long_path(path)).ok()?;
    let (volume, index, links) = handle_info(path)?;
    let cluster = cluster_size(path);
    Some(FileInfo {
        path: short_path(path),
        volume,
        index,
        links,
        alloc: alloc_size(path, &meta, cluster),
        logical: meta.file_size(),
        mtime: mtime_of(&meta),
    })
}

use std::os::windows::fs::MetadataExt;

/// 遍历选项。
#[derive(Debug, Clone, Default)]
pub struct WalkOptions {
    /// 遇到这些目录名不进、不计。
    pub stop_names: HashSet<String>,
    /// 目录里有这些文件之一就不进。
    pub stop_markers: Vec<String>,
    /// 是否收集每个文件的信息（用于硬链接记账，代价高）。
    pub collect_files: bool,
    /// 最多看多少个条目。用尽时 `truncated = true`。
    pub budget: Option<u64>,
    /// 是否算精确占用。关掉时用 `st_size`，快但不准。
    pub with_alloc: bool,
}

/// 遍历结果。
#[derive(Debug, Clone, Default)]
pub struct WalkResult {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub newest: Option<f64>,
    pub truncated: bool,
    pub errors: u64,
}

/// 快速计算单文件实际占用，仅在压缩/稀疏/云占位时按需查询 `GetCompressedFileSizeW`。
#[inline]
fn alloc_size_entry(entry: &std::fs::DirEntry, meta: &std::fs::Metadata, cluster: u64) -> u64 {
    let attrs = meta.file_attributes();
    if attrs & NEEDS_EXACT != 0 {
        let full = entry.path().to_string_lossy().to_string();
        return alloc_size(&short_path(&full), meta, cluster);
    }
    let size = meta.file_size();
    if size == 0 {
        return 0;
    }
    size.div_ceil(cluster) * cluster
}

/// 遍历一棵子树（自动启用多线程并行与零额外 syscall 元数据读取）。
///
/// **量产物时必须传空的 `stop_names`。** 早先版本用全局 STOP_NAMES 截断，
/// 结果 `node_modules` 里有 `.git` 子目录时，273 MB 只量到 4.7 MB。
pub fn walk_tree(root: &str, opts: &WalkOptions) -> (WalkResult, Vec<FileInfo>) {
    let default_threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get().clamp(2, 6));
    walk_tree_with_threads(root, opts, default_threads)
}

/// 指定最大线程数遍历一棵子树。
///
/// 外层已经按多任务并行扫描时，可传入较小的 `max_threads`（如 `2..=4`）避免线程过多。
pub fn walk_tree_with_threads(
    root: &str,
    opts: &WalkOptions,
    max_threads: usize,
) -> (WalkResult, Vec<FileInfo>) {
    if !is_dir(root) {
        return (WalkResult::default(), Vec::new());
    }

    let cluster = cluster_size(root);
    let worker_count = if opts.budget.is_some_and(|b| b <= 500) {
        1
    } else {
        max_threads.clamp(1, 8)
    };

    if worker_count == 1 {
        return walk_tree_single(root, opts, cluster);
    }

    struct QueueState {
        dirs: Vec<PathBuf>,
        active: usize,
    }

    let queue = (
        Mutex::new(QueueState {
            dirs: vec![PathBuf::from(long_path(root))],
            active: 0,
        }),
        Condvar::new(),
    );
    let seen = AtomicU64::new(0);
    let truncated = AtomicBool::new(false);
    let results: Mutex<Vec<(WalkResult, Vec<FileInfo>)>> = Mutex::new(Vec::with_capacity(worker_count));

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            scope.spawn(|| {
                let mut local_res = WalkResult::default();
                let mut local_out: Vec<FileInfo> = Vec::new();
                let mut pending_dirs: Vec<PathBuf> = Vec::new();
                let (lock, cvar) = &queue;

                loop {
                    let cur = {
                        let Ok(mut state) = lock.lock() else {
                            break;
                        };
                        loop {
                            if truncated.load(Ordering::Relaxed) {
                                return;
                            }
                            if let Some(dir) = state.dirs.pop() {
                                state.active += 1;
                                break dir;
                            }
                            if state.active == 0 {
                                cvar.notify_all();
                                drop(state);
                                if let Ok(mut guard) = results.lock() {
                                    guard.push((local_res, local_out));
                                }
                                return;
                            }
                            let Ok(next) = cvar.wait(state) else {
                                return;
                            };
                            state = next;
                        }
                    };

                    pending_dirs.clear();
                    scan_dir_entries(
                        &cur,
                        opts,
                        cluster,
                        &seen,
                        &truncated,
                        &mut local_res,
                        &mut local_out,
                        &mut pending_dirs,
                    );

                    if let Ok(mut state) = lock.lock() {
                        if !truncated.load(Ordering::Relaxed) && !pending_dirs.is_empty() {
                            state.dirs.append(&mut pending_dirs);
                        }
                        state.active -= 1;
                        if truncated.load(Ordering::Relaxed)
                            || !state.dirs.is_empty()
                            || state.active == 0
                        {
                            cvar.notify_all();
                        }
                    }

                    if truncated.load(Ordering::Relaxed) {
                        break;
                    }
                }

                if let Ok(mut guard) = results.lock() {
                    guard.push((local_res, local_out));
                }
            });
        }
    });

    let mut total = WalkResult::default();
    let mut total_out: Vec<FileInfo> = Vec::new();
    if let Ok(parts) = results.into_inner() {
        for (part, mut files) in parts {
            total.files += part.files;
            total.dirs += part.dirs;
            total.bytes += part.bytes;
            total.errors += part.errors;
            if let Some(t) = part.newest
                && t > total.newest.unwrap_or(0.0)
            {
                total.newest = Some(t);
            }
            if !files.is_empty() {
                total_out.append(&mut files);
            }
        }
    }
    total.truncated = truncated.load(Ordering::Relaxed);
    (total, total_out)
}

fn walk_tree_single(
    root: &str,
    opts: &WalkOptions,
    cluster: u64,
) -> (WalkResult, Vec<FileInfo>) {
    let mut res = WalkResult::default();
    let mut out: Vec<FileInfo> = Vec::new();
    let seen = AtomicU64::new(0);
    let truncated = AtomicBool::new(false);
    let mut stack: Vec<PathBuf> = vec![PathBuf::from(long_path(root))];

    while let Some(cur) = stack.pop() {
        if truncated.load(Ordering::Relaxed) {
            break;
        }
        scan_dir_entries(
            &cur,
            opts,
            cluster,
            &seen,
            &truncated,
            &mut res,
            &mut out,
            &mut stack,
        );
    }
    res.truncated = truncated.load(Ordering::Relaxed);
    (res, out)
}

#[allow(clippy::too_many_arguments)]
fn scan_dir_entries(
    cur: &PathBuf,
    opts: &WalkOptions,
    cluster: u64,
    seen: &AtomicU64,
    truncated: &AtomicBool,
    res: &mut WalkResult,
    out: &mut Vec<FileInfo>,
    next_dirs: &mut Vec<PathBuf>,
) {
    let entries = match std::fs::read_dir(cur) {
        Ok(e) => e,
        Err(_) => {
            res.errors += 1;
            return;
        }
    };
    let check_stop_names = !opts.stop_names.is_empty();
    let check_stop_markers = !opts.stop_markers.is_empty();

    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => {
                res.errors += 1;
                continue;
            }
        };
        if let Some(limit) = opts.budget {
            let count = seen.fetch_add(1, Ordering::Relaxed) + 1;
            if count > limit {
                truncated.store(true, Ordering::Relaxed);
                return;
            }
        }

        // Windows 下 `entry.file_type()` 与非符号链接时的 `entry.metadata()`
        // 均直接读取 `FindNextFileW` 已返回的 `WIN32_FIND_DATAW`（0 次额外系统调用）。
        // 先拦截 symlink/junction，再读 metadata，彻底消除逐文件 `symlink_metadata` 带来的内核开销。
        let Ok(ft) = entry.file_type() else {
            res.errors += 1;
            continue;
        };
        if ft.is_symlink() {
            continue;
        }

        let Ok(meta) = entry.metadata() else {
            res.errors += 1;
            continue;
        };
        if meta.file_attributes() & ATTR_REPARSE_POINT != 0 {
            continue; // junction / symlink / 重解析点：不跟随、不计入
        }

        if ft.is_dir() {
            res.dirs += 1;
            if check_stop_names {
                let name = entry.file_name().to_string_lossy().to_string();
                if opts.stop_names.contains(&name) {
                    continue;
                }
            }
            let full_buf = entry.path();
            if check_stop_markers {
                let inner: HashSet<String> = std::fs::read_dir(&full_buf)
                    .map(|it| {
                        it.filter_map(Result::ok)
                            .map(|e| e.file_name().to_string_lossy().to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                if opts.stop_markers.iter().any(|m| inner.contains(m)) {
                    continue;
                }
            }
            next_dirs.push(full_buf);
        } else if ft.is_file() {
            let alloc = if opts.with_alloc {
                alloc_size_entry(&entry, &meta, cluster)
            } else {
                meta.file_size()
            };
            res.files += 1;
            res.bytes += alloc;
            let mtime = mtime_of(&meta);
            if mtime > res.newest.unwrap_or(0.0) {
                res.newest = Some(mtime);
            }
            if opts.collect_files {
                let full = entry.path().to_string_lossy().to_string();
                let shown = short_path(&full);
                // 云占位文件严禁打开句柄（防触发 OneDrive / iCloud 云端回拉下载）
                let (volume, index, links) = if is_cloud_placeholder_attrs(meta.file_attributes()) {
                    (0, 0, 1)
                } else {
                    handle_info(&shown).unwrap_or((0, 0, 1))
                };
                out.push(FileInfo {
                    path: shown,
                    volume,
                    index,
                    links,
                    alloc,
                    logical: meta.file_size(),
                    mtime,
                });
            }
        }
    }
}

#[must_use]
pub fn is_dir(path: &str) -> bool {
    std::fs::metadata(long_path(path)).is_ok_and(|m| m.is_dir())
}

#[must_use]
pub fn is_file(path: &str) -> bool {
    std::fs::metadata(long_path(path)).is_ok_and(|m| m.is_file())
}

/// 是 junction / symlink 吗。这类目录不能跟——会绕圈或跨到别的卷。
#[must_use]
pub fn is_reparse_point(path: &str) -> bool {
    std::fs::symlink_metadata(long_path(path))
        .is_ok_and(|m| m.file_attributes() & ATTR_REPARSE_POINT != 0)
}

/// 找到一个工具的真实可执行路径，并给出能直接跑的 argv 前缀。
///
/// # 第七次踩同一个坑
///
/// Windows 上的 `npm`、`pnpm`、`uv`、`pip` 全是 **`.cmd` 批处理垫片**，
/// 不是 `.exe`。`Command::new("pnpm")` 在 Windows 上会失败——Rust 走
/// `CreateProcess`，它只补 `.exe`，不认 `PATHEXT`。
///
/// 而就算拿到了 `pnpm.CMD`，也不能直接 spawn：`.cmd` 要 `cmd /c` 才能
/// 执行，且**必须传参数列表**，不能拼成一个字符串——拼成字符串时
/// `cmd` 会把第一个引号段当成窗口标题，然后什么都不做。
///
/// 返回的 `Vec<String>` 就是可以直接当 argv 用的形式：
///
/// ```text
/// ["cmd", "/c", "C:\Program Files\nodejs\pnpm.CMD", "store", "path"]
/// ```
///
/// 找不到工具返回 `None`。
/// 创建静默子进程命令。
///
/// Windows GUI 进程（`windows_subsystem = "windows"`）没有附着控制台，
/// 直接 `Command::new` 会为每次子进程调用闪现一个黑色控制台窗口。
/// 统一加上 `CREATE_NO_WINDOW` 彻底消除黑框。
#[must_use]
pub fn silent_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

static TOOL_CACHE: OnceLock<Mutex<HashMap<String, Option<Vec<String>>>>> = OnceLock::new();

#[must_use]
pub fn resolve_tool(name: &str) -> Option<Vec<String>> {
    // 已经是绝对或相对路径就直接检查，不走全局名称缓存
    if name.contains('\\') || name.contains('/') {
        if std::path::Path::new(name).is_file() {
            return Some(wrap_tool_invocation(name.to_string()));
        }
        return None;
    }

    let key = name.to_ascii_lowercase();
    let cache = TOOL_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(&key)
    {
        return cached.clone();
    }

    let resolved = resolve_tool_from_path(name).map(wrap_tool_invocation);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, resolved.clone());
    }
    resolved
}

fn wrap_tool_invocation(found: String) -> Vec<String> {
    let lower = found.to_ascii_lowercase();
    if lower.ends_with(".cmd") || lower.ends_with(".bat") {
        vec!["cmd".to_string(), "/c".to_string(), found]
    } else if lower.ends_with(".ps1") {
        vec![
            "powershell".to_string(),
            "-NoProfile".to_string(),
            "-ExecutionPolicy".to_string(),
            "Bypass".to_string(),
            "-File".to_string(),
            found,
        ]
    } else {
        vec![found]
    }
}

/// 纯 Rust 检索 `PATH` + 扩展名优先级（避免反复拉起 `where.exe` 子进程）。
///
/// 保持「先扩展名（`.exe/.com/.cmd/.bat/.ps1`）、后裸名」顺序，
/// 避免命中 npm 给 bash/WSL 留下的无扩展名同名脚本。
fn resolve_tool_from_path(name: &str) -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    let dirs: Vec<PathBuf> = std::env::split_paths(&path_var)
        .filter(|d| !d.as_os_str().is_empty())
        .collect();

    let has_ext = std::path::Path::new(name).extension().is_some();
    if has_ext {
        for dir in &dirs {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand.to_string_lossy().to_string());
            }
        }
        return None;
    }

    const EXTS: &[&str] = &[".exe", ".com", ".cmd", ".bat", ".ps1"];
    for dir in &dirs {
        for ext in EXTS {
            let cand = dir.join(format!("{name}{ext}"));
            if cand.is_file() {
                return Some(cand.to_string_lossy().to_string());
            }
        }
    }
    // 同目录没有 Windows 可执行扩展名时再回退裸名
    for dir in &dirs {
        let cand = dir.join(name);
        if cand.is_file() {
            return Some(cand.to_string_lossy().to_string());
        }
    }
    None
}

/// 把路径规整为用于前缀比对的标准键（小写、正反斜杠统一为 `\`、去尾斜杠）。
#[must_use]
pub fn normalize_match_key(path: &str) -> String {
    short_path(path)
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// 预处理用户配置的排除目录列表：同时保留原始路径与 `real_path`（应对 NTFS Junction），去重后返回。
#[must_use]
pub fn prepare_exclude_keys(paths: &[String]) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let k1 = normalize_match_key(trimmed);
        if !k1.is_empty() && seen.insert(k1.clone()) {
            keys.push(k1);
        }
        let rp = real_path(trimmed);
        let k2 = normalize_match_key(&rp);
        if !k2.is_empty() && seen.insert(k2.clone()) {
            keys.push(k2);
        }
    }
    keys
}

/// 判断目标路径是否命中排除目录（精确相等或位于排除目录内部，不误伤同前缀兄弟目录）。
#[must_use]
pub fn is_excluded(path: &str, exclude_keys: &[String]) -> bool {
    if exclude_keys.is_empty() {
        return false;
    }
    let key = normalize_match_key(path);
    if matches_exclude_key(&key, exclude_keys) {
        return true;
    }
    let real_key = normalize_match_key(&real_path(path));
    real_key != key && matches_exclude_key(&real_key, exclude_keys)
}

#[inline]
fn matches_exclude_key(key: &str, exclude_keys: &[String]) -> bool {
    for ex in exclude_keys {
        if key == ex {
            return true;
        }
        if key.len() > ex.len()
            && key.starts_with(ex.as_str())
            && key.as_bytes()[ex.len()] == b'\\'
        {
            return true;
        }
    }
    false
}

/// 跑一个工具命令，返回 stdout。用 `resolve_tool` 处理 `.cmd` 垫片。
///
/// # 这个函数过滤了两类噪音
///
/// **一、`cmd /c` 的代码页提示。** 本机实测，只要走 `cmd /c` 跑 `.cmd`
/// 垫片，输出的第一行永远是 `Active code page: 65001`。它是 `cmd` 自己
/// 打的，不属于工具输出。不过滤的话 `pnpm store path` 会返回
/// `"Active code page: 65001\r\nD:\.pnpm-store\v11"`——一个带两行的
/// "路径"，后面所有 `is_dir` 都失败。
///
/// **二、首尾空白。** 本机实测 `uv cache dir` 的输出末尾带 `\n`。
///
/// 两件事合起来的效果：调用方拿到的就是一行干净的路径。
pub fn run_tool(argv: &[&str]) -> Option<String> {
    run_tool_in(argv, None)
}

/// 在指定工作目录里跑工具命令。
///
/// # 为什么要能指定 cwd
///
/// `pnpm store path` 的答案**依赖当前目录**。本机实测：
///
/// ```text
/// cwd = D:\projects           → D:\.pnpm-store\v11      （有 .npmrc）
/// cwd = C:\Users\dev          → C:\Users\...\pnpm\store\v11
/// ```
///
/// 而 `C:\Users\dev\AppData\Local\pnpm\store` 里躺着 8.3 GB 的旧数据。
/// 问"全局缓存多大"必须从用户主目录问，否则问到的是某个项目的视角，
/// 会把真正的大块彻底漏掉。
pub fn run_tool_in(argv: &[&str], cwd: Option<&str>) -> Option<String> {
    let (name, rest) = argv.split_first()?;
    let mut full = resolve_tool(name)?;
    full.extend(rest.iter().map(|s| (*s).to_string()));

    let mut cmd = silent_command(&full[0]);
    cmd.args(&full[1..]);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }

    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let cleaned: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        // cmd 的代码页提示
        .filter(|l| !l.to_lowercase().starts_with("active code page:"))
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    Some(cleaned.join("\n").trim().to_string())
}

/// 这个工具在不在 PATH 上。
#[must_use]
pub fn tool_exists(name: &str) -> bool {
    resolve_tool(name).is_some()
}

/// 目录里的直接子项名字。读不到时返回空。
#[must_use]
pub fn dir_children(path: &str) -> Vec<String> {
    match std::fs::read_dir(long_path(path)) {
        Ok(it) => it
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// 只要大小，不建 inode 记账。比 `walk_tree` 便宜。
#[must_use]
pub fn quick_size(path: &str, budget: Option<u64>) -> u64 {
    let opts = WalkOptions {
        budget,
        ..Default::default()
    };
    walk_tree(path, &opts).0.bytes
}

/// 两个路径是不是同一个目录。走 realpath 再比 inode。
///
/// junction 会让 `AppData\Local\pip\Cache` 和 `D:\UsersData\Cache\pip\cache`
/// 看起来是两个目录，实际是同一个。不归一化就会把同一份数据报成
/// "现役"和"残留"两条，然后删掉后者。
#[must_use]
pub fn same_dir(a: &str, b: &str) -> bool {
    let (ra, rb) = (real_path(a), real_path(b));
    if ra != rb {
        return false;
    }
    match (file_info(&ra), file_info(&rb)) {
        (Some(x), Some(y)) => x.key() == y.key(),
        _ => false,
    }
}

/// 尽力解出真实路径。失败时退回原路径。
///
/// **不能一上来就用 `long_path()`。** `\\?\` 形式关掉了系统的路径规范化，
/// 里面带 `..` 时 `canonicalize` 会失败（它试图找字面名为 `..` 的目录），
/// 然后退回原路径——而原路径里的 `..` 正是要解析掉的东西。
///
/// 这个顺序错误有实际后果：`exec` 里把带 `..` 的路径交给 PowerShell 删除，
/// 会被**静默永久删除**而不进回收站。本机实测复现过。
///
/// 所以先试普通路径（它会解析 `..`），失败再试长路径（>260 字符时才有用）。
#[must_use]
pub fn real_path(path: &str) -> String {
    // 先剥掉可能已存在的前缀，避免二次加前缀
    let plain = short_path(path);
    if let Ok(p) = std::fs::canonicalize(&plain) {
        return short_path(&p.to_string_lossy());
    }
    if let Ok(p) = std::fs::canonicalize(long_path(&plain)) {
        return short_path(&p.to_string_lossy());
    }
    plain
}

/// 这个路径是不是盘根（`C:\`）。盘根永远不能被处置。
#[must_use]
pub fn is_volume_root(path: &str) -> bool {
    let p = short_path(path);
    let p = p.trim_end_matches(['\\', '/']);
    if p.len() == 2 && p.as_bytes()[1] == b':' {
        return true;
    }
    p.is_empty() || (p.starts_with(r"\\") && p.matches('\\').count() == 2)
}

/// 当前时间（Unix 秒，浮点）。
#[must_use]
pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// 能否以独占模式打开文件（`FILE_SHARE_NONE = 0`）。
///
/// 能独占打开说明没有其他进程持有句柄，是 Windows 上判断文件是否正在被占用的最直接手段。
#[must_use]
pub fn is_exclusively_openable(path: &str) -> bool {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;

    OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(long_path(path))
        .is_ok()
}

/// 检查目录下是否存在被进程独占占用的文件。
///
/// 最多检查 `max_checks` 个普通文件，遇到任一无法独占打开的文件立刻返回 `true`。
#[must_use]
pub fn dir_has_locked_file(root: &str, max_checks: usize) -> bool {
    let mut checked = 0usize;
    let mut stack = vec![PathBuf::from(long_path(root))];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return true;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_attributes() & ATTR_REPARSE_POINT != 0 {
                continue;
            }
            if meta.is_dir() {
                stack.push(p);
            } else if meta.is_file() {
                if !is_exclusively_openable(&short_path(&p.to_string_lossy())) {
                    return true;
                }
                checked += 1;
                if checked >= max_checks {
                    return false;
                }
            }
        }
    }
    false
}

/// Win32 `GetDriveTypeW` 返回值：本地固定磁盘（排除光驱、网络映射盘与可移动盘）。
const DRIVE_FIXED: u32 = 3;

/// 本地固定逻辑卷的空间使用快照（零子进程，直接调用 Win32 API）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeUsage {
    /// 盘符，如 `"C:"`、`"D:"`。
    pub drive: String,
    /// 卷总容量（字节）。
    pub total_bytes: u64,
    /// 当前用户可用余量（字节）。
    pub free_bytes: u64,
    /// 已用空间（字节）。
    pub used_bytes: u64,
    /// 已用百分比（0.0 ~ 100.0，保留一位小数）。
    pub used_pct: f64,
}

/// 枚举本机所有固定磁盘卷及其容量与余量。
pub fn list_fixed_volumes() -> Vec<VolumeUsage> {
    let mut out = Vec::new();
    // SAFETY: `GetLogicalDrives` 无参数，仅返回 26 位盘符掩码。
    let mask = unsafe { GetLogicalDrives() };
    for idx in 0..26u32 {
        if (mask & (1u32 << idx)) == 0 {
            continue;
        }
        let letter = (b'A' + idx as u8) as char;
        let root_utf16: [u16; 4] = [letter as u16, b':' as u16, b'\\' as u16, 0];
        // SAFETY: `root_utf16` 为合法的以 NUL 结尾的 UTF-16 卷根路径（如 `C:\`）。
        let kind = unsafe { GetDriveTypeW(root_utf16.as_ptr()) };
        if kind != DRIVE_FIXED {
            continue;
        }
        let mut avail: u64 = 0;
        let mut total: u64 = 0;
        let mut total_free: u64 = 0;
        // SAFETY: 传入有效 NUL 结尾路径及三个有效的 u64 输出指针。
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                root_utf16.as_ptr(),
                &mut avail,
                &mut total,
                &mut total_free,
            )
        };
        if ok == 0 || total == 0 {
            continue;
        }
        let free_bytes = avail.min(total);
        let used_bytes = total.saturating_sub(free_bytes);
        let used_pct = ((used_bytes as f64 / total as f64) * 1000.0).round() / 10.0;
        out.push(VolumeUsage {
            drive: format!("{letter}:"),
            total_bytes: total,
            free_bytes,
            used_bytes,
            used_pct,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::Path;

    /// 造一个临时目录。
    ///
    /// **不能放在 `std::env::temp_dir()`。** 本机实测：cargo 跑起来的测试
    /// 二进制往 `%LOCALAPPDATA%\Temp` 建目录会拿到 os error 5（拒绝访问），
    /// 写文件拿到 os error 3；而同一个 exe 拷到别处跑就正常。
    /// 这是进程启动位置相关的限制，不是代码问题。
    ///
    /// 所以改用 `target/test-scratch/`：跟着构建产物走，天然可写，
    /// 而且 `cargo clean` 会一并清掉。
    ///
    /// **用原子计数器而不是时间戳**：并发测试的 `process::id()` 相同，
    /// 时间戳可能撞同一毫秒，两个测试拿到同路径后会互相删对方刚建的目录。
    fn tmpdir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        // 先建好再 canonicalize：**路径里不能留 `..`**。
        // `\\?\` 形式是原样交给系统的，`..` 不会被解析，
        // `\\?\D:\a\b\..\..\target` 在系统看来就是个含 `..` 字面量的
        // 不存在的目录。这跟"先加前缀后转斜杠"是同一类坑。
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-scratch");
        std::fs::create_dir_all(&base).expect("scratch 根目录必须可建");
        let base = std::fs::canonicalize(&base).expect("scratch 根目录必须能解出真实路径");
        let p = base.join(format!("fs-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("测试目录必须可建");
        p
    }

    fn write(path: &Path, bytes: usize) {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(&vec![b'x'; bytes]).unwrap();
    }

    #[test]
    fn long_path_converts_slashes_first() {
        assert_eq!(long_path("C:/a/b"), r"\\?\C:\a\b");
        assert_eq!(long_path(r"C:\a\b"), r"\\?\C:\a\b");
        assert_eq!(long_path(r"\\server\share\f"), r"\\?\UNC\server\share\f");
    }

    #[test]
    fn long_path_is_idempotent() {
        let once = long_path(r"C:\a");
        assert_eq!(long_path(&once), once);
    }

    #[test]
    fn short_path_strips_prefix() {
        assert_eq!(short_path(r"\\?\C:\a\b"), r"C:\a\b");
        assert_eq!(short_path(r"\\?\UNC\srv\share\x"), r"\\srv\share\x");
        assert_eq!(short_path(r"C:\plain"), r"C:\plain");
    }

    #[test]
    fn back_and_forth_is_stable() {
        for p in [r"C:\a\b", r"D:\workspace\x"] {
            assert_eq!(short_path(&long_path(p)), p);
        }
    }

    #[test]
    fn metadata_gives_real_inode() {
        let d = tmpdir("inode");
        let f = d.join("a.txt");
        write(&f, 100);
        let info = file_info(&f.to_string_lossy()).expect("应当读到文件信息");
        assert_ne!(info.index, 0, "file_index 不能是 0——那是老实现的坑");
        assert_ne!(info.volume, 0, "volume 不能是 0");
        assert_eq!(info.links, 1);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn hardlink_shares_inode() {
        let d = tmpdir("links");
        let a = d.join("a.bin");
        write(&a, 5000);
        let b = d.join("b.bin");
        if std::fs::hard_link(&a, &b).is_err() {
            std::fs::remove_dir_all(&d).ok();
            return;
        }
        let ia = file_info(&a.to_string_lossy()).unwrap();
        let ib = file_info(&b.to_string_lossy()).unwrap();
        assert_eq!(ia.key(), ib.key(), "同一 inode 的两个名字要拿到同一个键");
        assert_eq!(ia.links, 2, "nlink 应当反映两个名字");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn directory_has_identity_too() {
        // 目录身份要能拿到：计划里用 dev+inode 防"删错目录"
        let d = tmpdir("dirid");
        let info = file_info(&d.to_string_lossy()).expect("目录也要能问身份");
        assert_ne!(info.index, 0);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn walk_counts_files_and_dirs() {
        let d = tmpdir("walk");
        write(&d.join("a.txt"), 10);
        write(&d.join("sub/b.txt"), 20);
        let (res, _) = walk_tree(&d.to_string_lossy(), &WalkOptions::default());
        assert_eq!(res.files, 2);
        assert_eq!(res.dirs, 1);
        assert!(res.bytes >= 30);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn walk_stop_names_skips_subtree() {
        let d = tmpdir("stop");
        write(&d.join("keep.txt"), 10);
        write(&d.join("node_modules/pkg/index.js"), 1000);
        let opts = WalkOptions {
            stop_names: HashSet::from(["node_modules".to_string()]),
            ..Default::default()
        };
        let (res, _) = walk_tree(&d.to_string_lossy(), &opts);
        assert_eq!(res.files, 1, "stop_names 命中的子树不该计入");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn walk_empty_stop_names_measures_artifacts() {
        let d = tmpdir("artifact");
        write(&d.join("node_modules/pkg/index.js"), 2000);
        write(&d.join("node_modules/.git/config"), 500);
        let opts = WalkOptions {
            stop_names: HashSet::new(),
            ..Default::default()
        };
        let (res, _) = walk_tree(&d.to_string_lossy(), &opts);
        assert_eq!(res.files, 2, "空 stop_names 应当量到全部文件");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn walk_collects_file_infos() {
        let d = tmpdir("collect");
        write(&d.join("a.bin"), 100);
        let opts = WalkOptions {
            collect_files: true,
            with_alloc: true,
            ..Default::default()
        };
        let (_, files) = walk_tree(&d.to_string_lossy(), &opts);
        assert_eq!(files.len(), 1);
        assert_ne!(files[0].index, 0);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn walk_budget_truncates() {
        let d = tmpdir("budget");
        for i in 0..50 {
            write(&d.join(format!("f{i}.bin")), 10);
        }
        let opts = WalkOptions {
            budget: Some(10),
            ..Default::default()
        };
        let (res, _) = walk_tree(&d.to_string_lossy(), &opts);
        assert!(res.truncated, "超预算必须如实标记");
        assert!(res.files < 50);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn alloc_rounds_up_to_cluster() {
        let d = tmpdir("alloc");
        let f = d.join("tiny.bin");
        write(&f, 1);
        let info = file_info(&f.to_string_lossy()).unwrap();
        assert!(info.alloc >= 1, "非空文件至少要占一簇");
        assert_eq!(info.logical, 1);
        let cluster = cluster_size(&f.to_string_lossy());
        assert_eq!(info.alloc % cluster, 0, "分配大小应当是簇的整数倍");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn empty_file_has_zero_alloc() {
        let d = tmpdir("empty");
        let f = d.join("e.bin");
        write(&f, 0);
        let info = file_info(&f.to_string_lossy()).unwrap();
        assert_eq!(info.alloc, 0, "空文件不占簇");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn is_volume_root_detects_drive() {
        assert!(is_volume_root("C:\\"));
        assert!(is_volume_root("C:"));
        assert!(!is_volume_root(r"C:\windows"));
        assert!(!is_volume_root(r"C:\a\b"));
    }

    #[test]
    fn dir_children_lists_names() {
        let d = tmpdir("children");
        write(&d.join("x.txt"), 1);
        write(&d.join("y.txt"), 1);
        let c = dir_children(&d.to_string_lossy());
        assert!(c.contains(&"x.txt".to_string()));
        assert!(c.contains(&"y.txt".to_string()));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn same_dir_detects_identity() {
        let d = tmpdir("same");
        write(&d.join("f.txt"), 1);
        let a = d.to_string_lossy().to_string();
        assert!(same_dir(&a, &a));
        let other = tmpdir("same2");
        assert!(!same_dir(&a, &other.to_string_lossy()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::remove_dir_all(&other).ok();
    }

    #[test]
    fn quick_size_matches_walk() {
        let d = tmpdir("quick");
        write(&d.join("a.bin"), 1000);
        write(&d.join("b.bin"), 2000);
        let (res, _) = walk_tree(&d.to_string_lossy(), &WalkOptions::default());
        assert_eq!(quick_size(&d.to_string_lossy(), None), res.bytes);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn missing_path_reports_as_not_file() {
        assert!(!is_file(r"C:\definitely\not\here\x.bin"));
        assert!(!is_dir(r"C:\definitely\not\here"));
        assert!(file_info(r"C:\definitely\not\here\x.bin").is_none());
    }

    #[test]
    fn exclude_prefix_does_not_match_sibling() {
        let keys = prepare_exclude_keys(&[r"D:\models\".to_string()]);
        assert!(is_excluded(r"D:\models", &keys));
        assert!(is_excluded(r"d:/models/ollama/weights.gguf", &keys));
        assert!(!is_excluded(r"D:\models_backup\foo", &keys));
    }

    #[test]
    fn parallel_walk_matches_single_thread() {
        let d = tmpdir("parwalk");
        for i in 0..12 {
            let sub = d.join(format!("sub_{i:02}"));
            std::fs::create_dir_all(&sub).unwrap();
            write(&sub.join("a.bin"), 1024);
            write(&sub.join("b.bin"), 2048);
        }
        let path = d.to_string_lossy().to_string();
        let (single, _) = walk_tree_with_threads(&path, &WalkOptions::default(), 1);
        let (parallel, _) = walk_tree_with_threads(&path, &WalkOptions::default(), 4);
        assert_eq!(single.files, parallel.files);
        assert_eq!(single.dirs, parallel.dirs);
        assert_eq!(single.bytes, parallel.bytes);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn lists_fixed_volumes_on_windows() {
        let vols = list_fixed_volumes();
        assert!(!vols.is_empty(), "expected at least one fixed volume");
        for v in &vols {
            assert!(v.drive.len() == 2 && v.drive.ends_with(':'));
            assert!(v.total_bytes > 0);
            assert!(v.free_bytes <= v.total_bytes);
            assert_eq!(v.used_bytes, v.total_bytes - v.free_bytes);
            assert!((0.0..=100.0).contains(&v.used_pct));
        }
    }
}
