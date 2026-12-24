import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { PREVIEW_JOURNAL, PREVIEW_REPORT } from "../data/demoReport";
import type {
  CustomRuleAudit,
  CustomRulePack,
  DuplicateReport,
  FileLockProbe,
  HeavyReport,
  JournalEntry,
  Outcome,
  OverridesSummary,
  PlanItemPreview,
  PlanPreview,
  PluginSummary,
  PluginTestResult,
  ReclaimStats,
  ReleaseCheckResult,
  Report,
  RuntimeInfo,
  ScanDiff,
  ScanProgress,
  ScanRequest,
  SentinelCheckResult,
  SentinelConfig,
  SentinelStatus,
  SnapshotPoint,
  UpdateApplyResult,
  UpdateProgressEvent,
  VhdxCompactProbe,
  VhdxCompactResult,
  VolumeUsage,
} from "../types";
import { collectCoveredIds } from "../utils/format";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

let mockJournal: JournalEntry[] = [...PREVIEW_JOURNAL];
let lastMockReport: Report = PREVIEW_REPORT;

export async function subscribeScanProgress(
  onProgress: (p: ScanProgress) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<ScanProgress>("scan:progress", (e) => onProgress(e.payload));
}

export async function subscribeExecProgress(
  onProgress: (p: { index: number; total: number; outcome: Outcome }) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<{ index: number; total: number; outcome: Outcome }>("exec:progress", (e) =>
    onProgress(e.payload)
  );
}

export async function runScan(
  req: ScanRequest,
  onMockProgress?: (p: ScanProgress) => void
): Promise<Report> {
  if (isTauriRuntime()) {
    return invoke<Report>("scan_workspace", { req });
  }
  const stages: Array<[string, number, number]> = [
    ["扫描项目与虚拟环境…", 0, 32],
    ["扫描开发缓存与硬链接共享…", 32, 68],
    ["扫描系统临时文件…", 68, 86],
    ["扫描 Agent 数据与浏览器历史…", 86, 100],
  ];
  for (let i = 0; i < stages.length; i++) {
    const [message, start_pct, end_pct] = stages[i];
    onMockProgress?.({
      stage: `stage-${i}`,
      message,
      done_steps: i,
      total_steps: stages.length,
      start_pct,
      end_pct,
    });
    await new Promise((r) => setTimeout(r, 320));
  }
  lastMockReport = { ...PREVIEW_REPORT, roots: req.roots.length ? req.roots : PREVIEW_REPORT.roots };
  return lastMockReport;
}

export async function previewPlan(selectedIds: string[]): Promise<PlanPreview> {
  if (isTauriRuntime()) {
    return invoke<PlanPreview>("preview_plan", { selectedIds });
  }
  const sel = new Set(selectedIds);
  const covered = collectCoveredIds(lastMockReport, sel);
  const items: PlanItemPreview[] = [];
  const dry_outcomes: Outcome[] = [];

  for (const t of lastMockReport.things) {
    for (const it of t.items) {
      if (it.tier === "guide") continue;
      const chosen = sel.has(it.id);
      const isCov = covered.has(it.id);
      if (!chosen && !isCov) continue;
      const paths =
        it.action.kind === "delete"
          ? it.action.paths
          : it.action.kind === "command"
            ? it.action.targets
            : it.action.kind === "erase"
              ? [it.action.db]
              : it.path
                ? [it.path]
                : [];
      const argv =
        it.action.kind === "command"
          ? it.action.argv
          : it.action.kind === "erase"
            ? it.action.statements
            : it.action.kind === "compound"
              ? it.action.members
              : [];
      const members = it.action.kind === "compound" ? it.action.members : [];
      items.push({
        id: it.id,
        label: it.label,
        tier: it.tier === "lossless" ? 0 : it.tier === "regenerable" ? 1 : it.tier === "yours" ? 2 : 4,
        estimate: it.estimate,
        action_kind: it.action.kind,
        paths,
        argv,
        members,
        covered_by_combo: isCov,
        restore: it.restore,
      });
      if (!isCov) {
        dry_outcomes.push({
          item_id: it.id,
          label: it.label,
          action: it.action.kind,
          status: "done",
          freed: 0,
          message:
            it.action.kind === "erase"
              ? "预演：将按白名单清空 8 张历史表并执行 VACUUM"
              : it.action.kind === "compound"
                ? `预演：全员 ${members.length} 项预检通过，将合并释放共享硬链接`
                : it.action.kind === "command"
                  ? `预演：将运行 \`${argv.join(" ")}\``
                  : `预演：路径安全闸通过，待处置 ${paths.length} 个目标`,
        });
      }
    }
  }

  const total_estimate = items
    .filter((x) => !x.covered_by_combo)
    .reduce((a, x) => a + x.estimate, 0);

  return {
    digest: "a4d9f12c8e703b5a91ef442010c3e8b76a51c9028d1e7f442a1b6c9e03d712ab",
    created_at: Math.floor(Date.now() / 1000),
    max_age_hours: 24,
    items,
    dry_outcomes,
    total_estimate,
  };
}

export async function applyPlan(
  digest: string,
  planItems?: PlanItemPreview[],
  onMockProgress?: (p: { index: number; total: number; outcome: Outcome }) => void
): Promise<Outcome[]> {
  if (isTauriRuntime()) {
    return invoke<Outcome[]>("apply_plan", { digest });
  }
  const active = (planItems ?? []).filter((x) => !x.covered_by_combo);
  const results: Outcome[] = [];
  for (let i = 0; i < active.length; i++) {
    const it = active[i];
    await new Promise((r) => setTimeout(r, 240));
    const out: Outcome = {
      item_id: it.id,
      label: it.label,
      action: it.action_kind,
      status: "done",
      freed: it.estimate,
      recycled: it.action_kind === "delete" ? true : null,
      message:
        it.action_kind === "delete"
          ? "预览模拟：已移入回收站"
          : it.action_kind === "erase"
            ? "预览模拟：已清空白名单表并 VACUUM"
            : "预览模拟：清理完成",
    };
    results.push(out);
    onMockProgress?.({ index: i + 1, total: active.length, outcome: out });
    mockJournal.unshift({
      ts: Math.floor(Date.now() / 1000),
      action: it.action_kind,
      item_id: it.id,
      label: it.label,
      status: "done",
      paths: it.paths,
      argv: it.argv,
      freed: it.estimate,
      restore: it.restore,
      plan_digest: digest.slice(0, 16),
      git_ref: "",
      recycled: out.recycled ?? null,
      message: out.message,
    });
  }
  return results;
}

export async function loadJournal(limit = 50): Promise<JournalEntry[]> {
  if (isTauriRuntime()) {
    return invoke<JournalEntry[]>("get_journal", { limit });
  }
  return mockJournal.slice(0, limit);
}

export async function openInExplorer(path: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("open_in_explorer", { path });
  }
}

export async function getDefaultRoots(): Promise<string[]> {
  if (isTauriRuntime()) {
    return invoke<string[]>("default_roots");
  }
  return ["D:\\projects"];
}

export async function pickDirectory(): Promise<string | null> {
  if (isTauriRuntime()) {
    return invoke<string | null>("pick_directory");
  }
  return null;
}

export async function getRuntimeInfo(): Promise<RuntimeInfo> {
  if (isTauriRuntime()) {
    return invoke<RuntimeInfo>("get_runtime_info");
  }
  return {
    version: "1.0.0",
    user_profile: "C:\\Users\\Developer",
    os_arch: "x86_64",
    last_scan_ms: null,
  };
}

export async function openRecycleBin(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("open_recycle_bin");
  }
}

export async function openExternalUrl(url: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("open_external_url", { url });
  } else {
    window.open(url, "_blank", "noopener,noreferrer");
  }
}

export async function getLastScanDiff(): Promise<ScanDiff | null> {
  if (isTauriRuntime()) {
    return invoke<ScanDiff | null>("get_last_scan_diff");
  }
  return {
    prev_ts: Math.floor(Date.now() / 1000) - 86400 * 3,
    delta_reclaimable: 1_850_000_000,
    delta_guide: 4_200_000_000,
    top_risers: [
      {
        id: "vhdx:ubuntu-24-04",
        title: "WSL2 虚拟磁盘 · Ubuntu-24.04",
        kind: "virtual-disk",
        prev_bytes: 34_200_000_000,
        curr_bytes: 38_400_000_000,
        delta_bytes: 4_200_000_000,
      },
    ],
  };
}

export async function probeVhdxCompact(path: string): Promise<VhdxCompactProbe> {
  if (isTauriRuntime()) {
    return invoke<VhdxCompactProbe>("probe_vhdx_compact_cmd", { path });
  }
  return {
    path,
    exists: true,
    before_bytes: 38_400_000_000,
    has_optimize_vhd: false,
    wsl_running: ["Ubuntu-24.04"],
    docker_running: false,
    recommended_method: "diskpart",
  };
}

export async function runVhdxCompact(path: string): Promise<VhdxCompactResult> {
  if (isTauriRuntime()) {
    return invoke<VhdxCompactResult>("run_vhdx_compact_cmd", { path });
  }
  await new Promise((r) => setTimeout(r, 900));
  return {
    ok: true,
    method: "diskpart",
    before_bytes: 38_400_000_000,
    after_bytes: 29_100_000_000,
    freed_bytes: 9_300_000_000,
    message: "虚拟磁盘压缩完成（浏览器预览模拟），实际回收 8.7 GB",
    detail: "preview mock compact ok",
  };
}

export async function getCustomRulesPath(): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("get_custom_rules_path");
  }
  return "C:\\Users\\dev\\AppData\\Local\\Dustpan\\rules.toml";
}

export async function openCustomRulesFile(): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("open_custom_rules_file");
  }
  return "C:\\Users\\dev\\AppData\\Local\\Dustpan\\rules.toml";
}

export async function getCustomRulesDir(): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("get_custom_rules_dir");
  }
  return "C:\\Users\\dev\\AppData\\Local\\Dustpan\\rules.d";
}

export async function openCustomRulesDir(): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("open_custom_rules_dir");
  }
  return "C:\\Users\\dev\\AppData\\Local\\Dustpan\\rules.d";
}

let previewRulePacks: CustomRulePack[] = [
  {
    file_name: "rules.toml",
    path: "C:\\Users\\dev\\AppData\\Local\\Dustpan\\rules.toml",
    enabled: true,
    is_legacy_root: true,
    rule_count: 1,
    ready_count: 1,
    blocked_count: 0,
    total_bytes: 1_400_000_000,
    rules: [
      {
        id: "my-comfy-temp",
        label: "ComfyUI 临时输出缓存",
        resolved_path: "D:\\ComfyUI\\temp",
        status: "ready",
        detail: "安全通过 · 当前占用 1.3 GB",
        bytes: 1_400_000_000,
        source_file: "rules.toml",
      },
    ],
  },
  {
    file_name: "ai-tools.toml",
    path: "C:\\Users\\dev\\AppData\\Local\\Dustpan\\rules.d\\ai-tools.toml",
    enabled: true,
    is_legacy_root: false,
    rule_count: 1,
    ready_count: 1,
    blocked_count: 0,
    total_bytes: 620_000_000,
    rules: [
      {
        id: "openclaw-cache",
        label: "OpenClaw 沙箱缓存",
        resolved_path: "C:\\Users\\dev\\.openclaw\\cache",
        status: "ready",
        detail: "安全通过 · 当前占用 591 MB",
        bytes: 620_000_000,
        source_file: "rules.d/ai-tools.toml",
      },
    ],
  },
];

export async function listCustomRulePacks(): Promise<CustomRulePack[]> {
  if (isTauriRuntime()) {
    return invoke<CustomRulePack[]>("list_custom_rule_packs_cmd");
  }
  return previewRulePacks.map((p) => ({ ...p, rules: [...p.rules] }));
}

export async function importCustomRulePack(
  fileName: string,
  content: string
): Promise<CustomRulePack> {
  if (isTauriRuntime()) {
    return invoke<CustomRulePack>("import_custom_rule_pack_cmd", {
      fileName,
      content,
    });
  }
  if (!content.includes("[[rule]]")) {
    throw new Error("未在该 TOML 中解析到任何有效的 [[rule]] 规则项");
  }
  const safeName = fileName.endsWith(".toml") ? fileName : `${fileName}.toml`;
  const pack: CustomRulePack = {
    file_name: safeName,
    path: `C:\\Users\\dev\\AppData\\Local\\Dustpan\\rules.d\\${safeName}`,
    enabled: true,
    is_legacy_root: false,
    rule_count: 1,
    ready_count: 1,
    blocked_count: 0,
    total_bytes: 0,
    rules: [
      {
        id: safeName.replace(/\.toml$/, ""),
        label: `导入规则包 (${safeName})`,
        resolved_path: "D:\\Custom\\cache",
        status: "ready",
        detail: "安全通过 · 预览模拟",
        bytes: 0,
        source_file: `rules.d/${safeName}`,
      },
    ],
  };
  previewRulePacks = [
    ...previewRulePacks.filter((p) => p.file_name !== safeName),
    pack,
  ];
  return pack;
}

export async function toggleCustomRulePack(
  fileName: string,
  enable: boolean
): Promise<CustomRulePack> {
  if (isTauriRuntime()) {
    return invoke<CustomRulePack>("toggle_custom_rule_pack_cmd", {
      fileName,
      enable,
    });
  }
  const base = fileName.replace(/\.toml(\.disabled)?$/, ".toml");
  const nextName = enable ? base : `${base}.disabled`;
  let updated: CustomRulePack | null = null;
  previewRulePacks = previewRulePacks.map((p) => {
    const pBase = p.file_name.replace(/\.toml(\.disabled)?$/, ".toml");
    if (!p.is_legacy_root && pBase === base) {
      updated = {
        ...p,
        file_name: nextName,
        enabled: enable,
        path: `C:\\Users\\dev\\AppData\\Local\\Dustpan\\rules.d\\${nextName}`,
      };
      return updated;
    }
    return p;
  });
  if (!updated) throw new Error(`找不到规则包：${fileName}`);
  return updated;
}

export async function getScanHistory(limit = 14): Promise<SnapshotPoint[]> {
  if (isTauriRuntime()) {
    return invoke<SnapshotPoint[]>("get_scan_history", { limit });
  }
  const now = Math.floor(Date.now() / 1000);
  return [
    { ts: now - 86400 * 12, total_reclaimable: 8_200_000_000, total_guide_bytes: 31_000_000_000 },
    { ts: now - 86400 * 9, total_reclaimable: 10_400_000_000, total_guide_bytes: 33_500_000_000 },
    { ts: now - 86400 * 6, total_reclaimable: 7_100_000_000, total_guide_bytes: 34_200_000_000 },
    { ts: now - 86400 * 3, total_reclaimable: 11_300_000_000, total_guide_bytes: 36_800_000_000 },
    { ts: now, total_reclaimable: 13_150_000_000, total_guide_bytes: 38_400_000_000 },
  ];
}

export async function auditCustomRules(): Promise<CustomRuleAudit[]> {
  if (isTauriRuntime()) {
    return invoke<CustomRuleAudit[]>("audit_custom_rules_cmd");
  }
  return [
    {
      id: "my-comfy-temp",
      label: "ComfyUI 临时输出缓存",
      resolved_path: "D:\\ComfyUI\\temp",
      status: "ready",
      detail: "安全通过 · 当前占用 1.4 GB",
      bytes: 1_400_000_000,
    },
  ];
}

function compareSemver(a: string, b: string): number {
  const parse = (v: string) =>
    v
      .replace(/^v/i, "")
      .split(".")
      .map((part) => Number.parseInt(part, 10) || 0);
  const pa = parse(a);
  const pb = parse(b);
  const len = Math.max(pa.length, pb.length);
  for (let i = 0; i < len; i++) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
}

export async function subscribeUpdateProgress(
  onProgress: (p: UpdateProgressEvent) => void
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<UpdateProgressEvent>("update:progress", (e) => onProgress(e.payload));
}

interface RawUpdateCheckDto {
  has_update: boolean;
  current_version: string;
  latest_version: string;
  release_url: string;
  release_notes: string;
  published_at?: string | null;
  install_mode: string;
  asset_name?: string | null;
  asset_size?: number | null;
  download_url?: string | null;
  checksums_url?: string | null;
  lanzou_url: string;
  lanzou_code: string;
}

export async function checkLatestRelease(currentVersion: string): Promise<ReleaseCheckResult> {
  if (isTauriRuntime()) {
    const raw = await invoke<RawUpdateCheckDto>("check_update_cmd");
    return {
      hasUpdate: raw.has_update,
      currentVersion: raw.current_version,
      latestVersion: raw.latest_version,
      releaseUrl: raw.release_url,
      releaseNotes: raw.release_notes,
      publishedAt: raw.published_at ?? undefined,
      installMode: raw.install_mode,
      assetName: raw.asset_name ?? null,
      assetSize: raw.asset_size ?? null,
      downloadUrl: raw.download_url ?? null,
      checksumsUrl: raw.checksums_url ?? null,
      lanzouUrl: raw.lanzou_url,
      lanzouCode: raw.lanzou_code,
    };
  }
  const resp = await fetch(
    "https://api.github.com/repos/SparkforDream/dustpan/releases/latest",
    {
      headers: {
        Accept: "application/vnd.github+json",
      },
    }
  );
  if (!resp.ok) {
    throw new Error(`检查更新失败（HTTP ${resp.status}）`);
  }
  const data = (await resp.json()) as {
    tag_name?: string;
    html_url?: string;
    body?: string;
    published_at?: string;
  };
  const latestVersion = (data.tag_name ?? currentVersion).replace(/^v/i, "");
  const releaseUrl =
    data.html_url ?? "https://github.com/SparkforDream/dustpan/releases/latest";
  return {
    hasUpdate: compareSemver(latestVersion, currentVersion) > 0,
    currentVersion,
    latestVersion,
    releaseUrl,
    releaseNotes: data.body ?? "",
    publishedAt: data.published_at,
    installMode: "portable",
    lanzouUrl: "https://wwblz.lanzouu.com/b01i62h0hi",
    lanzouCode: "11",
  };
}

export async function downloadAndApplyUpdate(params: {
  version: string;
  assetName: string;
  downloadUrl: string;
  checksumsUrl: string;
  preferMirror: boolean;
}): Promise<UpdateApplyResult> {
  if (isTauriRuntime()) {
    return invoke<UpdateApplyResult>("download_and_apply_update_cmd", params);
  }
  throw new Error("浏览器预览模式不支持直接安装更新，请在桌面客户端中执行。");
}

export async function getVolumeUsage(): Promise<VolumeUsage[]> {
  if (!isTauriRuntime()) {
    const gib = 1024 ** 3;
    const cTotal = 476 * gib;
    const cFree = 64 * gib;
    const dTotal = 953 * gib;
    const dFree = 214 * gib;
    return [
      {
        drive: "C:",
        total_bytes: cTotal,
        free_bytes: cFree,
        used_bytes: cTotal - cFree,
        used_pct: Math.round(((cTotal - cFree) / cTotal) * 1000) / 10,
      },
      {
        drive: "D:",
        total_bytes: dTotal,
        free_bytes: dFree,
        used_bytes: dTotal - dFree,
        used_pct: Math.round(((dTotal - dFree) / dTotal) * 1000) / 10,
      },
    ];
  }
  return invoke<VolumeUsage[]>("get_volume_usage");
}

// ---------- v0.7 规则外大户透视 & 重复大文件 & Win32 占锁定位 ----------

export async function scanHeavyUncovered(
  root: string,
  coveredPaths: string[],
  excludePaths: string[],
  topN = 24,
  minMb = 10
): Promise<HeavyReport> {
  if (isTauriRuntime()) {
    return invoke<HeavyReport>("scan_heavy_uncovered_cmd", {
      root,
      coveredPaths,
      excludePaths,
      topN,
      minMb,
    });
  }
  const gib = 1024 ** 3;
  return {
    root: root || "D:\\projects",
    total_bytes: Math.round(14.8 * gib),
    excluded_covered_count: 14,
    skipped_cloud_files: 3,
    scanned_files: 18420,
    scanned_dirs: 612,
    truncated: false,
    tree: [
      {
        path: `${root}\\datasets-archive`,
        name: "datasets-archive",
        is_dir: true,
        bytes: Math.round(6.9 * gib),
        file_count: 42,
        share_pct: 46.6,
        children: [
          {
            path: `${root}\\datasets-archive\\vision-train.tar`,
            name: "vision-train.tar",
            is_dir: false,
            bytes: Math.round(4.7 * gib),
            file_count: 1,
            share_pct: 68.1,
            children: [],
          },
          {
            path: `${root}\\datasets-archive\\checkpoints`,
            name: "checkpoints",
            is_dir: true,
            bytes: Math.round(2.2 * gib),
            file_count: 18,
            share_pct: 31.9,
            children: [],
          },
        ],
      },
      {
        path: `${root}\\local-sqlite-dumps`,
        name: "local-sqlite-dumps",
        is_dir: true,
        bytes: Math.round(4.3 * gib),
        file_count: 9,
        share_pct: 29.1,
        children: [],
      },
      {
        path: `${root}\\video-exports-raw`,
        name: "video-exports-raw",
        is_dir: true,
        bytes: Math.round(2.4 * gib),
        file_count: 6,
        share_pct: 16.2,
        children: [],
      },
      {
        path: `${root}\\scratch-backups`,
        name: "scratch-backups",
        is_dir: true,
        bytes: Math.round(1.2 * gib),
        file_count: 124,
        share_pct: 8.1,
        children: [],
      },
    ],
    top_dirs: [
      {
        path: `${root}\\datasets-archive`,
        name: "datasets-archive",
        is_dir: true,
        bytes: Math.round(6.9 * gib),
        file_count: 42,
        share_pct: 46.6,
        children: [],
      },
      {
        path: `${root}\\local-sqlite-dumps`,
        name: "local-sqlite-dumps",
        is_dir: true,
        bytes: Math.round(4.3 * gib),
        file_count: 9,
        share_pct: 29.1,
        children: [],
      },
      {
        path: `${root}\\video-exports-raw`,
        name: "video-exports-raw",
        is_dir: true,
        bytes: Math.round(2.4 * gib),
        file_count: 6,
        share_pct: 16.2,
        children: [],
      },
    ],
    top_files: [
      {
        path: `${root}\\datasets-archive\\vision-train.tar`,
        name: "vision-train.tar",
        is_dir: false,
        bytes: Math.round(4.7 * gib),
        file_count: 1,
        share_pct: 31.8,
        children: [],
      },
      {
        path: `${root}\\local-sqlite-dumps\\telemetry.db`,
        name: "telemetry.db",
        is_dir: false,
        bytes: Math.round(3.1 * gib),
        file_count: 1,
        share_pct: 20.9,
        children: [],
      },
    ],
  };
}

export async function draftRulePackFromDir(
  dirPath: string,
  label?: string
): Promise<CustomRulePack> {
  if (isTauriRuntime()) {
    return invoke<CustomRulePack>("draft_rule_pack_from_dir_cmd", { dirPath, label });
  }
  const base = dirPath.split(/[\\/]/).filter(Boolean).pop() ?? "heavy-dir";
  const fileName = `heavy-${base.toLowerCase().replace(/[^a-z0-9]+/g, "-")}.toml`;
  return importCustomRulePack(
    fileName,
    `[[rule]]\nid = "${fileName.replace(/\.toml$/, "")}"\nlabel = "${label ?? base}"\npath = "${dirPath}"\n`
  );
}

export async function scanDuplicateFiles(
  roots: string[],
  excludePaths: string[],
  minMb = 32
): Promise<DuplicateReport> {
  if (isTauriRuntime()) {
    return invoke<DuplicateReport>("scan_duplicate_files_cmd", {
      roots,
      excludePaths,
      minMb,
    });
  }
  const gib = 1024 ** 3;
  const now = Math.floor(Date.now() / 1000);
  return {
    roots,
    min_bytes: minMb * 1024 * 1024,
    scanned_files: 9420,
    skipped_cloud_files: 4,
    phase1_candidates: 12,
    phase2_candidates: 4,
    total_wasted_bytes: Math.round(5.4 * gib),
    groups: [
      {
        id: "dup-9f2a8c1b4e7d",
        sha256: "9f2a8c1b4e7d00112233445566778899aabbccddeeff00112233445566778899",
        size_bytes: Math.round(4.1 * gib),
        wasted_bytes: Math.round(4.1 * gib),
        files: [
          { path: "D:\\models\\qwen2.5-7b-q4.gguf", mtime: now - 86400 * 2, is_recommended_keep: true },
          { path: "D:\\Downloads\\qwen2.5-7b-q4.gguf", mtime: now - 86400 * 21, is_recommended_keep: false },
        ],
      },
      {
        id: "dup-3c11d90a7b22",
        sha256: "3c11d90a7b2200112233445566778899aabbccddeeff00112233445566778899",
        size_bytes: Math.round(1.3 * gib),
        wasted_bytes: Math.round(1.3 * gib),
        files: [
          { path: "D:\\projects\\datasets\\corpus.zip", mtime: now - 86400 * 5, is_recommended_keep: true },
          { path: "D:\\projects\\archive\\corpus-backup.zip", mtime: now - 86400 * 40, is_recommended_keep: false },
        ],
      },
    ],
  };
}

export async function trashDuplicatePaths(paths: string[]): Promise<Outcome[]> {
  if (isTauriRuntime()) {
    return invoke<Outcome[]>("trash_duplicate_paths_cmd", { paths });
  }
  return paths.map((p) => ({
    item_id: p,
    label: p.split(/[\\/]/).pop() ?? p,
    action: "delete",
    status: "done",
    freed: 1_300_000_000,
    recycled: true,
    message: "预览模拟：已移入回收站",
  }));
}

export async function inspectFileLocks(path: string): Promise<FileLockProbe> {
  if (isTauriRuntime()) {
    return invoke<FileLockProbe>("inspect_file_locks_cmd", { path });
  }
  return {
    path,
    locking_processes: [],
    advice: "",
  };
}

// ---------- v0.8 回血成就 & 可选磁盘水位哨兵 ----------

export async function getReclaimStats(): Promise<ReclaimStats> {
  if (isTauriRuntime()) {
    return invoke<ReclaimStats>("get_reclaim_stats_cmd");
  }
  const gib = 1024 ** 3;
  const total = Math.round(28.4 * gib);
  return {
    total_freed_bytes: total,
    total_runs: 7,
    total_items_cleaned: 23,
    recycled_items: 21,
    first_cleanup_ts: Math.floor(Date.now() / 1000) - 86400 * 18,
    last_cleanup_ts: Math.floor(Date.now() / 1000) - 3600 * 4,
    by_category: [
      { category: "project-artifacts", freed_bytes: Math.round(14.2 * gib), item_count: 10 },
      { category: "dev-cache", freed_bytes: Math.round(8.6 * gib), item_count: 6 },
      { category: "agent-ide", freed_bytes: Math.round(4.1 * gib), item_count: 5 },
      { category: "duplicates", freed_bytes: Math.round(1.5 * gib), item_count: 2 },
    ],
    by_day: [
      { date: "2026-12-10", freed_bytes: Math.round(4.2 * gib), item_count: 4 },
      { date: "2026-12-14", freed_bytes: Math.round(8.7 * gib), item_count: 7 },
      { date: "2026-12-19", freed_bytes: Math.round(6.1 * gib), item_count: 5 },
      { date: "2026-12-24", freed_bytes: Math.round(9.4 * gib), item_count: 7 },
    ],
    milestones: [
      { id: "spark-1gb", threshold_bytes: gib, unlocked: true, progress_pct: 100 },
      { id: "hunter-10gb", threshold_bytes: 10 * gib, unlocked: true, progress_pct: 100 },
      { id: "savior-50gb", threshold_bytes: 50 * gib, unlocked: false, progress_pct: 56.8 },
      { id: "master-100gb", threshold_bytes: 100 * gib, unlocked: false, progress_pct: 28.4 },
    ],
  };
}

let mockSentinel: SentinelStatus = {
  config: { enabled: false, min_free_gb: 15, weekly_growth_gb: 10, watched_drives: [] },
  task_registered: false,
  task_name: "DustpanWeeklySentinel",
  state_path: "C:\\Users\\dev\\AppData\\Local\\Dustpan\\sentinel.json",
  last_check_ts: null,
  last_snapshots: [],
  last_alerts: [],
};

export async function getSentinelStatus(): Promise<SentinelStatus> {
  if (isTauriRuntime()) {
    return invoke<SentinelStatus>("get_sentinel_status_cmd");
  }
  return { ...mockSentinel, config: { ...mockSentinel.config } };
}

export async function configureSentinel(config: SentinelConfig): Promise<SentinelStatus> {
  if (isTauriRuntime()) {
    return invoke<SentinelStatus>("configure_sentinel_cmd", { config });
  }
  mockSentinel = { ...mockSentinel, config: { ...config }, task_registered: config.enabled };
  return { ...mockSentinel };
}

export async function runSentinelCheck(sendToast = false): Promise<SentinelCheckResult> {
  if (isTauriRuntime()) {
    return invoke<SentinelCheckResult>("run_sentinel_check_cmd", { sendToast });
  }
  const vols = await getVolumeUsage();
  const res: SentinelCheckResult = {
    checked_at: Math.floor(Date.now() / 1000),
    snapshots: vols,
    alerts: [],
    toast_sent: false,
    toast_error: null,
  };
  mockSentinel = { ...mockSentinel, last_check_ts: res.checked_at, last_snapshots: vols };
  return res;
}

// ---------- v0.9 内置规则覆写层 (dustpan-config/v1) ----------

let mockOverrides: OverridesSummary = {
  path: "C:\\Users\\dev\\AppData\\Local\\Dustpan\\overrides.toml",
  exists: false,
  config_version: "dustpan-config/v1",
  disabled_rules: [],
  rule_overrides: [],
  raw_content:
    'config_version = "dustpan-config/v1"\ndisabled_rules = []\n\n# [[rule_overrides]]\n# id = "rust-target"\n# stale_days = 14\n',
  warnings: [],
};

export async function getOverrides(): Promise<OverridesSummary> {
  if (isTauriRuntime()) {
    return invoke<OverridesSummary>("get_overrides_cmd");
  }
  return { ...mockOverrides };
}

export async function saveOverrides(content: string): Promise<OverridesSummary> {
  if (isTauriRuntime()) {
    return invoke<OverridesSummary>("save_overrides_cmd", { content });
  }
  mockOverrides = { ...mockOverrides, exists: true, raw_content: content };
  return { ...mockOverrides };
}

export async function openOverridesFile(): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("open_overrides_file_cmd");
  }
  return mockOverrides.path;
}

// ---------- v1.0 L2 只读插件中心 (plugin-api/v1) ----------

let mockPlugins: PluginSummary[] = [
  {
    id: "sample-stale-logs",
    name: "示例：过期日志扫描插件",
    version: "1.0.0",
    api_version: "plugin-api/v1",
    description: "演示 Dustpan plugin-api/v1 只读发现协议，发现扫描根下的归档日志目录。",
    author: "SparkforDream",
    command: "powershell",
    args: ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "discover.ps1"],
    timeout_ms: 5000,
    enabled: false,
    dir: "C:\\Users\\dev\\AppData\\Local\\Dustpan\\plugins\\sample-stale-logs",
    manifest_path: "C:\\Users\\dev\\AppData\\Local\\Dustpan\\plugins\\sample-stale-logs\\plugin.json",
    valid: true,
    error: null,
  },
];

export async function getPluginsDir(): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("get_plugins_dir_cmd");
  }
  return "C:\\Users\\dev\\AppData\\Local\\Dustpan\\plugins";
}

export async function openPluginsDir(): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("open_plugins_dir_cmd");
  }
  return "C:\\Users\\dev\\AppData\\Local\\Dustpan\\plugins";
}

export async function listPlugins(): Promise<PluginSummary[]> {
  if (isTauriRuntime()) {
    return invoke<PluginSummary[]>("list_plugins_cmd");
  }
  return mockPlugins.map((p) => ({ ...p }));
}

export async function togglePlugin(pluginId: string, enabled: boolean): Promise<PluginSummary> {
  if (isTauriRuntime()) {
    return invoke<PluginSummary>("toggle_plugin_cmd", { pluginId, enabled });
  }
  let found: PluginSummary | null = null;
  mockPlugins = mockPlugins.map((p) => {
    if (p.id === pluginId) {
      found = { ...p, enabled };
      return found;
    }
    return p;
  });
  if (!found) throw new Error(`Plugin not found: ${pluginId}`);
  return found;
}

export async function installPluginFromDir(srcDir: string): Promise<PluginSummary> {
  if (isTauriRuntime()) {
    return invoke<PluginSummary>("install_plugin_cmd", { srcDir });
  }
  const id = srcDir.split(/[\\/]/).filter(Boolean).pop() ?? "custom-plugin";
  const created: PluginSummary = {
    id,
    name: id,
    version: "1.0.0",
    api_version: "plugin-api/v1",
    description: "预览模拟导入的只读插件",
    author: "Local",
    command: "powershell",
    args: ["-File", "discover.ps1"],
    timeout_ms: 5000,
    enabled: false,
    dir: srcDir,
    manifest_path: `${srcDir}\\plugin.json`,
    valid: true,
    error: null,
  };
  mockPlugins = [...mockPlugins.filter((p) => p.id !== id), created];
  return created;
}

export async function testPlugin(pluginId: string, roots: string[]): Promise<PluginTestResult> {
  if (isTauriRuntime()) {
    return invoke<PluginTestResult>("test_plugin_cmd", { pluginId, roots });
  }
  return {
    audit: {
      id: pluginId,
      name: mockPlugins.find((p) => p.id === pluginId)?.name ?? pluginId,
      status: "ok",
      elapsed_ms: 142,
      accepted_items: 1,
      blocked_items: 0,
      detail: "发现 1 项（安全护栏拦截 0 项）",
    },
    item_count: 1,
    total_bytes: 256_000_000,
  };
}
