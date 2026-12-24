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
  schema_version?: string;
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
  releaseNotes?: string;
  publishedAt?: string;
  installMode?: "installer" | "portable" | string;
  assetName?: string | null;
  assetSize?: number | null;
  downloadUrl?: string | null;
  checksumsUrl?: string | null;
  lanzouUrl?: string;
  lanzouCode?: string;
}

export interface UpdateProgressEvent {
  stage: string;
  downloaded_bytes: number;
  total_bytes: number;
  pct: number;
  message: string;
}

export interface UpdateApplyResult {
  ok: boolean;
  install_mode: string;
  verified_sha256: string;
  downloaded_path: string;
  will_restart: boolean;
  message: string;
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
  source_file?: string;
}

export interface CustomRulePack {
  file_name: string;
  path: string;
  enabled: boolean;
  is_legacy_root: boolean;
  rule_count: number;
  ready_count: number;
  blocked_count: number;
  total_bytes: number;
  rules: CustomRuleAudit[];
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

export interface LockingProcess {
  pid: number;
  name: string;
  app_type: string;
  service_name?: string | null;
  sample_path: string;
}

export interface FileLockProbe {
  path: string;
  locking_processes: LockingProcess[];
  advice: string;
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
  locking_processes?: LockingProcess[];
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
  | "heavy"
  | "duplicates"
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

export interface HeavyNode {
  path: string;
  name: string;
  is_dir: boolean;
  bytes: number;
  file_count: number;
  share_pct: number;
  children: HeavyNode[];
}

export interface HeavyReport {
  root: string;
  total_bytes: number;
  excluded_covered_count: number;
  skipped_cloud_files: number;
  scanned_files: number;
  scanned_dirs: number;
  truncated: boolean;
  tree: HeavyNode[];
  top_dirs: HeavyNode[];
  top_files: HeavyNode[];
}

export interface DuplicateFile {
  path: string;
  mtime: number;
  is_recommended_keep: boolean;
}

export interface DuplicateGroup {
  id: string;
  sha256: string;
  size_bytes: number;
  wasted_bytes: number;
  files: DuplicateFile[];
}

export interface DuplicateReport {
  roots: string[];
  min_bytes: number;
  scanned_files: number;
  skipped_cloud_files: number;
  phase1_candidates: number;
  phase2_candidates: number;
  total_wasted_bytes: number;
  groups: DuplicateGroup[];
}

export interface CategoryStat {
  category: string;
  freed_bytes: number;
  item_count: number;
}

export interface DailyStat {
  date: string;
  freed_bytes: number;
  item_count: number;
}

export interface Milestone {
  id: string;
  threshold_bytes: number;
  unlocked: boolean;
  progress_pct: number;
}

export interface ReclaimStats {
  total_freed_bytes: number;
  total_runs: number;
  total_items_cleaned: number;
  recycled_items: number;
  first_cleanup_ts: number | null;
  last_cleanup_ts: number | null;
  by_category: CategoryStat[];
  by_day: DailyStat[];
  milestones: Milestone[];
}

export interface SentinelConfig {
  enabled: boolean;
  min_free_gb: number;
  weekly_growth_gb: number;
  watched_drives: string[];
}

export interface DriveSnapshot {
  drive: string;
  total_bytes: number;
  free_bytes: number;
  used_bytes: number;
  used_pct: number;
}

export interface SentinelAlert {
  drive: string;
  kind: string;
  detail: string;
  free_gb: number;
  growth_gb?: number | null;
}

export interface SentinelCheckResult {
  checked_at: number;
  snapshots: DriveSnapshot[];
  alerts: SentinelAlert[];
  toast_sent: boolean;
  toast_error?: string | null;
}

export interface SentinelStatus {
  config: SentinelConfig;
  task_registered: boolean;
  task_name: string;
  state_path: string;
  last_check_ts: number | null;
  last_snapshots: DriveSnapshot[];
  last_alerts: SentinelAlert[];
}

export interface RuleOverride {
  id: string;
  disabled: boolean;
  stale_days?: number | null;
  force_unselected: boolean;
  extra_paths: string[];
}

export interface OverridesSummary {
  path: string;
  exists: boolean;
  config_version: string;
  disabled_rules: string[];
  rule_overrides: RuleOverride[];
  raw_content: string;
  warnings: string[];
}

export interface PluginSummary {
  id: string;
  name: string;
  version: string;
  api_version: string;
  description: string;
  author: string;
  command: string;
  args: string[];
  timeout_ms: number;
  enabled: boolean;
  dir: string;
  manifest_path: string;
  valid: boolean;
  error?: string | null;
}

export interface PluginRunAudit {
  id: string;
  name: string;
  status: string;
  elapsed_ms: number;
  accepted_items: number;
  blocked_items: number;
  detail: string;
}

export interface PluginTestResult {
  audit: PluginRunAudit;
  item_count: number;
  total_bytes: number;
}

export interface ExportedConfig {
  schema: "dustpan-config/v1";
  exported_at: string;
  theme: ColorSchemePref;
  scan_req: ScanRequest;
  custom_presets: ScanPreset[];
}
