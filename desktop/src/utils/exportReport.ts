import type { Report, RuntimeInfo, ScanDiff } from "../types";
import {
  collectCoveredIds,
  computeReportStats,
  formatBytes,
  formatDuration,
  tierMeta,
} from "./format";

export function scrubPrivatePath(raw: string, userProfile?: string): string {
  let out = raw;
  if (userProfile) {
    const escaped = userProfile.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    out = out.replace(new RegExp(escaped, "gi"), "<USERPROFILE>");
    const user = userProfile.split(/[\\/]/).filter(Boolean).pop();
    if (user && user.length >= 2) {
      const escUser = user.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      out = out.replace(new RegExp(`\\\\Users\\\\${escUser}`, "gi"), "\\Users\\<USER>");
    }
  }
  out = out.replace(/[A-Za-z]:\\Users\\[^\\/\s"']+/gi, "<USERPROFILE>");
  return out;
}

export function buildSanitizedAuditMarkdown(
  report: Report,
  runtimeInfo: RuntimeInfo | null,
  scanDiff: ScanDiff | null,
  lastScanMs: number | null
): string {
  const stats = computeReportStats(report, new Set());
  const covered = collectCoveredIds(report);
  const profile = runtimeInfo?.user_profile;
  const nowStr = new Date().toISOString().slice(0, 19).replace("T", " ");

  const lines: string[] = [
    `# Dustpan 磁盘语义体检报告（脱敏）`,
    ``,
    `> 生成时间：${nowStr} · 版本：v${runtimeInfo?.version ?? "0.5.0"} · 扫描耗时：${formatDuration(lastScanMs) || "N/A"}`,
    ``,
    `## 1. 空间总览`,
    ``,
    `| 指标 | 数值 |`,
    `| :--- | :--- |`,
    `| 可安全预选释放 | ${formatBytes(stats.preselectedBytes)} |`,
    `| 需手动确认释放 | ${formatBytes(stats.userDecisionBytes)} |`,
    `| 可释放总计 | ${formatBytes(stats.totalReclaimable)} |`,
    `| 仅指引虚拟盘/大项占用 | ${formatBytes(stats.guideBytes)} |`,
    `| 扫描规模 | ${report.scanned_dirs.toLocaleString()} 目录 / ${report.scanned_files.toLocaleString()} 文件 |`,
  ];

  if (scanDiff && scanDiff.prev_ts != null && scanDiff.delta_reclaimable !== 0) {
    const sign = scanDiff.delta_reclaimable > 0 ? "+" : "-";
    lines.push(
      `| 较上次扫描变化 | ${sign}${formatBytes(Math.abs(scanDiff.delta_reclaimable))} |`
    );
  }

  lines.push(``, `## 2. 主要空间占用明细（Top 20）`, ``);
  lines.push(`| 归属对象 | 清理项 | 规则 | 体积 | 安全等级 |`);
  lines.push(`| :--- | :--- | :--- | :--- | :--- |`);

  const flatRows: Array<{
    thingTitle: string;
    label: string;
    ruleId: string;
    size: number;
    tierLabel: string;
  }> = [];

  for (const t of report.things) {
    for (const it of t.items) {
      if (covered.has(it.id)) continue;
      const size = it.tier === "guide" ? it.bytes : it.estimate;
      flatRows.push({
        thingTitle: scrubPrivatePath(t.title, profile),
        label: scrubPrivatePath(it.label, profile),
        ruleId: it.rule_id,
        size,
        tierLabel: tierMeta(it.tier).label,
      });
    }
  }

  flatRows.sort((a, b) => b.size - a.size);
  for (const row of flatRows.slice(0, 20)) {
    lines.push(
      `| ${row.thingTitle.replace(/\|/g, "/")} | ${row.label.replace(/\|/g, "/")} | \`${row.ruleId}\` | ${formatBytes(row.size)} | ${row.tierLabel} |`
    );
  }

  lines.push(
    ``,
    `---`,
    `_本报告由 Dustpan 本地生成，所有个人用户目录路径已自动脱敏。_`
  );
  return lines.join("\n");
}

export function downloadMarkdownFile(filename: string, content: string): void {
  const blob = new Blob([content], { type: "text/markdown;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  setTimeout(() => URL.revokeObjectURL(url), 500);
}
