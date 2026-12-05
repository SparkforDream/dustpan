import type { NavSection, ReclaimItem, Report, Thing, ThingKind, Tier } from "../types";

export function formatBytes(bytes: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  if (!Number.isFinite(bytes) || bytes < 1024) {
    return `${Math.max(0, Math.round(bytes || 0))} B`;
  }
  let v = bytes;
  let u = 0;
  while (v >= 1024 && u < units.length - 1) {
    v /= 1024;
    u += 1;
  }
  return v >= 100 ? `${v.toFixed(0)} ${units[u]}` : `${v.toFixed(1)} ${units[u]}`;
}

export function sectionForKind(kind: ThingKind): NavSection {
  switch (kind) {
    case "project":
      return "projects";
    case "agent-data":
      return "agent";
    case "system":
    case "app-data":
    case "large-file":
      return "temp";
    case "dev-cache":
      return "caches";
    case "virtual-disk":
      return "vhdx";
    case "media":
    case "model":
      return "media";
    case "git-worktree":
      return "worktrees";
    case "browser":
      return "browser";
  }
}

export function tierMeta(tier: Tier): { label: string; tone: "blue" | "green" | "amber" | "rose" | "neutral" } {
  switch (tier) {
    case "lossless":
      return { label: "无损", tone: "green" };
    case "regenerable":
      return { label: "可重建", tone: "blue" };
    case "yours":
      return { label: "个人文件", tone: "amber" };
    case "guide":
      return { label: "仅查看", tone: "neutral" };
    case "erase":
      return { label: "彻底清除", tone: "rose" };
  }
}

export function isExecutableItem(item: ReclaimItem): boolean {
  return item.tier !== "guide" && item.action.kind !== "guide";
}

export function collectCoveredIds(report: Report, onlyIds?: Set<string>): Set<string> {
  const covered = new Set<string>();
  for (const t of report.things) {
    for (const it of t.items) {
      if (it.covers.length === 0) continue;
      if (!onlyIds || onlyIds.has(it.id)) {
        for (const c of it.covers) covered.add(c);
      }
    }
  }
  return covered;
}

export function computeReportStats(report: Report, selectedIds: Set<string>) {
  const allCovered = collectCoveredIds(report);
  const selectedCovered = collectCoveredIds(report, selectedIds);

  let totalReclaimable = 0;
  let preselectedBytes = 0;
  let selectedBytes = 0;
  let selectedCount = 0;
  let guideBytes = 0;
  let userDecisionBytes = 0;
  let sharedTrappedHintCount = 0;

  for (const t of report.things) {
    for (const it of t.items) {
      if (it.warnings.some((w) => w.includes("硬链接") || w.includes("共享"))) {
        sharedTrappedHintCount += 1;
      }
      if (it.tier === "guide") {
        guideBytes += it.bytes;
        continue;
      }
      if (!allCovered.has(it.id)) {
        totalReclaimable += it.estimate;
        if (it.preselected) {
          preselectedBytes += it.estimate;
        } else {
          userDecisionBytes += it.estimate;
        }
      }
      if (selectedIds.has(it.id) && !selectedCovered.has(it.id)) {
        selectedBytes += it.estimate;
        selectedCount += 1;
      }
    }
  }

  return {
    totalReclaimable,
    preselectedBytes,
    selectedBytes,
    selectedCount,
    guideBytes,
    userDecisionBytes,
    sharedTrappedHintCount,
  };
}

export function thingReclaimable(thing: Thing, covered: Set<string>): number {
  return thing.items
    .filter((it) => it.tier !== "guide" && !covered.has(it.id))
    .reduce((acc, it) => acc + it.estimate, 0);
}

export function formatAge(days: number | null): string {
  if (days == null || !Number.isFinite(days)) return "时间未知";
  if (days < 1) return "今天活跃";
  if (days < 30) return `${Math.round(days)} 天前`;
  return `沉睡 ${Math.round(days)} 天`;
}

export function formatTimestamp(tsSec: number): string {
  const d = new Date(tsSec * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function formatDuration(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms) || ms <= 0) return "";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(2)} s`;
}

export function tierSortOrder(tier: Tier): number {
  switch (tier) {
    case "lossless":
      return 0;
    case "regenerable":
      return 1;
    case "yours":
      return 2;
    case "guide":
      return 3;
    case "erase":
      return 4;
  }
}
