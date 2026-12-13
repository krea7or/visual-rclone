export type DaemonState = "stopped" | "starting" | "running" | "error";

export interface DaemonStatus {
  state: DaemonState;
  binary: string | null;
  version: string | null;
  configPath: string | null;
  error: string | null;
}

export interface Settings {
  rclonePath: string;
  configPath: string;
  extraFlags: string;
  closeToTray: boolean;
  notifyOnFinish: boolean;
  /** Explorer copies and moves: what to do with files that already exist in the destination. */
  explorerOnExisting: ExistingPolicy;
  explorerAskWhen: AskWhen;
}

/**
 * What to do with a file that already exists in the destination and is different:
 * overwrite it (rclone's default), never overwrite, only when the source is newer,
 * or leave it aside as a conflict for the user to decide ("ask").
 */
export type ExistingPolicy = "overwrite" | "skip" | "newer" | "ask";

/** With "ask": open the conflicts at the first one, or when the run finishes. */
export type AskWhen = "live" | "end";

/** What the job list shows about a run's conflicts. */
export interface ConflictInfo {
  total: number;
  pending: number;
  /** The search is still going on. */
  detecting: boolean;
  askWhen: AskWhen;
  /** Why the search could not finish, if it didn't. */
  error: string;
}

/** "keep" leaves the destination as it is (when moving, the file stays in the source). */
export type ConflictAction = "overwrite" | "keep" | "both";

export interface ConflictItem {
  path: string;
  reason: string;
  decision: ConflictAction | "";
}

export interface ConflictSet {
  uid: string;
  label: string;
  kind: string;
  origin: string;
  src: string;
  dst: string;
  logPath: string | null;
  askWhen: AskWhen;
  detecting: boolean;
  error: string;
  items: ConflictItem[];
}

/**
 * Why a file failed: "integrity" (hash or size did not match after the transfer),
 * "sharepoint" (an Office file that SharePoint rewrote on arrival), "changed" (modified while copied), "delete" (could not be deleted from the
 * destination)… and, from a comparison, "differ", "missing" and "unchecked".
 */
export type IssueCategory =
  | "integrity"
  | "sharepoint"
  | "changed"
  | "delete"
  | "permission"
  | "space"
  | "unsupported"
  | "notfound"
  | "network"
  | "differ"
  | "missing"
  | "unchecked"
  | "other";

/** "" pending, "fixing" (a retry or verification is running), "stale": a later run of the same task replaced it. */
export type IssueStatus = "" | "fixing" | "fixed" | "ignored" | "stale";

/** "retry" transfers again from the source; "verify" compares without changing anything. */
export type IssueAction = "retry" | "verify" | "ignore";

/** What the job list shows about a run's files with errors. */
export interface IssueInfo {
  total: number;
  pending: number;
  fixing: number;
  fixed: number;
  /** Errors not tied to one file. */
  general: number;
}

export interface IssueItem {
  path: string;
  category: IssueCategory;
  message: string;
  attempts: number;
  status: IssueStatus;
  note: string;
}

export interface IssueSet {
  uid: string;
  label: string;
  kind: string;
  origin: string;
  src: string;
  dst: string;
  logPath: string | null;
  general: string[];
  /** Files with errors beyond the ones listed. */
  more: number;
  items: IssueItem[];
}

export interface LogLine {
  seq: number;
  time: string;
  level: string;
  text: string;
}

export interface LocalRoot {
  label: string;
  path: string;
}

export interface RemoteSummary {
  name: string;
  type: string;
  provider: string | null;
  /** OneDrive for Business or a SharePoint library (not a personal OneDrive). */
  sharepoint?: boolean;
}

export interface TransferringFile {
  name: string;
  size: number;
  bytes: number;
  percentage: number;
  speed: number;
  speedAvg?: number;
  eta: number | null;
}

export interface CoreStats {
  bytes: number;
  totalBytes: number;
  speed: number;
  eta: number | null;
  errors: number;
  lastError?: string;
  transfers: number;
  totalTransfers: number;
  checks: number;
  totalChecks: number;
  /** Entries listed so far (a comparison's total grows while it lists). */
  listed?: number;
  deletes: number;
  renames: number;
  elapsedTime: number;
  transferring?: TransferringFile[];
}

export interface JobRecord {
  uid: string;
  jobid: number;
  label: string;
  kind: string;
  origin: string;
  taskId: string | null;
  src: string | null;
  dst: string | null;
  dryRun: boolean;
  /** Runs as its own rclone process (tasks). */
  process?: boolean;
  logPath?: string | null;
  /** A compare result can be fetched with job_result while the app stays open. */
  hasResult?: boolean;
  startedAt: number;
  endedAt: number | null;
  finished: boolean;
  success: boolean;
  error: string;
  stats: CoreStats | null;
  /** Files that already existed in the destination (policy "ask"). */
  conflicts?: ConflictInfo | null;
  /** Files that failed (or, in a comparison, differ). */
  issues?: IssueInfo | null;
  /** For a run that applies conflict decisions, or retries or verifies files: the run they came from. */
  parentUid?: string | null;
}

export interface JobsSummary {
  running: number;
  speed: number;
  bytes: number;
  totalBytes: number;
  eta: number | null;
}

export type TaskMode = "copy" | "sync" | "move" | "check";

export type LogLevel = "DEBUG" | "INFO" | "NOTICE" | "ERROR";

/** Where each run of a task writes its log. Empty dir/file mean the defaults. */
export interface TaskLog {
  dir: string;
  file: string;
  level: LogLevel;
  /** Seconds between progress blocks in the log while the task runs; 0 = only at the end. */
  progressEvery: number;
}

export interface TaskLocation {
  fs: string;
  path: string;
}

export interface LastRun {
  at: number;
  success: boolean;
  error: string;
  jobUid: string;
}

export type ScheduleKind = "interval" | "daily" | "weekly";

export interface Schedule {
  enabled: boolean;
  kind: ScheduleKind;
  everyMinutes: number;
  time: string;
  /** 0 = domingo … 6 = sábado */
  days: number[];
}

export interface Task {
  id: string;
  name: string;
  mode: TaskMode;
  src: TaskLocation;
  dst: TaskLocation;
  filters: string[];
  checksum: boolean;
  createEmptyDirs: boolean;
  /** Copy and move only. */
  onExisting: ExistingPolicy;
  askWhen: AskWhen;
  schedule: Schedule | null;
  lastRun: LastRun | null;
  /** Compare only: just check that everything in the source is in the destination. */
  oneWay: boolean;
  /**
   * Copy, sync and move: copy Office files in a second pass without checking their
   * size or hash, because SharePoint rewrites them on arrival. Missing in older tasks.
   */
  officeLenient?: boolean;
  log: TaskLog;
  lastTriggered?: number;
  nextRun?: number | null;
  /** Output only: full path of the log file. */
  logPath?: string | null;
}

export interface PreviewItem {
  path: string;
  size: number | null;
}

export interface Preview {
  copy: PreviewItem[];
  delete: PreviewItem[];
  move: PreviewItem[];
  copyCount: number;
  deleteCount: number;
  moveCount: number;
  copyBytes: number;
  deleteBytes: number;
  moveBytes: number;
  errors: string[];
  truncated: boolean;
}

export interface CompareItem {
  path: string;
  /** Why it differs or could not be checked, e.g. "md5 differ". */
  reason: string | null;
}

export interface CompareList {
  items: CompareItem[];
  count: number;
}

export interface CompareResult {
  oneWay: boolean;
  matchCount: number;
  missingOnDst: CompareList;
  missingOnSrc: CompareList;
  differ: CompareList;
  failed: CompareList;
  /** Office files that SharePoint rewrote: in both places, not counted as differences. */
  sharepoint?: CompareList;
  errors: string[];
  /** No hash in common between both sides: only sizes were compared. */
  sizeOnly: boolean;
}

export interface SavedMount {
  id: string;
  src: TaskLocation;
  mountPoint: string;
  mountType: string;
  cacheMode: "off" | "minimal" | "writes" | "full";
  readOnly: boolean;
  autoMount: boolean;
  active?: boolean;
}

export interface MountPrereqs {
  types: string[];
  autoType: string | null;
  fuseInstalled: boolean;
  os: string;
  message: string | null;
  link: string | null;
}
