import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { PREVIEW_JOURNAL, PREVIEW_REPORT } from "../data/demoReport";
import type {
  CustomRuleAudit,
  JournalEntry,
  Outcome,
  PlanItemPreview,
  PlanPreview,
  ReleaseCheckResult,
  Report,
  RuntimeInfo,
  ScanDiff,
  ScanProgress,
  ScanRequest,
  SnapshotPoint,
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
    version: "0.5.0",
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

export async function checkLatestRelease(currentVersion: string): Promise<ReleaseCheckResult> {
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
    publishedAt: data.published_at,
  };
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
