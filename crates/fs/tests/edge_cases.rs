//! 极端 Windows 文件系统边界魔鬼回归测试套件（v0.9 工程硬化）。
//!
//! 覆盖：
//! 1. OneDrive / iCloud 云占位符属性位判定（绝不打开文件句柄触发回拉下载）
//! 2. 超长路径（> 280 字符）的创建、元数据读取、体积统计与目录遍历
//! 3. Unicode / Emoji / CJK / 空格 / 括号特殊路径处理
//! 4. NTFS Junction 目录自引用循环防护（绝不死循环）
//! 5. 只读文件属性检测与遍历安全

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use agentsweep_fs as wfs;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-scratch")
        .join(format!("fs-edge-{tag}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_bytes(path: &Path, len: usize) {
    let raw = path.to_string_lossy().to_string();
    let lp = wfs::long_path(&raw);
    if let Some(parent) = Path::new(&lp).parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut f = std::fs::File::create(&lp).unwrap();
    f.write_all(&vec![b'A'; len]).unwrap();
}

#[test]
fn cloud_placeholder_attribute_bits_are_accurately_classified() {
    // FILE_ATTRIBUTE_OFFLINE (0x1000)
    assert!(wfs::is_cloud_placeholder_attrs(0x0000_1000));
    // FILE_ATTRIBUTE_RECALL_ON_OPEN (0x40000)
    assert!(wfs::is_cloud_placeholder_attrs(0x0004_0000));
    // FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS (0x400000)
    assert!(wfs::is_cloud_placeholder_attrs(0x0040_0000));
    // FILE_ATTRIBUTE_UNPINNED (0x100000) + offline/recall
    assert!(wfs::is_cloud_placeholder_attrs(0x0010_0000 | 0x0000_1000));
    // 普通归档文件 (FILE_ATTRIBUTE_ARCHIVE = 0x20) 不是云占位符
    assert!(!wfs::is_cloud_placeholder_attrs(0x0000_0020));
    // 普通压缩/稀疏本地文件不是云占位符
    assert!(!wfs::is_cloud_placeholder_attrs(0x0000_0800 | 0x0000_0200));
}

#[test]
fn handles_long_paths_over_280_chars() {
    let base = scratch("longpath");
    let mut cur = base.clone();
    for i in 0..8 {
        cur = cur.join(format!("segment_{i}_abcdefghijklmnopqrstuvwxyz_012345"));
    }
    let file = cur.join("deep_payload.bin");
    let raw = file.to_string_lossy().to_string();
    assert!(
        raw.len() > 280,
        "测试路径长度应超过 280 字符以突破 MAX_PATH，实际={}",
        raw.len()
    );

    write_bytes(&file, 8192);
    assert!(wfs::is_file(&raw), "超长路径文件必须可被 is_file 识别");
    let info = wfs::file_info(&raw).expect("超长路径文件必须可读到 file_info");
    assert_eq!(info.logical, 8192);
    assert!(info.alloc >= 8192);

    let (walk, _) = wfs::walk_tree(&base.to_string_lossy(), &wfs::WalkOptions::default());
    assert_eq!(walk.files, 1);
    assert!(walk.bytes >= 8192);

    // 用长路径前缀清理测试目录
    let _ = std::fs::remove_dir_all(wfs::long_path(&base.to_string_lossy()));
}

#[test]
fn handles_unicode_emoji_spaces_and_parentheses_paths() {
    let base = scratch("unicode");
    let weird_dir = base.join("项目 缓存 (测试版) 🚀 [v1.0]");
    let weird_file = weird_dir.join("模型 权重_αβγ_🧪.bin");
    write_bytes(&weird_file, 4096);

    let file_str = weird_file.to_string_lossy().to_string();
    assert!(wfs::is_file(&file_str));
    let info = wfs::file_info(&file_str).expect("Unicode/Emoji 路径应可读到 FileInfo");
    assert_eq!(info.logical, 4096);

    let (walk, _) = wfs::walk_tree(&base.to_string_lossy(), &wfs::WalkOptions::default());
    assert_eq!(walk.files, 1);
    assert!(walk.bytes >= 4096);

    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn junction_self_cycle_never_infinite_loops() {
    let base = scratch("junction-loop");
    let sub = base.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    write_bytes(&sub.join("real.bin"), 2048);

    // 创建指向父目录 base 的 NTFS Junction：sub\loop_back -> base
    let junction = sub.join("loop_back");
    let status = wfs::silent_command("cmd")
        .args([
            "/c",
            "mklink",
            "/J",
            &junction.to_string_lossy(),
            &base.to_string_lossy(),
        ])
        .status();

    if status.is_ok_and(|s| s.success()) {
        assert!(
            wfs::is_reparse_point(&junction.to_string_lossy()),
            "NTFS Junction 必须被识别为重解析点"
        );
        let (walk, _) = wfs::walk_tree(&base.to_string_lossy(), &wfs::WalkOptions::default());
        assert_eq!(walk.files, 1, "循环 Junction 不得被跟随，文件数应严格等于 1");
        assert!(!walk.truncated);
        // 清理 junction（不能直接删里面的内容，先删目录链接本身）
        let _ = std::fs::remove_dir(&junction);
    }

    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn readonly_file_is_detected_and_safely_walked() {
    let base = scratch("readonly");
    let f = base.join("frozen.dat");
    write_bytes(&f, 1024);

    let mut perms = std::fs::metadata(&f).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&f, perms).unwrap();

    let s = f.to_string_lossy().to_string();
    assert!(wfs::is_readonly(&s));
    assert!(!wfs::is_cloud_placeholder(&s));

    let (walk, _) = wfs::walk_tree(&base.to_string_lossy(), &wfs::WalkOptions::default());
    assert_eq!(walk.files, 1);

    // 恢复可写属性后再删测试文件
    let mut perms2 = std::fs::metadata(&f).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms2.set_readonly(false);
    std::fs::set_permissions(&f, perms2).unwrap();
    std::fs::remove_dir_all(&base).ok();
}
