//! 渲染帧序列：成片已存在的可回收，没有成片的只提示。
//!
//! 对应 suck-my-disk 的 `FrameSequenceRecognizer.swift`。三层判定：
//!
//! 1. **进候选**：目录里图片 >= 300 张且 >= 50 MB
//! 2. **验序列**：按 (前缀, 位数, 扩展名) 分组，最大组占 90% 以上、缺口 <= 5%
//! 3. **找成片**：向上最多 6 层找视频（跳过其他帧目录、排除比帧老 > 300s 的旧视频），
//!    核对视频轨帧数差 <= max(3, 0.5%)：
//!    - 主方案：调用 `ffprobe -select_streams v:0 -count_frames` 精确数第一路视频轨
//!    - 备选方案（零依赖纯 Rust）：解析 MP4/MOV/M4V ISO BMFF 容器
//!      `moov -> trak(hdlr="vide") -> minf -> stbl -> stsz/stts` 交叉验证视频轨帧数
//!    - 读不出帧数或误差超限：绝不猜测，保持 `Tier::Guide` 并如实写清原因

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use agentsweep_core::{Action, Confidence, Issue, ReclaimItem, Thing, ThingKind, Tier};
use agentsweep_fs as wfs;

use crate::{RECENT_SECONDS, ScanConfig};

/// 进候选的最少图片数。
pub const MIN_IMAGES: usize = 300;
/// 进候选的最少图片字节。
pub const MIN_IMAGE_BYTES: u64 = 50_000_000;
/// 序列本身的最小体积。
pub const MIN_SEQUENCE_BYTES: u64 = 20_000_000;
/// 最大组至少要占目录里图片数的这个比例。
pub const MIN_DOMINANCE: f64 = 0.9;
/// 允许的编号缺口比例。
pub const MAX_GAP_RATIO: f64 = 0.05;
/// 从帧目录向上寻找成片的最大层数。
pub const MAX_UP_HOPS: usize = 6;
/// 成片不能比帧序列老超过这么多秒（否则视为旧项目成片）。
pub const FINAL_NOT_OLDER_THAN: f64 = 300.0;
/// 帧数误差绝对容差。
pub const FRAME_TOL_ABS: f64 = 3.0;
/// 帧数误差比例容差（0.5%）。
pub const FRAME_TOL_RATIO: f64 = 0.005;

const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "tif", "tiff", "exr", "dpx", "bmp", "tga",
];
const VIDEO_EXTS: &[&str] = &["mp4", "mov", "m4v", "mkv", "webm", "avi"];
const MP4_EXTS: &[&str] = &["mp4", "mov", "m4v"];

/// 一个识别出的序列。
#[derive(Debug, Clone)]
pub struct Sequence {
    pub path: String,
    pub prefix: String,
    pub width: usize,
    pub ext: String,
    pub count: usize,
    pub newest: Option<f64>,
}

/// 拆 `00012` / `frame_0012` 成 (前缀, 数字)。位数不足 3 不算。
#[must_use]
pub fn split_stem(stem: &str) -> Option<(String, usize)> {
    let digits: String = stem
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if digits.len() < 3 {
        return None;
    }
    let value = digits.parse().ok()?;
    Some((stem[..stem.len() - digits.len()].to_string(), value))
}

/// 检查一个目录是不是真的图片序列。
///
/// 只列目录、算分组、抽样读尺寸，不解码整批。
#[must_use]
pub fn inspect(dir: &str) -> Option<Sequence> {
    let names = wfs::dir_children(dir);
    if names.is_empty() {
        return None;
    }

    let mut groups: std::collections::HashMap<(String, usize, String), Vec<usize>> =
        std::collections::HashMap::new();
    let mut images = 0usize;
    for name in &names {
        let Some((stem, ext)) = name.rsplit_once('.') else {
            continue;
        };
        let ext = ext.to_lowercase();
        if !IMAGE_EXTS.contains(&ext.as_str()) {
            continue;
        }
        images += 1;
        if let Some((prefix, num)) = split_stem(stem) {
            let digits = stem.chars().rev().take_while(char::is_ascii_digit).count();
            groups
                .entry((prefix, digits, ext))
                .or_default()
                .push(num);
        }
    }

    let ((prefix, width, ext), nums) = groups
        .iter()
        .max_by_key(|(_, v)| v.len())
        .map(|(k, v)| (k.clone(), v.clone()))?;

    if nums.len() < MIN_IMAGES {
        return None;
    }
    if (nums.len() as f64) < MIN_DOMINANCE * images as f64 {
        return None;
    }

    let lo = *nums.iter().min()?;
    let hi = *nums.iter().max()?;
    let gaps = (hi - lo + 1).saturating_sub(nums.len());
    if gaps as f64 > MAX_GAP_RATIO * nums.len() as f64 {
        return None;
    }

    let opts = wfs::WalkOptions {
        budget: Some(2000),
        ..Default::default()
    };
    let (res, _) = wfs::walk_tree(dir, &opts);

    Some(Sequence {
        path: dir.to_string(),
        prefix,
        width,
        ext,
        count: nums.len(),
        newest: res.newest,
    })
}

/// 视频轨帧数读数及来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameCount {
    /// 读出明确帧数及来源（`"ffprobe"` 或 `"mp4-box"`）。
    Exact { frames: u64, source: &'static str },
    /// 无法读出可信帧数，附带原因。
    Unreadable(String),
}

/// 读视频第一路视频轨的帧数：优先 `ffprobe`，回退纯 Rust MP4/MOV box 解析。
#[must_use]
pub fn video_frame_count(video_path: &str) -> FrameCount {
    let real = wfs::real_path(video_path);

    if wfs::tool_exists("ffprobe") {
        let args = [
            "ffprobe",
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-count_frames",
            "-show_entries",
            "stream=nb_read_frames",
            "-of",
            "csv=p=0",
            &real,
        ];
        if let Some(out) = wfs::run_tool(&args) {
            if let Ok(n) = out.trim().parse::<u64>() {
                if n > 0 {
                    return FrameCount::Exact {
                        frames: n,
                        source: "ffprobe",
                    };
                }
            }
        }
    }

    let ext = real
        .rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default();
    if MP4_EXTS.contains(&ext.as_str()) {
        match mp4_video_frame_count(&real) {
            Ok(n) if n > 0 => {
                return FrameCount::Exact {
                    frames: n,
                    source: "mp4-box",
                };
            }
            Ok(_) => {
                return FrameCount::Unreadable("MP4 视频轨帧数为 0".to_string());
            }
            Err(e) => {
                return FrameCount::Unreadable(format!("MP4 容器解析失败：{e}"));
            }
        }
    }

    FrameCount::Unreadable("未安装 ffprobe 且该容器格式不支持内置解析".to_string())
}

/// 纯 Rust ISO BMFF（MP4/MOV/M4V）视频轨帧数解析。
///
/// 跳过 `mdat` 媒体负载，仅遍历 `moov -> trak -> mdia(hdlr="vide") -> minf -> stbl`
/// 下的 `stsz` 与 `stts` box，只认第一路视频轨，不受音频轨时长干扰。
pub fn mp4_video_frame_count(path: &str) -> Result<u64, String> {
    let mut f = File::open(wfs::long_path(path)).map_err(|e| format!("打开失败：{e}"))?;
    let file_len = f
        .metadata()
        .map_err(|e| format!("读取元数据失败：{e}"))?
        .len();

    let Some((moov_start, moov_end)) = find_child_box(&mut f, 0, file_len, b"moov")? else {
        return Err("未找到 moov box".to_string());
    };

    let mut pos = moov_start;
    while pos + 8 <= moov_end {
        let Some((box_type, data_start, box_end)) = read_box_header(&mut f, pos, moov_end)? else {
            break;
        };
        if &box_type == b"trak" {
            if let Some(frames) = parse_video_trak(&mut f, data_start, box_end)? {
                return Ok(frames);
            }
        }
        pos = box_end;
    }

    Err("moov 中未找到视频轨（hdlr=vide）".to_string())
}

fn read_box_header(
    f: &mut File,
    pos: u64,
    limit: u64,
) -> Result<Option<([u8; 4], u64, u64)>, String> {
    if pos + 8 > limit {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(pos))
        .map_err(|e| format!("seek 失败：{e}"))?;
    let mut hdr = [0u8; 8];
    f.read_exact(&mut hdr)
        .map_err(|e| format!("读 box 头失败：{e}"))?;

    let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
    let box_type = [hdr[4], hdr[5], hdr[6], hdr[7]];

    let (header_len, total_size) = if size32 == 0 {
        (8u64, limit.saturating_sub(pos))
    } else if size32 == 1 {
        if pos + 16 > limit {
            return Ok(None);
        }
        let mut ext = [0u8; 8];
        f.read_exact(&mut ext)
            .map_err(|e| format!("读 64 位长度失败：{e}"))?;
        (16u64, u64::from_be_bytes(ext))
    } else {
        (8u64, size32)
    };

    if total_size < header_len {
        return Err("box 长度异常".to_string());
    }
    let end = pos.saturating_add(total_size).min(limit);
    Ok(Some((box_type, pos + header_len, end)))
}

fn find_child_box(
    f: &mut File,
    start: u64,
    end: u64,
    target: &[u8; 4],
) -> Result<Option<(u64, u64)>, String> {
    let mut pos = start;
    while pos + 8 <= end {
        let Some((box_type, data_start, box_end)) = read_box_header(f, pos, end)? else {
            break;
        };
        if &box_type == target {
            return Ok(Some((data_start, box_end)));
        }
        pos = box_end;
    }
    Ok(None)
}

fn parse_video_trak(f: &mut File, start: u64, end: u64) -> Result<Option<u64>, String> {
    let Some((mdia_start, mdia_end)) = find_child_box(f, start, end, b"mdia")? else {
        return Ok(None);
    };

    // 检查 hdlr：FullBox(4) + pre_defined(4) + handler_type(4)
    let Some((hdlr_start, hdlr_end)) = find_child_box(f, mdia_start, mdia_end, b"hdlr")? else {
        return Ok(None);
    };
    if hdlr_start + 12 > hdlr_end {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(hdlr_start + 8))
        .map_err(|e| format!("seek hdlr 失败：{e}"))?;
    let mut handler = [0u8; 4];
    f.read_exact(&mut handler)
        .map_err(|e| format!("读 handler_type 失败：{e}"))?;
    if &handler != b"vide" {
        return Ok(None);
    }

    let Some((minf_start, minf_end)) = find_child_box(f, mdia_start, mdia_end, b"minf")? else {
        return Ok(None);
    };
    let Some((stbl_start, stbl_end)) = find_child_box(f, minf_start, minf_end, b"stbl")? else {
        return Ok(None);
    };

    let stsz_count = if let Some((s, e)) = find_child_box(f, stbl_start, stbl_end, b"stsz")? {
        parse_stsz_count(f, s, e)?
    } else {
        None
    };

    let stts_count = if let Some((s, e)) = find_child_box(f, stbl_start, stbl_end, b"stts")? {
        parse_stts_count(f, s, e)?
    } else {
        None
    };

    match (stsz_count, stts_count) {
        (Some(a), Some(b)) if a == b && a > 0 => Ok(Some(a)),
        (Some(a), Some(b)) => Err(format!("stsz({a}) 与 stts({b}) 帧数不一致")),
        (Some(a), None) | (None, Some(a)) if a > 0 => Ok(Some(a)),
        _ => Ok(None),
    }
}

fn parse_stsz_count(f: &mut File, start: u64, end: u64) -> Result<Option<u64>, String> {
    // FullBox(4) + sample_size(4) + sample_count(4)
    if start + 12 > end {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(start + 8))
        .map_err(|e| format!("seek stsz 失败：{e}"))?;
    let mut buf = [0u8; 4];
    f.read_exact(&mut buf)
        .map_err(|e| format!("读 stsz sample_count 失败：{e}"))?;
    Ok(Some(u32::from_be_bytes(buf) as u64))
}

fn parse_stts_count(f: &mut File, start: u64, end: u64) -> Result<Option<u64>, String> {
    // FullBox(4) + entry_count(4) + entry_count * (sample_count(4) + sample_delta(4))
    if start + 8 > end {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(start + 4))
        .map_err(|e| format!("seek stts 失败：{e}"))?;
    let mut hdr = [0u8; 4];
    f.read_exact(&mut hdr)
        .map_err(|e| format!("读 stts entry_count 失败：{e}"))?;
    let entries = u32::from_be_bytes(hdr) as u64;
    let needed = start.saturating_add(8).saturating_add(entries.saturating_mul(8));
    if needed > end || entries > 2_000_000 {
        return Err("stts 表长度越界".to_string());
    }

    let mut total = 0u64;
    let mut pair = [0u8; 8];
    for _ in 0..entries {
        f.read_exact(&mut pair)
            .map_err(|e| format!("读 stts 项失败：{e}"))?;
        let count = u32::from_be_bytes([pair[0], pair[1], pair[2], pair[3]]) as u64;
        total = total.saturating_add(count);
    }
    Ok(Some(total))
}

#[derive(Debug, Clone)]
enum FinalMatch {
    Matched {
        video_path: String,
        frames: u64,
        source: &'static str,
    },
    Unmatched {
        note: String,
    },
}

fn videos_under(dir: &str, skip_dirs: &HashSet<String>, max_depth: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_string(), 0usize)];
    let mut visited = HashSet::new();

    while let Some((cur, depth)) = stack.pop() {
        let norm = cur.to_lowercase();
        if skip_dirs.contains(&norm) || !visited.insert(norm) {
            continue;
        }
        for name in wfs::dir_children(&cur) {
            let child = join(&cur, &name);
            if wfs::is_reparse_point(&child) {
                continue;
            }
            if wfs::is_dir(&child) {
                if depth < max_depth {
                    stack.push((wfs::real_path(&child), depth + 1));
                }
                continue;
            }
            if let Some((_, ext)) = name.rsplit_once('.') {
                if VIDEO_EXTS.contains(&ext.to_lowercase().as_str()) {
                    out.push(wfs::real_path(&child));
                }
            }
        }
    }
    out
}

fn nearest_final(
    seq: &Sequence,
    scope: &str,
    holders: &HashSet<String>,
    cache: &mut HashMap<String, FrameCount>,
) -> FinalMatch {
    let seq_real = wfs::real_path(&seq.path);
    let scope_norm = wfs::real_path(scope).to_lowercase();
    let mut own: HashSet<String> = HashSet::from([seq_real.to_lowercase()]);
    let tol = FRAME_TOL_ABS.max(FRAME_TOL_RATIO * seq.count as f64);

    let mut cur = seq_real;
    let mut last_diagnostic: Option<String> = None;

    for _ in 0..MAX_UP_HOPS {
        let Some(parent) = parent_dir(&cur) else {
            break;
        };
        if parent == cur {
            break;
        }
        cur = parent;
        own.insert(cur.to_lowercase());

        let skip: HashSet<String> = holders
            .iter()
            .filter(|h| !own.contains(*h))
            .cloned()
            .collect();

        // 在当前祖先目录及其浅层子目录（如 exports/、out/）中找成片
        let videos = videos_under(&cur, &skip, 2);
        let mut best: Option<(String, u64, &'static str, f64, f64)> = None;

        for video in videos {
            let Ok(meta) = std::fs::metadata(wfs::long_path(&video)) else {
                continue;
            };
            let video_mtime = wfs::mtime_of(&meta);
            if let Some(seq_newest) = seq.newest {
                if video_mtime < seq_newest - FINAL_NOT_OLDER_THAN {
                    continue;
                }
            }

            let fc = cache
                .entry(video.clone())
                .or_insert_with(|| video_frame_count(&video))
                .clone();

            let vname = video.rsplit('\\').next().unwrap_or(&video);
            match fc {
                FrameCount::Exact { frames, source } => {
                    let diff = (frames as f64 - seq.count as f64).abs();
                    if diff <= tol {
                        let better = match &best {
                            None => true,
                            Some((_, _, _, best_diff, best_mtime)) => {
                                diff < *best_diff
                                    || ((diff - *best_diff).abs() < 1e-6 && video_mtime > *best_mtime)
                            }
                        };
                        if better {
                            best = Some((video, frames, source, diff, video_mtime));
                        }
                    } else if last_diagnostic.is_none() {
                        last_diagnostic = Some(format!(
                            "找到视频 {vname}（{frames} 帧），但帧数差 {}（容差 {:.0}），可能不是同一段",
                            diff.round() as u64,
                            tol
                        ));
                    }
                }
                FrameCount::Unreadable(reason) => {
                    if last_diagnostic.is_none() {
                        last_diagnostic = Some(format!("读不出视频 {vname} 的帧数：{reason}"));
                    }
                }
            }
        }

        if let Some((video_path, frames, source, _, _)) = best {
            return FinalMatch::Matched {
                video_path,
                frames,
                source,
            };
        }

        if cur.to_lowercase() == scope_norm {
            break;
        }
    }

    FinalMatch::Unmatched {
        note: last_diagnostic.unwrap_or_else(|| "向上 6 层未找到对应成片视频".to_string()),
    }
}

fn parent_dir(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(['\\', '/']);
    let p = std::path::Path::new(trimmed).parent()?;
    let s = p.to_string_lossy();
    if s.is_empty() {
        None
    } else {
        Some(wfs::real_path(&s))
    }
}

/// 扫渲染帧。
#[must_use]
pub fn scan_frames(cfg: &ScanConfig) -> (Vec<Thing>, Vec<Issue>) {
    let mut things = Vec::new();
    let mut issues = Vec::new();
    let mut candidates: Vec<(Sequence, String)> = Vec::new();

    for root in &cfg.roots {
        if !wfs::is_dir(root) {
            issues.push(Issue {
                code: "missing-root".to_string(),
                path: root.clone(),
                detail: String::new(),
            });
            continue;
        }
        let root_real = wfs::real_path(root);
        let mut stack = vec![root_real.clone()];
        while let Some(dir) = stack.pop() {
            let children = wfs::dir_children(&dir);
            let mut images = 0usize;
            let mut image_bytes = 0u64;
            let mut subdirs = Vec::new();

            for name in &children {
                let child = join(&dir, name);
                if wfs::is_dir(&child) {
                    subdirs.push(child);
                    continue;
                }
                if let Some((_, ext)) = name.rsplit_once('.') {
                    if IMAGE_EXTS.contains(&ext.to_lowercase().as_str()) {
                        images += 1;
                        if let Some(info) = wfs::file_info(&child) {
                            image_bytes += info.alloc;
                        }
                    }
                }
            }

            // 命中候选就连看都不往下看了：序列不会嵌套序列
            if images >= MIN_IMAGES && image_bytes >= cfg.min_frame_image_bytes {
                if let Some(seq) = inspect(&dir) {
                    candidates.push((seq, root_real.clone()));
                }
                continue;
            }

            for sub in subdirs {
                if wfs::is_reparse_point(&sub) {
                    continue;
                }
                stack.push(wfs::real_path(&sub));
            }
        }
    }

    let holders: HashSet<String> = candidates
        .iter()
        .map(|(s, _)| wfs::real_path(&s.path).to_lowercase())
        .collect();
    let mut frame_cache: HashMap<String, FrameCount> = HashMap::new();

    for (seq, scope) in &candidates {
        let verdict = nearest_final(seq, scope, &holders, &mut frame_cache);
        if let Some(thing) = to_thing(seq, &verdict, cfg) {
            things.push(thing);
        }
    }

    things.sort_by_key(|x| std::cmp::Reverse(x.reclaimable()));
    (things, issues)
}

fn to_thing(seq: &Sequence, verdict: &FinalMatch, cfg: &ScanConfig) -> Option<Thing> {
    let opts = wfs::WalkOptions {
        budget: cfg.budget,
        ..Default::default()
    };
    let (res, _) = wfs::walk_tree(&seq.path, &opts);
    if res.bytes < cfg.min_frame_sequence_bytes {
        return None;
    }

    let recent = seq.newest.is_some_and(|t| cfg.now - t < RECENT_SECONDS);
    let real_seq_path = wfs::real_path(&seq.path);

    let item = match verdict {
        FinalMatch::Matched {
            video_path,
            frames,
            source,
        } => {
            let vname = video_path.rsplit('\\').next().unwrap_or(video_path);
            let mut warnings = Vec::new();
            if recent {
                warnings.push("7 天内刚渲染过，默认不预选".to_string());
            }
            ReclaimItem {
                id: format!("frames:{real_seq_path}"),
                label: format!("渲染中间帧 {} 张（已核对成片）", seq.count),
                tier: Tier::Regenerable,
                bytes: res.bytes,
                estimate: res.bytes,
                estimate_is_lower_bound: false,
                path: Some(real_seq_path.clone()),
                action: Action::Delete {
                    paths: vec![real_seq_path.clone()],
                },
                restore: Some("用原工程重新渲染".to_string()),
                reason: format!(
                    "成片 {vname} 有 {frames} 帧（{source} 核验），与这 {} 帧对得上",
                    seq.count
                ),
                preselected: !recent,
                confidence: Confidence::High,
                rule_id: "frame-sequence".to_string(),
                warnings,
                covers: Vec::new(),
            }
        }
        FinalMatch::Unmatched { note } => ReclaimItem {
            id: format!("frames:{real_seq_path}"),
            label: format!("疑似渲染帧 {} 张（{} 位编号）", seq.count, seq.width),
            tier: Tier::Guide,
            bytes: res.bytes,
            estimate: 0,
            estimate_is_lower_bound: false,
            path: Some(real_seq_path.clone()),
            action: Action::Guide,
            restore: Some("用原工程重新渲染".to_string()),
            reason: format!(
                "{} 张连续编号的 {} 图（{} 位编号）；{note}",
                seq.count, seq.ext, seq.width
            ),
            preselected: false,
            confidence: Confidence::Low,
            rule_id: "frame-sequence".to_string(),
            warnings: vec![
                note.clone(),
                "确认成片已经导出后再手动清理这批帧".to_string(),
            ],
            covers: Vec::new(),
        },
    };

    Some(Thing {
        id: format!("media:{real_seq_path}"),
        kind: ThingKind::Media,
        title: format!(
            "渲染中间帧 · {}",
            real_seq_path.rsplit('\\').next().unwrap_or(&real_seq_path)
        ),
        path: real_seq_path,
        bytes: res.bytes,
        last_active: None,
        activity_source: "文件改动".to_string(),
        age_days: seq.newest.map(|t| ((cfg.now - t) / 86400.0).max(0.0)),
        detail: Some(format!(
            "{} 张 {} 图，前缀「{}」",
            seq.count, seq.ext, seq.prefix
        )),
        markers: Vec::new(),
        items: vec![item],
    })
}

fn join(dir: &str, name: &str) -> String {
    let sep = if dir.ends_with('\\') || dir.ends_with('/') {
        ""
    } else {
        "\\"
    };
    format!("{dir}{sep}{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_zero_padded() {
        assert_eq!(split_stem("00012"), Some((String::new(), 12)));
    }

    #[test]
    fn split_prefixed() {
        assert_eq!(split_stem("frame_0012"), Some(("frame_".to_string(), 12)));
    }

    #[test]
    fn split_rejects_short() {
        assert_eq!(split_stem("12"), None);
        assert_eq!(split_stem("abc"), None);
    }

    #[test]
    fn split_requires_suffix_digits() {
        // 数字必须在末尾
        assert_eq!(split_stem("a1b2c3"), None);
    }

    #[test]
    fn sequence_accepts_min_count() {
        use std::io::Write;
        let d = scratch("min");
        for i in 0..MIN_IMAGES {
            let p = d.join(format!("{i:05}.jpg"));
            let mut f = std::fs::File::create(&p).unwrap();
            f.write_all(b"x").unwrap();
        }
        let seq = inspect(&d.to_string_lossy());
        assert!(seq.is_some(), "正好 {MIN_IMAGES} 张应当通过");
        assert_eq!(seq.unwrap().count, MIN_IMAGES);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn sequence_rejects_below_min() {
        use std::io::Write;
        let d = scratch("below");
        for i in 0..(MIN_IMAGES - 1) {
            let p = d.join(format!("{i:05}.jpg"));
            let mut f = std::fs::File::create(&p).unwrap();
            f.write_all(b"x").unwrap();
        }
        assert!(inspect(&d.to_string_lossy()).is_none());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn sequence_rejects_big_gap() {
        use std::io::Write;
        let d = scratch("gap");
        // 320 张但编号跳到 1000，缺口远超 5%
        for i in 0..MIN_IMAGES {
            let p = d.join(format!("{:05}.jpg", i * 10));
            let mut f = std::fs::File::create(&p).unwrap();
            f.write_all(b"x").unwrap();
        }
        assert!(inspect(&d.to_string_lossy()).is_none(), "缺口过大不该认");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn sequence_ignores_other_files() {
        use std::io::Write;
        let d = scratch("mixed");
        for i in 0..MIN_IMAGES {
            let p = d.join(format!("{i:05}.jpg"));
            let mut f = std::fs::File::create(&p).unwrap();
            f.write_all(b"x").unwrap();
        }
        // 混几个非图片文件
        for name in ["notes.txt", "readme.md", "audio.wav"] {
            std::fs::write(d.join(name), b"x").unwrap();
        }
        let seq = inspect(&d.to_string_lossy());
        assert!(seq.is_some(), "非图片文件不该影响判定");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn sequence_rejects_mixed_prefix_dominance() {
        use std::io::Write;
        let d = scratch("dom");
        // 320 张主序列 + 100 张杂图 → 主序列占 76%
        for i in 0..MIN_IMAGES {
            let p = d.join(format!("main_{i:04}.jpg"));
            let mut f = std::fs::File::create(&p).unwrap();
            f.write_all(b"x").unwrap();
        }
        for i in 0..100 {
            let p = d.join(format!("other{i:03}.png"));
            let mut f = std::fs::File::create(&p).unwrap();
            f.write_all(b"x").unwrap();
        }
        assert!(
            inspect(&d.to_string_lossy()).is_none(),
            "占比不足 90% 不该认"
        );
        std::fs::remove_dir_all(&d).ok();
    }

    fn make_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let len = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(len as usize);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    fn make_trak(handler: &[u8; 4], frames: u32) -> Vec<u8> {
        // hdlr: FullBox(4) + pre_defined(4) + handler_type(4)
        let mut hdlr_body = vec![0u8; 8];
        hdlr_body.extend_from_slice(handler);
        let hdlr = make_box(b"hdlr", &hdlr_body);

        // stsz: FullBox(4) + sample_size(4) + sample_count(4)
        let mut stsz_body = vec![0u8; 8];
        stsz_body.extend_from_slice(&frames.to_be_bytes());
        let stsz = make_box(b"stsz", &stsz_body);

        // stts: FullBox(4) + entry_count(4=1) + sample_count(4) + sample_delta(4)
        let mut stts_body = vec![0u8; 4];
        stts_body.extend_from_slice(&1u32.to_be_bytes());
        stts_body.extend_from_slice(&frames.to_be_bytes());
        stts_body.extend_from_slice(&1000u32.to_be_bytes());
        let stts = make_box(b"stts", &stts_body);

        let mut stbl_body = stsz;
        stbl_body.extend_from_slice(&stts);
        let stbl = make_box(b"stbl", &stbl_body);
        let minf = make_box(b"minf", &stbl);
        let mut mdia_body = hdlr;
        mdia_body.extend_from_slice(&minf);
        let mdia = make_box(b"mdia", &mdia_body);
        make_box(b"trak", &mdia)
    }

    fn make_fake_mp4(video_frames: u32, audio_samples: Option<u32>) -> Vec<u8> {
        let mut out = make_box(b"ftyp", b"isom\0\0\x02\0isom");
        out.extend_from_slice(&make_box(b"mdat", &[0u8; 64]));
        let mut moov_body = Vec::new();
        if let Some(a) = audio_samples {
            // 故意把音频轨排在视频轨前面，验证只认 vide 轨
            moov_body.extend_from_slice(&make_trak(b"soun", a));
        }
        moov_body.extend_from_slice(&make_trak(b"vide", video_frames));
        out.extend_from_slice(&make_box(b"moov", &moov_body));
        out
    }

    #[test]
    fn mp4_parser_reads_video_track_ignoring_audio_track() {
        let d = scratch("mp4-box");
        let mp4 = d.join("final.mp4");
        std::fs::write(&mp4, make_fake_mp4(320, Some(9999))).unwrap();

        let got = mp4_video_frame_count(&mp4.to_string_lossy()).unwrap();
        assert_eq!(got, 320);

        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn third_layer_promotes_to_regenerable_when_final_matches() {
        use std::time::{Duration, SystemTime};
        let d = scratch("tier3-match");
        let frames_dir = d.join("render").join("frames");
        std::fs::create_dir_all(&frames_dir).unwrap();

        let old = SystemTime::now() - Duration::from_secs(10 * 86400);
        for i in 0..320 {
            let p = frames_dir.join(format!("{i:05}.png"));
            std::fs::write(&p, vec![1u8; 4096]).unwrap();
            let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
            f.set_modified(old).unwrap();
        }
        // 成片在祖先目录，帧数 320 与序列吻合，且比帧更新
        let video = d.join("final.mp4");
        std::fs::write(&video, make_fake_mp4(320, Some(1200))).unwrap();

        let mut cfg = ScanConfig::new(vec![d.to_string_lossy().to_string()]);
        cfg.min_frame_image_bytes = 100_000;
        cfg.min_frame_sequence_bytes = 100_000;
        let (things, _) = scan_frames(&cfg);

        assert_eq!(things.len(), 1);
        let item = &things[0].items[0];
        assert_eq!(item.tier, Tier::Regenerable);
        assert!(item.estimate > 0);
        assert!(item.preselected, "超过 7 天的已核对帧序列应可预选");
        assert!(matches!(item.action, Action::Delete { .. }));
        assert!(item.reason.contains("320 帧"));

        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn third_layer_stays_guide_when_frame_count_mismatches_or_video_too_old() {
        use std::time::{Duration, SystemTime};
        let d = scratch("tier3-mismatch");
        let frames_dir = d.join("frames");
        std::fs::create_dir_all(&frames_dir).unwrap();
        for i in 0..320 {
            std::fs::write(frames_dir.join(format!("{i:05}.png")), vec![1u8; 4096]).unwrap();
        }
        // 帧数差 80（远超容差 3）
        std::fs::write(d.join("wrong.mp4"), make_fake_mp4(400, None)).unwrap();
        // 帧数对但比帧老 1 天（> 300 秒）
        let stale_mp4 = d.join("stale.mp4");
        std::fs::write(&stale_mp4, make_fake_mp4(320, None)).unwrap();
        let old = SystemTime::now() - Duration::from_secs(86400);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&stale_mp4)
            .unwrap()
            .set_modified(old)
            .unwrap();

        let mut cfg = ScanConfig::new(vec![d.to_string_lossy().to_string()]);
        cfg.min_frame_image_bytes = 100_000;
        cfg.min_frame_sequence_bytes = 100_000;
        let (things, _) = scan_frames(&cfg);

        assert_eq!(things.len(), 1);
        let item = &things[0].items[0];
        assert_eq!(item.tier, Tier::Guide);
        assert_eq!(item.estimate, 0);
        assert!(!item.preselected);
        assert!(item.reason.contains("帧数差"));

        std::fs::remove_dir_all(&d).ok();
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch");
        std::fs::create_dir_all(&base).unwrap();
        let base = std::fs::canonicalize(&base).unwrap();
        let p = base.join(format!("frames-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}
