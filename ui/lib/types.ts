export type Role = "user" | "assistant" | "tool";

export interface ToolCall {
  id: string;
  name: string;
  args: unknown;
}

export interface ChatMessage {
  role: Role;
  content: string;
  tool_calls?: ToolCall[];
  tool_call_id?: string | null;
  tool_name?: string | null;
}

export interface Session {
  id: string;
  title: string;
  created_at: number;
  last_active_at: number;
  summary: string | null;
  pending_tool: string | null;
}

export interface Approval {
  id: string;
  session_id: string;
  run_id: string;
  tool: string;
  args: unknown;
  status: string;
  decided_at: number | null;
  created_at: number;
}

export interface Run {
  id: string;
  session_id: string;
  trigger: string;
  status: string;
  outcome: string | null;
  started_at: number;
  ended_at: number | null;
  model_calls: number;
  steps_count: number;
  error: string | null;
}

export interface Step {
  id: number;
  run_id: string;
  seq: number;
  kind: string;
  name: string;
  input: string | null;
  output: string | null;
  outcome: string | null;
  duration_ms: number;
  created_at: number;
}

export interface RunDetail {
  run: Run;
  steps: Step[];
}

export interface OutboxItem {
  id: number;
  run_id: string | null;
  session_id: string;
  body: string;
  status: string;
  created_at: number;
  delivered_at: number | null;
  feedback: "acted" | "dismissed" | null;
  feedback_at: number | null;
  feedback_by: string | null;
}

export interface EvalsSummary {
  runs: {
    total: number; done: number; messaged: number; quiet: number; deferred: number;
    failed: number; aborted: number; avg_model_calls: number; avg_steps: number;
  };
  tools: { calls: number; errors: number; denied: number; error_rate: number };
  approvals: { pending: number; approved: number; denied: number; approval_rate: number };
  feedback: { delivered: number; acted: number; dismissed: number; unrated: number; acted_on_ratio: number };
  cost: { input_tokens: number; output_tokens: number; usd_total: number; usd_per_run: number };
  memory: { files: number; versions: number };
  goals: { active: number; on_track: number; off_track: number };
}

export interface Timer {
  id: string;
  kind: string;
  action: string;
  prompt: string;
  session_id: string | null;
  fire_at: number;
  cron: string | null;
  status: string;
  seeded: boolean;
  created_by_run: string | null;
  created_at: number;
  last_fired_at: number | null;
}

export interface MemoryMeta {
  path: string;
  version: number;
  updated_at: number;
  bytes: number;
}

export interface MemoryFile {
  path: string;
  content: string;
  version: number;
  updated_at: number;
  updated_by_run: string | null;
}

export interface MemoryVersion {
  path: string;
  version: number;
  content: string;
  run_id: string | null;
  created_at: number;
}

export interface NoteMeta {
  name: string;
  updated_at: number;
}

export interface Note {
  name: string;
  content: string;
}

export interface EventRow {
  id: number;
  source: string;
  kind: string;
  session_id: string | null;
  priority: number;
  payload: unknown;
  status: string;
  attempts: number;
  run_id: string | null;
  created_at: number;
  claimed_at: number | null;
}

export interface Reminder {
  id: number;
  commitment: string;
  note: string;
  sent_at: number;
}

export interface ControlState {
  kill_switch: boolean;
  clock: { now_ms: number; scale: number };
  policy: unknown;
  provider: string;
  budgets: { model_calls_last_hour: number };
}

export interface Metrics {
  runs_total: number;
  runs_messaged: number;
  runs_quiet: number;
  runs_deferred: number;
  runs_failed: number;
  runs_aborted: number;
  messages_delivered: number;
  approvals_pending: number;
  approvals_decided: number;
  events_pending: number;
  events_failed: number;
  timers_active: number;
}

export interface SessionDetail {
  session: Session;
  messages: ChatMessage[];
  pending_approval: Approval | null;
  active_run: Run | null;
}

export interface GoalSnapshot {
  id: number;
  goal_id: string;
  value: number;
  evidence: string | null;
  taken_at: number;
  run_id: string | null;
  note: string | null;
}

export interface GoalRow {
  id: string;
  title: string;
  description: string | null;
  metric_key: string;
  target: number;
  comparison: "gte" | "lte";
  horizon: string | null;
  status: string;
  created_at: number;
  updated_at: number;
  current: number;
  on_track: boolean;
  latest_snapshot: GoalSnapshot | null;
}

export interface GoalMetricDef {
  key: string;
  description: string;
  unit: string;
  default_comparison: "gte" | "lte";
}

export interface GoalsResponse {
  goals: GoalRow[];
  available_metrics: GoalMetricDef[];
}

export interface GoalDetail {
  goal: GoalRow;
  current: number;
  on_track: boolean;
  latest_snapshot: GoalSnapshot | null;
  snapshots: GoalSnapshot[];
}

// ---- News watcher ----
export interface Source {
  id: string;
  name: string;
  url: string;
  feed_url: string | null;
  kind: string;
  category: string | null;
  enabled: number;
  fetch_interval_minutes: number;
  max_items: number;
  item_selector: string | null;
  include_pattern: string | null;
  last_polled_at: number | null;
  last_status: string;
  last_error: string | null;
  last_new_count: number;
  seeded: number;
  created_at: number;
  updated_at: number;
  unread: number;
  item_count: number;
  new_24h: number;
}

export interface SourceInput {
  name?: string;
  url?: string;
  kind?: string;
  category?: string;
  fetch_interval_minutes?: number;
  max_items?: number;
  item_selector?: string;
  include_pattern?: string;
  enabled?: boolean;
}

export interface NewsItemView {
  id: number;
  source_id: string;
  source_name: string;
  source_kind?: string;
  url: string;
  title: string;
  summary: string | null;
  author: string | null;
  published_at: number | null;
  first_seen_at: number;
  read_at: number | null;
}

export interface ItemsResponse {
  items: NewsItemView[];
  unread_total: number;
}

export interface NewsSettings {
  digest_time: string;
  tz_offset_minutes: number;
  top_n: number;
  interests: string;
}

export interface DigestMeta {
  id: string;
  digest_date: string;
  window_start: number;
  window_end: number;
  headline: string;
  generated_by: string;
  fallback_reason: string | null;
  content_hash: string;
  item_count: number;
  model: string | null;
  run_id: string | null;
  outbox_id: number | null;
  created_at: number;
  updated_at: number;
}

export interface DigestDetail extends DigestMeta {
  markdown: string;
}

export interface PollOutcome {
  source_id: string;
  status: string;
  new_items: number;
  error: string | null;
}

export interface AuditEntry {
  id: number;
  at: number;
  actor: string;
  action: string;
  target: string;
  detail: string | null;
  request_id: string | null;
}

export interface ReadyInfo {
  ok: boolean;
  schema_version: number;
}
