export type ThingKind =
  | "project"
  | "dev-cache"
  | "agent-data"
  | "git-worktree"
  | "media"
  | "app-data"
  | "model"
  | "system"
  | "large-file"
  | "virtual-disk"
  | "browser";

export type Tier = "lossless" | "regenerable" | "yours" | "guide" | "erase";

export type Confidence = "low" | "medium" | "high";

export type Action =
  | { kind: "delete"; paths: string[] }
  | { kind: "command"; argv: string[]; cwd: string | null; targets: string[] }
  | { kind: "git-worktree-remove"; path: string; force: boolean }
  | { kind: "git-branch-delete"; branch: string }
  | { kind: "compound"; members: string[] }
  | { kind: "erase"; db: string; statements: string[] }
  | { kind: "guide" };

export interface ReclaimItem {
  id: string;
  label: string;
  tier: Tier;
  bytes: number;
  estimate: number;
  estimate_is_lower_bound?: boolean;
  path: string | null;
  action: Action;
  restore: string | null;
  reason: string;
  preselected: boolean;
  confidence: Confidence;
  rule_id: string;
  warnings: string[];
  covers: string[];
}

export interface Thing {
  id: string;
  kind: ThingKind;
  title: string;
  path: string;
  bytes: number;
  last_active: string | null;
  activity_source: string;
  age_days: number | null;
  detail: string | null;
  markers: string[];
  items: ReclaimItem[];
}

export interface Issue {
  code: string;
  path: string;
  detail: string;
}

export interface Report {
  schema: string;
  as_of: string;
  roots: string[];
  scanned_files: number;
  scanned_dirs: number;
  issues: Issue[];
  things: Thing[];
}

export interface ScanRequest {
  roots: string[];
  include_caches: boolean;
  include_models: boolean;
  include_frames: boolean;
  include_browser: boolean;
  include_worktrees: boolean;
  include_temp: boolean;
  include_vhdx: boolean;
  include_agent_home: boolean;
  combo_min_gain: number;
  exclude_paths: string[];
  custom_model_dirs: string[];
}

export interface RuntimeInfo {
  version: string;
  user_profile: string;
  os_arch: string;
  last_scan_ms: number | null;
}

export interface ReleaseCheckResult {
  hasUpdate: boolean;
  currentVersion: string;
  latestVersion: string;
  releaseUrl: string;
  publishedAt?: string;
}

export interface RiserItem {
  id: string;
  title: string;
  kind: ThingKind;
  prev_bytes: number;
  curr_bytes: number;
  delta_bytes: number;
}

export interface ScanDiff {
  prev_ts: number | null;
  delta_reclaimable: number;
  delta_guide: number;
  top_risers: RiserItem[];
}

export interface SnapshotPoint {
  ts: number;
  total_reclaimable: number;
  total_guide_bytes: number;
}

export interface CustomRuleAudit {
  id: string;
  label: string;
  resolved_path: string;
  status: "ready" | "missing" | "blocked";
  detail: string;
  bytes: number;
}

export interface VhdxCompactProbe {
  path: string;
  exists: boolean;
  before_bytes: number;
  has_optimize_vhd: boolean;
  wsl_running: string[];
  docker_running: boolean;
  recommended_method: "optimize-vhd" | "diskpart" | string;
}

export interface VhdxCompactResult {
  ok: boolean;
  method: string;
  before_bytes: number;
  after_bytes: number;
  freed_bytes: number;
  message: string;
  detail: string;
}

export interface ScanPreset {
  id: string;
  name: string;
  builtin?: boolean;
  roots: string[];
  include_caches: boolean;
  include_models: boolean;
  include_frames: boolean;
  include_browser: boolean;
  include_worktrees: boolean;
  include_temp: boolean;
  include_vhdx: boolean;
  include_agent_home: boolean;
}

export interface ScanProgress {
  stage: string;
  message: string;
  done_steps: number;
  total_steps: number;
  start_pct: number;
  end_pct: number;
}

export interface PlanItemPreview {
  id: string;
  label: string;
  tier: number;
  estimate: number;
  action_kind: string;
  paths: string[];
  argv: string[];
  members: string[];
  covered_by_combo: boolean;
  restore: string | null;
}

export interface Outcome {
  item_id: string;
  label: string;
  action: string;
  status: "done" | "skipped" | "failed";
  freed: number;
  message: string;
  detail?: string;
  recycled?: boolean | null;
  git_ref?: string;
}

export interface PlanPreview {
  digest: string;
  created_at: number;
  max_age_hours: number;
  items: PlanItemPreview[];
  dry_outcomes: Outcome[];
  total_estimate: number;
}

export interface JournalEntry {
  ts: number;
  action: string;
  item_id: string;
  label: string;
  status: string;
  paths: string[];
  argv: string[];
  freed: number;
  restore: string | null;
  plan_digest: string;
  git_ref: string;
  recycled: boolean | null;
  message: string;
}

export type NavSection =
  | "overview"
  | "projects"
  | "agent"
  | "temp"
  | "caches"
  | "vhdx"
  | "media"
  | "worktrees"
  | "browser"
  | "journal"
  | "settings";

export type ColorSchemePref = "system" | "light" | "dark";

export interface VolumeUsage {
  drive: string;
  total_bytes: number;
  free_bytes: number;
  used_bytes: number;
  used_pct: number;
}

export interface ExportedConfig {
  schema: "dustpan-config/v1";
  exported_at: string;
  theme: ColorSchemePref;
  scan_req: ScanRequest;
  custom_presets: ScanPreset[];
}
