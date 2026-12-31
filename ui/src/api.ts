// Typed client for the aspen node REST API (docs/API.md). All paths are
// relative, so the same bundle works via the vite dev proxy and when served
// by the node itself.

/** GET /api/mesh/people (PROPOSALS-2026-12-I Part 2 §5.1). */
export interface MeshPeople {
  upgraded: boolean;
  root_here?: boolean;
  people: { id: string; name: string; handle: string; owner: boolean }[];
  /** The people of each project that isn't on this node's own mesh, and
   *  who `operator` is there: nobody in an organization; absent from older nodes. */
  projects?: { id: string; people: { id: string; name: string }[]; operator: "you" | "owner" | null }[];
  consoles: {
    name: string;
    person: string;
    person_name: string | null;
    serial: string;
    not_after: number;
    revoked: boolean;
    linked: boolean;
    last_up: number | null;
  }[];
  notice_serial?: number | null;
  min_cert?: number;
  my_cert_version?: number | null;
  without_part2: string[];
  /** Nodes that don't sync project by project yet (Proposal J); absent from older nodes. */
  without_sync2?: string[];
}

export interface NodeInfo {
  node: string;
  version: string;
  /** Build stamp of the daemon serving the API. */
  sha?: string;
  built?: string;
  /** Where the daemon listens, and whether that is loopback only (then no
   *  other machine can dial this node). `hostname` is the OS hostname —
   *  the first guess for a dial URL other machines can use. */
  listen?: string;
  loopback_only?: boolean;
  hostname?: string;
  /** The owner's name, shown where the console used to say "operator". */
  owner_name?: string;
  /** Servicing summary (GET /api/update has the rest). */
  update_available?: string | null;
  update_skipped?: boolean;
  withdrawn?: boolean;
  service_state?: "ready" | "draining" | "updating" | "evacuating";
  service_detail?: string | null;
  started_at?: number;
  /** The harnesses this node can run sessions on (HARNESSES.md). */
  harnesses?: HarnessInfo[];
  /** Auto-start at login (PROPOSALS-2026-09-C.md §3). */
  autostart?: AutostartInfo;
}

/** GET /api/node/autostart — as the node sees it (files only; the CLI's
 *  `autostart status` asks the platform). */
export interface AutostartInfo {
  supported: boolean;
  kind?: "systemd" | "launchd" | "schtasks" | string | null;
  enabled: boolean;
  unit?: string | null;
  path?: string | null;
  /** The running daemon was started by the supervisor. */
  supervised: boolean;
  supervisor?: string | null;
}

/** One session with hits, from GET /api/search. */
export interface SearchSession {
  node: string;
  session_id: string;
  repo: string;
  repo_handle: string;
  /** The agent that owns the session (local key on its node), if any. */
  agent: string | null;
  harness?: Harness;
  title: string | null;
  modified: number;
  replica: boolean;
  home: string;
  hits: SearchHit[];
}

export interface SearchHit {
  uuid: string | null;
  role: "user" | "assistant" | null;
  timestamp?: string | null;
  snippet: { before: string; match: string; after: string };
}

/** What a search result is (PROPOSALS-2026-12-I §I1). */
export type IndexKind = "transcript" | "file" | "brief" | "decision" | "memory" | "work" | "message";

/** One ranked result from the index, any kind. */
export interface IndexHit {
  kind: IndexKind;
  title: string;
  snippet: { before: string; match: string; after: string };
  /** The project's id, for a project's rows. */
  project?: string | null;
  project_name?: string | null;
  agent?: string | null;
  /** Where in the source: an item's uuid, a work item's id, a file's first line, a note's key. */
  place: string;
  at: number;
  /** bm25: lower is better. */
  rank: number;
  /** The node that answered. */
  node: string;
  extra: {
    session_id?: string;
    repo?: string;
    repo_handle?: string;
    harness?: Harness;
    replica?: boolean;
    home?: string;
    role?: "user" | "assistant" | null;
    timestamp?: string | null;
    title?: string | null;
    path?: string;
    status?: string;
    thread?: string | null;
  } | null;
}

export interface SearchResult {
  q: string;
  /** Every kind, best first (nodes before the index answer sessions only). */
  results?: IndexHit[];
  /** Whether each node answered from its index (false: still building it, so transcripts only). */
  indexed?: { node: string; indexed: boolean }[];
  /** This node's mesh identity — what `node` on each session is compared against. */
  self: string;
  sessions: SearchSession[];
  scanned: number;
  nodes: string[];
  nodes_failed: string[];
  took_ms: number;
  /** A streamed search (`stream=1`): its job, polled as nodes answer. */
  job?: string;
  /** Nodes asked that haven't answered yet (streamed search). */
  pending?: string[];
  /** Whether every node asked has answered or timed out (streamed search). */
  done?: boolean;
}

export type Harness = "claude" | "codex" | "agy";

/** What a harness can do; every flag gates a control (HARNESSES.md §1). */
export interface HarnessCapabilities {
  streaming: boolean;
  interrupt: boolean;
  mid_turn_inject: boolean;
  permission_callback: boolean;
  in_process_mcp: boolean;
  resume: boolean;
  fork?: boolean;
  set_model?: boolean;
  set_mode?: boolean;
  context_usage?: boolean;
  reload?: boolean;
  slash_commands?: boolean;
  skill_mentions?: boolean;
  subagents?: boolean;
  plugin_dirs?: boolean;
  replay_ack?: boolean;
  question_prompts?: boolean;
  always_allow?: boolean;
  transcript_on_disk?: boolean;
  cost_from_harness?: boolean;
  /** The harness can give a one-line recap on request (Claude's /recap). */
  recap?: boolean;
}

export interface HarnessInfo {
  name: Harness;
  binary: string | null;
  version: string | null;
  capabilities: HarnessCapabilities;
  modes: { id: string; label: string; hint?: string; posture?: Posture | null }[];
  /** Why this node can't run it, when it can't (agy below its version floor). */
  unusable?: string | null;
}

/** Aspen's operator-facing posture, one vocabulary across harnesses. */
export type Posture = "ask" | "edits" | "plan" | "auto" | "guarded";
export type ToolKind = "shell" | "file_write" | "file_edit" | "file_read" | "search" | "web" | "mcp" | "agent" | "question" | "other";
export type PromptKind = "permission" | "question" | "elicitation";

/** An MCP server as the harness reports it (PROPOSALS-MCP.md §3.1). */
export type McpStatus = "connected" | "failed" | "needs_auth" | "pending" | "disabled";
export interface McpServerState {
  name: string;
  status: McpStatus;
  error?: string | null;
  scope?: string | null;
  transport?: string | null;
  command?: string | null;
  server?: string | null;
  tools: string[];
  plugin?: string | null;
}
export interface McpSummary {
  total: number;
  connected: number;
  failed: number;
  needs_auth: number;
  pending: number;
  disabled: number;
}
export interface McpList {
  servers: McpServerState[];
  /** epoch seconds of the last time the harness was asked; 0 = never */
  refreshed_at: number;
  /** What its side copies may use: `server` or `server/tool`. */
  side_tools?: string[];
  /** The servers a side copy could be allowed to use. */
  side_servers?: string[];
  can: { status: boolean; reconnect: boolean; toggle: boolean; auth: boolean; add: boolean };
}
/** A child process of the session (PROPOSALS-MCP.md §6.4). */
export interface ProcessInfo {
  pid: number;
  parent: number;
  cmdline: string;
  age_secs?: number | null;
  /** The ledger row whose script this process runs, when one matches. */
  activity?: { id: string; kind: string; label: string } | null;
}
/** Harness default args, mesh-wide or per node (PROPOSALS-MCP.md §5). */
export interface HarnessDefaultRow {
  scope: string;
  harness: string;
  args: string;
  updated_at: number;
  /** Claude: where agents compact, in tokens. */
  compact_window?: number | null;
}
export interface HarnessDefaultsView {
  rows: HarnessDefaultRow[];
  effective: { node: string; harness: string; args: string; source: string | null; compact_window?: number | null; compact_source?: string | null }[];
  nodes: string[];
  harnesses_here: string[];
  me: string;
}

/** One answer a prompt accepts, as the harness offers it; `id` goes back verbatim. */
export interface DecisionOption {
  id: string;
  label: string;
  allow: boolean;
  scope?: "once" | "session" | "always";
  payload?: unknown;
}

/** The self-update policy (settings.update; docs/SERVICING.md §2). */
export interface UpdatePolicy {
  mode?: "notify" | "auto" | null;
  window?: string | null;
  soak?: string | null;
  skip?: string | null;
  check?: boolean | null;
}

export interface ReleaseInfo {
  version: string;
  tag: string;
  published_at: number | null;
  notes: string | null;
  assets: string[];
}

export type ServiceState =
  | { state: "ready" }
  | {
      state: "draining";
      since: number;
      by: string;
      when: "quiet" | "now";
      waiting_on: string[];
      overdue: boolean;
      target: string;
    }
  | { state: "updating"; since: number; by: string; target: string };

export interface UpdateOutcome {
  from: string;
  to: string;
  ok: boolean;
  rolled_back: boolean;
  error: string | null;
  trigger: string;
  started_at: number;
  finished_at: number;
}

export interface Inventory {
  os: string;
  arch: string;
  started_at: number;
  pid: number;
}

export interface Rollout {
  target: string;
  when: string;
  order: string[];
  done: string[];
  current: string | null;
  failed: [string, string] | null;
  stopped: boolean;
  finished: boolean;
  started_at: number;
  finished_at: number | null;
}

/** GET /api/update — one node's full servicing status. */
export interface UpdateStatus {
  current: string;
  sha?: string | null;
  available: ReleaseInfo | null;
  latest: string | null;
  behind: boolean;
  withdrawn: boolean;
  skipped: boolean;
  soaked: boolean | null;
  last_check: { at: number; ok: boolean; error: string | null } | null;
  state: ServiceState;
  policy: UpdatePolicy;
  policy_effective: { auto: boolean; in_window: boolean; quiet_secs: number };
  waiting_on: string[];
  inventory: Inventory;
  last_outcome: UpdateOutcome | null;
  rollout: Rollout | null;
}

export type TurnState = "idle" | "busy";

export interface Agent {
  /** Running-activity counts (live sessions only). */
  activities?: ActivityCounts | null;
  /** Plugins the running process started with, and newer cached versions (PROPOSALS §7). */
  plugins?: ActivePlugin[];
  plugin_updates?: PluginUpdate[];
  /** Its new full address, from a node older than v0.85.0. Newer ones drop
   *  a moved agent from the list (see `agentMoved`). */
  moved_to?: string | null;
  /** Which runtime the session runs on (HARNESSES.md). */
  harness?: Harness;
  /** What that runtime can do — present while live. */
  capabilities?: HarnessCapabilities | null;
  /** MCP servers by status (PROPOSALS-MCP.md), live sessions only. */
  mcp?: McpSummary | null;
  /** The address: `bare@repo` locally, `bare@repo@node` for a remote
   *  agent. Route key and bus address alike. */
  name: string;
  /** The short name (`arch`); names are per repo. */
  bare?: string;
  /** Work summary while live (null when down or unreachable). */
  summary?: WorkSummary | null;
  /** The repo's git state (local agents). */
  git?: GitState | null;
  last_exit_code?: number | null;
  last_exit_at?: number | null;
  /** null for remote agents (their repo lives on another node). */
  repo: string | null;
  /** How this process started, when the operator should know (e.g. it
   *  was forked because the session was live elsewhere). */
  spawn_note?: string | null;
  channel: string;
  session_id: string;
  /** A branch that has not taken a turn yet: nothing of its own on disk,
   *  the row still points at the parent (local agents). */
  fork_pending?: boolean;
  charter: string | null;
  live: boolean;
  turn_state: TurnState | null;
  pending: number;
  /** Which mesh node hosts this agent. */
  node: string;
  /** true for agents hosted on another node (names like `west@beta`). */
  remote?: boolean;
  /** For a remote agent: the mesh its node was reached through (MESHES.md). */
  mesh?: string | null;
  /** Operator-set display title (the @name stays the bus identity). */
  title?: string | null;
  /** Epoch seconds the current turn started, when busy. */
  busy_since?: number | null;
  /** The most recent tool this turn. */
  last_tool?: string | null;
  /** When it last worked: its transcript's modification time (epoch s). */
  last_active?: number | null;
  /** Its full address, `name@repo@node`, the same from every node
   *  (PROPOSALS-2026-11-E); absent from a node before v0.57.1. */
  address?: string;
  /** A remote agent's role: its charter's first line (its charter stays on its node). */
  role?: string | null;
  /** The effort the operator chose (low … max); absent is the model's default. */
  effort?: string | null;
  /** The operator allowed it to ask side copies of other agents. */
  consults?: boolean;
  /** What it's set to run with, and what it says it runs; null from a node
   *  that doesn't say (before v0.89.0). */
  setup?: AgentSetup | null;
}

export interface AgentSetup {
  /** The model it's set to; null is its runtime's default. */
  model: string | null;
  /** The model that setting means on its machine, when its runtime says. */
  resolves: string | null;
  /** The model its last reply named. */
  ran_model: string | null;
  /** Its permission mode, while it runs. */
  mode: string | null;
  mode_label: string | null;
  posture: Posture | null;
  /** The runtime version it runs. */
  version: string | null;
}

export type Urgency = "gating" | "normal" | "notice";

export type DeliveredVia = "wake" | "boundary" | "interrupt" | "inbox" | "rode-along" | "outdated";

export interface BusMessage {
  id: number;
  sender: string;
  to_display: string;
  recipient: string;
  urgency: Urgency;
  body: string;
  thread: string | null;
  record: string | null;
  created_at: number;
  delivered_at: number | null;
  delivered_via: DeliveredVia | null;
  ingested_at: number | null;
}

/** A tool call chip on a rehydrated assistant item. */
/** Activity (PROPOSALS §8): background work beside the main turn. */
export interface Activity {
  id: string;
  kind: "task" | "agent" | "workflow" | "monitor" | string;
  label: string;
  tool_use_id: string;
  started_at: string | null;
  ended_at: string | null;
  status: "running" | "completed" | "stopped" | "failed" | "done" | "unknown" | string;
  detail: Record<string, unknown>;
  has_transcript?: boolean;
}
/** Repo bundles (docs/BUNDLES.md). */
export type BundleRepoMode = "tracked" | "untracked" | "all" | "none";
export interface BundleSession {
  id: string;
  harness: string;
  title: string | null;
  name: string | null;
  bytes: number;
  sidecar_bytes: number;
}
export interface BundleExportPreflight {
  repo: string;
  is_git: boolean;
  origin: string | null;
  modes: Record<"tracked" | "untracked" | "all", { files: number; bytes: number }>;
  largest_dirs: { name: string; bytes: number }[];
  sessions: BundleSession[];
  memory_bytes: number;
  names: number;
  notes: string[];
}
export interface BundleExportRequest {
  path: string;
  node?: string;
  out?: string;
  repo_mode: BundleRepoMode;
  sessions?: string[] | null;
  sidecars: boolean;
  memory: boolean;
  names: boolean;
  passphrase?: string;
}
export interface BundleExportResult {
  out: string;
  bytes: number;
  files: number;
  sessions: number;
  sealed: boolean;
  notes: string[];
  /** Set when written to the node's exports dir: the name to download. */
  file?: string | null;
}
export interface BundleImportRequest {
  file: string;
  node?: string;
  passphrase?: string;
  target: string;
  mode: "new" | "top_up";
  repo_files: "none" | "missing";
  names: boolean;
}
export interface BundleImportPlan {
  staging_id: string;
  manifest: { source_node: string; created_at: number; repo: { basename: string; branch: string | null; origin: string | null; head: string | null; is_git: boolean }; sealed: boolean; aspen_version: string; notes: string[] };
  target: string;
  mode: "new" | "top_up";
  repo: { files: number; missing_here: number };
  sessions: { id: string; harness: string; title: string | null; name: string | null; status: string; action: string }[];
  memory: { new: number; conflicts: number };
  names: { name: string; as: string; action: string }[];
  blockers: string[];
  warnings: string[];
}
export interface BundleImportReport {
  repo: string;
  handle: string;
  repo_files_written: number;
  sessions_installed: string[];
  sessions_replaced: string[];
  sessions_forked: [string, string][];
  sessions_kept: string[];
  memory_written: number;
  memory_conflicts: string[];
  names: string[];
  residue: number;
  notes: string[];
}

/** A bundle in this node's exports dir, as a download link (direct only). */
export function bundleDownloadUrl(file: string): string {
  const token = nodeToken();
  return `${apiBase()}/api/repos/export/download?file=${encodeURIComponent(file)}${token ? `&token=${encodeURIComponent(token)}` : ""}`;
}

/** Upload a bundle file to this node's imports dir (direct only; the relay
 *  cannot carry a file this size). Answers the name for the preflight. */
export async function bundleUpload(file: File, onProgress?: (sent: number) => void): Promise<{ file: string; bytes: number }> {
  const token = nodeToken();
  return await new Promise((resolve, reject) => {
    const x = new XMLHttpRequest();
    x.open("POST", `${apiBase()}/api/repos/import/upload`);
    if (token) x.setRequestHeader("X-Aspen-Token", token);
    x.upload.onprogress = (e) => onProgress?.(e.loaded);
    x.onload = () => {
      try {
        const v = JSON.parse(x.responseText) as { file?: string; bytes?: number; error?: string };
        if (x.status >= 200 && x.status < 300 && v.file) resolve({ file: v.file, bytes: v.bytes ?? 0 });
        else reject(new Error(v.error ?? `upload failed (${x.status})`));
      } catch {
        reject(new Error(`upload failed (${x.status})`));
      }
    };
    x.onerror = () => reject(new Error("upload failed: the connection dropped"));
    x.send(file);
  });
}

// ---------------------------------------------- moving repos (Proposal U)

/** One directory on a node (`GET /api/fs/list`): names only, never contents. */
export interface FsEntry {
  name: string;
  kind: "dir" | "file" | "link";
  is_dir: boolean;
  size: number | null;
  mtime: number | null;
  hidden: boolean;
}
export interface FsList {
  dir: string | null;
  parent: string | null;
  entries: FsEntry[];
  starts: { label: string; path: string }[];
  truncated: boolean;
  sep?: string;
}

/** A transfer job on its target node (U-3). */
export interface TransferJob {
  id: string;
  from: string;
  repo: string;
  step: "exporting" | "pulling" | "planning" | "ready" | "installing" | "done" | "failed";
  bytes: number;
  total: number;
  plan: BundleImportPlan | null;
  report: BundleImportReport | null;
  error: string | null;
}

const PIECE = 1024 * 1024;

function b64(bytes: Uint8Array): string {
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(bin);
}

/** Upload a bundle to a node's imports folder in pieces (U-2): works over
 *  the relay and for a peer's node; resumes from what the node already
 *  has under this id. Answers the bare name the import preflight takes. */
export async function uploadBundleInPieces(file: File, node: string | undefined, onProgress?: (sent: number) => void): Promise<{ file: string; bytes: number }> {
  const id = [...crypto.getRandomValues(new Uint8Array(16))].map((x) => x.toString(16).padStart(2, "0")).join("");
  const q = node ? `?node=${encodeURIComponent(node)}` : "";
  let offset = (await request<{ size: number }>(`/api/repos/import/upload/${id}${q}`)).size ?? 0;
  while (offset < file.size) {
    const piece = new Uint8Array(await file.slice(offset, offset + PIECE).arrayBuffer());
    const r = await post<{ size: number }>(`/api/repos/import/upload/${id}`, { offset, data: b64(piece), node });
    offset = r.size;
    onProgress?.(offset);
  }
  return await post<{ file: string; bytes: number }>(`/api/repos/import/upload/${id}/done`, { node });
}

/** Fetch an exported bundle in pieces (U-2) and hand it to the browser as
 *  a download: works over the relay and from a peer's node. */
export async function downloadBundleInPieces(file: string, node: string | undefined, onProgress?: (got: number, size: number) => void): Promise<void> {
  const parts: BlobPart[] = [];
  let offset = 0;
  for (;;) {
    const q = new URLSearchParams({ file, offset: String(offset), len: String(PIECE) });
    if (node) q.set("node", node);
    const r = await request<{ data: string; size: number; eof: boolean }>(`/api/repos/export/read?${q}`);
    const bin = atob(r.data);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    parts.push(bytes);
    offset += bytes.length;
    onProgress?.(offset, r.size);
    if (r.eof || bytes.length === 0) break;
  }
  const url = URL.createObjectURL(new Blob(parts, { type: "application/octet-stream" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = file;
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

/** A workflow run as `GET /api/agents/{name}/workflows/{run}` answers. */
export interface WorkflowAgent {
  agent_id: string;
  label: string | null;
  phase: string | null;
  phase_index?: number | null;
  model?: string | null;
  /** queued | running | done | failed … as the harness says. */
  state: string | null;
  attempt?: number | null;
  retry_reason?: string | null;
  queued_at?: number | null;
  /** epoch ms */
  started_at?: number | null;
  last_progress_at?: number | null;
  duration_ms?: number | null;
  tokens?: number | null;
  tool_calls?: number | null;
  last_tool?: string | null;
  last_tool_summary?: string | null;
  prompt_preview?: string | null;
  result_preview?: string | null;
  has_transcript: boolean;
}
export interface WorkflowPhase {
  index: number;
  title: string | null;
  detail: string | null;
  agents: WorkflowAgent[];
}
export interface WorkflowRun {
  run_id: string;
  task_id: string | null;
  name: string | null;
  description: string | null;
  status: string | null;
  /** epoch ms (state file) or ISO (ledger) */
  started_at: number | string | null;
  ended_at: string | null;
  duration_ms: number | null;
  total_tokens: number | null;
  total_tool_calls: number | null;
  agent_count: number | null;
  default_model?: string | null;
  attempts?: number;
  logs: string[];
  phases: WorkflowPhase[];
  results: { key: string; report: string }[];
  script_path: string | null;
  source: "live" | "state" | "journal";
  live?: { agents: number; done: number; running: number; queued: number; failed: number; phase: string | null; tokens: number | null; tool_uses: number | null; duration_ms: number | null; last_tool: string | null };
}

/** One running item from `GET /api/activities` (PROPOSALS-B §2): a
 *  ledger entry tagged with its agent's full address and node. */
export interface FleetActivityItem {
  id: string;
  kind: string;
  label: string;
  tool_use_id: string;
  started_at: string | null;
  ended_at: string | null;
  status: string;
  detail: Record<string, unknown>;
  has_transcript?: boolean;
  agent: string;
  node: string | null;
}
export interface ActivityCounts {
  running: number;
  agents: number;
  tasks: number;
  workflows: number;
  monitors: number;
}

/** Plugins (PROPOSALS §7). */
export type MarketSource = { source: "github"; repo: string } | { source: "git"; url: string } | { source: "directory"; path: string; node?: string | null };
export interface Marketplace {
  name: string;
  source: MarketSource;
  added_at: number;
  updated_at: number;
  /** `all`: wholly in the library; `picked`: only what was added; absent:
   *  by size (PROPOSALS-2026-10-P.md L-1). */
  library?: "all" | "picked" | null;
}
/** What a plugin brings into a session (L-5). */
export interface PluginProvides {
  skills: number;
  commands: number;
  agents: number;
  hooks: boolean;
  mcp: number;
  lsp: number;
}
export interface LibraryMember {
  marketplace: string;
  plugin: string;
  why: "picked" | "rule" | "marketplace";
}
/** One node's plugin state (L-7). */
export interface NodePluginStatus {
  node: string;
  ok: boolean;
  error?: string;
  legacy?: boolean;
  status?: {
    node: string | null;
    version: string | null;
    marketplaces: {
      name: string;
      source: MarketSource | null;
      checkout: boolean | null;
      synced_at: number | null;
      error: string | null;
      plugins: number;
      plugin_errors: { plugin: string; error: string }[];
    }[];
  };
}
export interface PluginRule {
  id: string;
  marketplace: string;
  plugin: string;
  scope_kind: "mesh" | "node" | "repo" | "session" | string;
  scope: string;
  enabled: boolean;
  pin?: string | null;
  updated_at: number;
  deleted?: boolean;
}
export interface CatalogPlugin {
  marketplace: string;
  name: string;
  description?: string | null;
  category?: string | null;
  version?: string | null;
  current: string;
  source: unknown;
  cached: string[];
  display_name?: string | null;
  author?: string | null;
  homepage?: string | null;
  provides?: PluginProvides | null;
}
export interface PluginCatalog {
  synced_at: Record<string, number>;
  errors: Record<string, string>;
  plugins: CatalogPlugin[];
}
export interface PluginRegistry {
  marketplaces: Marketplace[];
  rules: PluginRule[];
  catalog: PluginCatalog;
  node: string | null;
  /** Absent from a node before v0.49. */
  library_members?: LibraryMember[];
  whole_library?: string[];
}
export interface ActivePlugin {
  marketplace: string;
  plugin: string;
  version: string;
  path: string;
  via: string;
}
export interface PluginUpdate {
  plugin: string;
  marketplace: string;
  running: string;
  available: string;
}

/** Boards (PROPOSALS §6): a split tree of panes. */
/** A program (all processes of one name) in a machine sample. */
export interface HostProgram {
  name: string;
  count: number;
  /** Share of the whole machine, 0–100. */
  cpu: number;
  mem: number;
}
/** One reading of a node's machine (hoststats.rs). */
export interface HostSample {
  at: number;
  cpu: number;
  cores: number;
  /** 1, 5 and 15 minute load averages; none on Windows. */
  load?: [number, number, number];
  mem_used: number;
  mem_total: number;
  swap_used: number;
  swap_total: number;
  uptime: number;
  top: HostProgram[];
  /** The disks the node uses (home, data, repos); none before v0.65.0. */
  disks?: HostDisk[];
  /** Its database, and the room beside it, where a backup makes a copy; `tight`: too little, or soon. */
  database?: { size: number; free: number; tight: boolean };
  /** The node can't write to its data folder. `said` is the system's own error. */
  trouble?: { since: number; why: string; said: string };
}
export interface HostDisk {
  mount: string;
  free: number;
  total: number;
  holds: string[];
}
export interface MeshHostNode {
  node: string;
  self: boolean;
  /** Null for this node. */
  link_up: boolean | null;
  version: string | null;
  samples: HostSample[];
  /** Model sign-ins on the node; missing from a peer before v0.68. */
  signin?: SignInStatus[];
  /** The groups of calls the node answers (Proposal 2026-12-L); null: it
   *  doesn't say (older than v0.70, or no roster yet). */
  serves?: string[] | null;
  /** The node's runtimes; null from a node before v0.75. */
  runtimes?: RuntimeStatus[] | null;
}
/** What the owner tells every agent on a machine (SERVICING.md §8f). */
export interface MachineNotice {
  id: string;
  text: string;
  at: number;
  /** Null: until it's retracted. */
  expires: number | null;
  by: { name: string };
  /** The agents that got it. */
  told: string[];
  /** How many agents there would still get it. */
  waiting: number;
}
export interface MachineNotices {
  node: string;
  notices: MachineNotice[];
}
/** One update of a runtime on one node (PROPOSALS-2026-12-M). */
export interface RuntimeRun {
  id: string;
  harness: string;
  state: "running" | "updated" | "already_newest" | "failed" | "timed_out" | "interrupted";
  from: string | null;
  to: string | null;
  output: string[];
  started_at: number;
  finished_at: number | null;
  by: string;
  seen: boolean;
}
/** One runtime on one node. */
export interface RuntimeStatus {
  harness: string;
  installed: boolean;
  /** Null with `installed`: it doesn't answer. */
  version: string | null;
  /** Installed after the node started, which looks for runtimes only then. */
  needs_restart: boolean;
  /** Comes with a workspace's image. */
  from_image: boolean;
  checked_at: number;
  /** Running agents by the version they started with; null: not known. */
  running: { version: string | null; agents: number }[];
  run: RuntimeRun | null;
  again: { started_at: number; finished_at: number | null; done: string[]; left: { agent: string; why: string }[] } | null;
}
export interface RuntimeUpdateAll {
  harness: string;
  order: string[];
  done: string[];
  current: string | null;
  failed: [string, string] | null;
  stopped: boolean;
  started_at: number;
  finished_at: number | null;
}
export interface RuntimeOverview {
  /** The newest version known, by runtime: its publisher's, or one seen on a machine. */
  newest: Record<string, string | null>;
  /** The runtimes whose publisher said what the newest is (after 0.77.0). */
  published?: string[];
  /** When the publishers were last asked; 0: not since the node started. */
  asked_at: number;
  newest_error: string | null;
  update_all: RuntimeUpdateAll | null;
}
/** One runtime's sign-in on one node (PROPOSALS-2026-12-I §I2). */
export interface SignInStatus {
  harness: string;
  signed_in: boolean;
  method?: string | null;
  plan?: string | null;
  /** Epoch seconds; null when the runtime doesn't say. */
  ends_at?: number | null;
  checked_at: number;
  /** The account it is signed in to, when the runtime says. */
  account?: string | null;
  /** A console's sign-in changed the account from this one: agents start
   * no turn until the owner confirms (PROPOSALS-2026-12-I Part 2 §5.3). */
  held_from?: string | null;
  /** The provider's organization. The account, its id, and the plan come
   * only to the node's own person and the mesh's owner. */
  org_name?: string | null;
  org_id?: string | null;
}
/** A sign-in running on a node. `address` is there only while it waits. */
export interface SignInJob {
  id: string;
  harness: string;
  state: "starting" | "waiting" | "checking" | "done" | "failed" | "cancelled";
  address: string | null;
  takes_code: boolean;
  error: string | null;
  started_at: number;
  by: string;
}
export interface SignInNode {
  node: string;
  signin: SignInStatus[];
  runtimes: string[];
  job: SignInJob | null;
}
export interface MeshHosts {
  node: string;
  every_secs: number;
  nodes: MeshHostNode[];
  /** Missing from a node before v0.75. */
  runtimes?: RuntimeOverview;
}
export interface BoardPane {
  kind: "session" | "view" | "empty";
  id: string;
  agent?: string;
  path?: string;
}
export interface BoardSplit {
  kind: "split";
  id: string;
  dir: "row" | "col";
  sizes: number[];
  children: BoardNode[];
}
export type BoardNode = BoardSplit | BoardPane;
export type ProjectStatus = "active" | "paused" | "archived";
/** One line of a project's activity (`GET /api/boards/{id}/activity`). */
export type ProjectActivityItem =
  | { ts: number; kind: "event"; event: string; detail: Record<string, unknown> }
  | { ts: number; kind: "message"; message: BusMessage };
/** A decision the team pinned (PROPOSALS-2026-11-A §5). */
/** One item of a project's work ledger (PROPOSALS-2026-12-G §G1). */
export type WorkStatus = "open" | "in_progress" | "blocked" | "deferred" | "done";
export type WorkKind = "task" | "bug" | "question" | "request";
/** Who asked another project for an item, and what became of it
 *  (PROPOSALS-2026-12-I §I3). */
export interface WorkRequestInfo {
  /** An agent's key on `node`, or `operator`. */
  from: string;
  node: string;
  from_project?: string | null;
  from_project_name?: string | null;
  state: "open" | "accepted" | "declined";
  decided_by?: string | null;
  reason?: string | null;
}
export interface EditedBy {
  person: string;
  name: string;
  console?: string;
  node: string;
}
export interface RoleListView {
  project: string;
  project_name: string;
  serial: number;
  until: string;
  expired: boolean;
  expiring: boolean;
  members: { person: string; name: string; role: string }[];
}
export interface MeshRoles {
  lists: RoleListView[];
  owner?: string | null;
  projects?: { id: string; name: string }[];
}
export interface WorkItem {
  id: string;
  project: string;
  title: string;
  body: string;
  kind: WorkKind;
  /** 0 (most urgent) to 3. */
  priority: number;
  status: WorkStatus;
  reason?: string | null;
  assignee?: string | null;
  claimed_on?: string | null;
  claimed_at?: number | null;
  blocks?: string[];
  parent?: string | null;
  found_from?: string | null;
  defer_until?: number | null;
  labels?: string[];
  by: string;
  at: number;
  edited: number;
  /** Could be taken now (from the list call). */
  ready?: boolean;
  /** In progress, and its assignee is stopped (from the list call). */
  nobody_on_it?: boolean;
  /** Who made the last change (person, console, node). */
  edited_by?: EditedBy | null;
  /** The peer this version came through, when that peer didn't make it. */
  via?: string;
  metadata?: { request?: WorkRequestInfo; standard?: StandardAbout } & Record<string, unknown>;
  /** What it's part of, the outermost first (lists across projects). */
  part_of?: { id: string; title: string }[];
  /** When each field last changed. */
  stamps?: Record<string, number>;
}
export type WorkLink = Pick<WorkItem, "id" | "title" | "status" | "assignee">;
/** How an item stands to others: `part_of` has the outermost first. */
export type WorkLinks = Record<"part_of" | "parts" | "waits_on" | "holds_up" | "came_from" | "led_to", WorkLink[]>;
/** Whose turn an open item is, across projects (docs/WORK.md). */
export type WorkTurn = "you" | "nobody" | "going" | "next" | "waiting";
export interface OpenWork extends WorkItem {
  turn: WorkTurn;
  /** Why it is in that group; the page puts it in words. */
  why: string;
  /** The open items it waits on. */
  waits: string[];
  /** How many open items wait on it, also through others. */
  frees: number;
  parts?: { done: number; total: number };
  note?: { by: string; text: string };
  /** It is assigned to you; absent from older nodes. */
  yours?: boolean;
  /** Blocked, and its last note names you as the operator. */
  asks_operator?: boolean;
}
export interface WorkShape {
  id: string;
  name: string;
  writes: boolean;
  take_work: boolean;
  team: string[];
  /** Finished on each of the last 28 days, oldest first. */
  days: number[];
  finished: number;
  added_7d: number;
}
export type FinishedWork = WorkItem & { closed_at: number };
/** The version of a standard that a work item asks about. */
export interface StandardAbout {
  library: string;
  name: string;
  version: number;
}
/** From the version a project uses to the newest. */
export interface StandardChanges {
  from: number;
  to: number;
  library_name: string;
  notes: [number, string][];
  files: { path: string; how: "added" | "removed" | "changed" }[];
  diff: string;
  /** Some files were too long to show. */
  cut: boolean;
}
/** A library, as the list of them shows it (docs/LIBRARIES.md). */
export interface LibraryInfo {
  id: string;
  name: string;
  about?: string | null;
  mesh?: string | null;
  /** The organization it joined: this is the original (joins.ts). */
  joined?: string | null;
  /** Its librarian's address, when it runs on a node of yours. */
  librarian?: string | null;
  standards: number;
  found: number;
  wanted: number;
  drafts: number;
  accepted: number;
  used_by: number;
  questions: number;
}
/** A library that everyone in an organization reads: its published
 *  patterns, and nothing else of it. */
export interface Collection {
  id: string;
  org: string;
  org_name: string;
  name: string;
  /** Each pattern's newest version. */
  patterns: StandardVersion[];
  /** Why the patterns aren't here now. */
  away?: string | null;
}
export interface StandardFile {
  path: string;
  sha: string;
  size: number;
  /** Where a copied file came from: `repo@node@commit:path`. */
  from?: string;
}
export interface StandardMark {
  at: number;
  by: EditedBy;
  note?: string;
}
export interface StandardVersion {
  name: string;
  version: number;
  title: string;
  description: string;
  goes_with?: string[];
  files: StandardFile[];
  note?: string;
  at: number;
  by: EditedBy;
  withdrawn?: StandardMark;
  built?: StandardMark;
  /** What the organization's catalog says of it. Absent when nothing checks it. */
  catalog?: "listed" | "withdrawn" | "other_hash" | "missing";
}
/** Who asks an organization's controller to list or withdraw a version. */
export interface CatalogAsk {
  asks: "node" | "console" | "nobody";
  org: string;
  /** With `console`: the bodies to send, each as it is. */
  requests?: unknown[];
}
export interface StandardCheck {
  ok: boolean;
  reasons?: string[];
  notes?: string[];
  parts?: string[];
  arriving?: boolean;
  newer?: boolean;
}
export type DraftState = "found" | "wanted" | "draft" | "accepted" | "skipped";
export interface StandardDraft {
  id: string;
  name: string;
  title: string;
  description: string;
  state: DraftState;
  files: StandardFile[];
  at: number;
  edited: number;
  by: EditedBy;
  edited_by: EditedBy;
  check?: StandardCheck;
  /** Something was decided about it since it was written. */
  look?: boolean;
}
export interface LibraryNote {
  id: string;
  what: "question" | "decision" | "fault";
  text: string;
  choices?: string[];
  touches?: string[];
  /** A fault's project, by id. */
  project?: string;
  at: number;
  by: EditedBy;
  agent?: string;
  answer?: { text: string; at: number; by: EditedBy; agent?: string };
  sent?: string;
  /** The patterns that the librarian checked against it since. */
  looked?: string[];
}
export interface LibrarySource {
  project: string;
  name: string;
  note?: string;
  /** The agents you picked for side copies, by full address. */
  ask?: string[];
  at: number;
  read_at?: number | null;
  repos: { repo: string; node: string; state: "on" | "off" | "others" }[];
  unreadable?: string;
}
export interface LibraryUse {
  project: string;
  project_name: string;
  name: string;
  version: number;
  reviewed?: { version: number; word: "taken" | "later" | "differs"; at: number; until?: number | null } | null;
}
export interface LibraryView {
  library: boolean;
  standards: { name: string; latest?: StandardVersion | null; versions: StandardVersion[]; look?: boolean }[];
  drafts: StandardDraft[];
  uses: LibraryUse[];
  sources: LibrarySource[];
  notes: LibraryNote[];
  /** The librarian's order: names, first to last. Empty: it gave none. */
  order?: string[];
  librarian?: string | null;
  /** You may accept, publish, and answer here. */
  admin?: boolean;
}
/** A pattern that a project uses, in the project's own copy. */
export interface ProjectUse {
  library: string;
  library_name: string;
  name: string;
  version: number;
  title: string;
  description: string;
  /** Why agents don't get it, when an organization's catalog stops it. */
  blocked?: string;
  newer?: { version: number; note?: string; at?: number; by?: EditedBy } | null;
  /** The project hasn't decided about the newer version. */
  to_review?: boolean;
  reviewed?: { version: number; word: "taken" | "later" | "differs"; note?: string; until?: number | null } | null;
}
/** A pattern that the organization requires of a project. */
export interface RequiredHere {
  org_name: string;
  library: string;
  name: string;
  /** Absent when this node doesn't hold the library, or you can't read it. */
  library_name?: string | null;
  title?: string | null;
  description?: string | null;
  version?: number | null;
  since: number;
  using: boolean;
  /** Why the project doesn't use it. */
  answer?: { note: string; at: number; by: EditedBy } | null;
}
/** A required pattern, and how the projects on the node stand. */
export interface RequiredPattern {
  org: string;
  org_name: string;
  library: string;
  library_name?: string | null;
  name: string;
  title?: string | null;
  /** Required of every project, not of a list of them. */
  all: boolean;
  since: number;
  count: { uses: number; not: number; open: number };
  /** Projects it's required of that this node doesn't hold. */
  away: number;
  /** The ones you may see the names of. */
  projects: { id: string; name: string; stand: "uses" | "not" | "open"; version?: number | null; reviewed?: { version: number; word: "taken" | "later" | "differs" } | null }[];
}
export interface ProjectUses {
  library: false;
  uses: ProjectUse[];
  /** What the organization requires of it. Absent from a node before 0.80. */
  required?: RequiredHere[];
  /** You may add and remove patterns here. */
  admin?: boolean;
}
/** Which text: a draft by its id, a version of a standard, or a project's copy. */
export type StandardWhich = { draft: string } | { name: string; version: number } | { name: string; library: string };
export interface HarvestAsk {
  projects: { project: string; note?: string; ask?: string[] }[];
  look_for?: string;
  consult?: boolean;
  /** Counts only when the library has no librarian yet. */
  start?: { node?: string; harness?: Harness; model?: string; effort?: string; skip_permissions?: boolean };
}
export type MemoryType = "project" | "feedback" | "reference";
export interface MemoryNote {
  key: string;
  text: string;
  type: MemoryType;
  by: string;
  at: number;
  edited: number;
  /** In members' start instructions (false: past the budget). */
  carried: boolean;
}
export interface WorkPatch {
  title?: string;
  body?: string;
  note?: string;
  kind?: WorkKind;
  priority?: number;
  status?: WorkStatus;
  reason?: string;
  /** "" clears it. */
  assignee?: string;
  blocks?: string[];
  parent?: string;
  labels?: string[];
  defer_until?: number;
  deleted?: boolean;
}

export interface ProjectDecision {
  id: string;
  at: number;
  by: string;
  text: string;
  pinned?: boolean;
  edited?: number;
  /** The team chose it without the operator, who hasn't looked at it yet. */
  for_now?: { question?: string; instead_of?: string[]; why?: string; undo?: "easy" | "some_work" | "hard"; items?: string[] };
  /** What `for_now` was, once the operator kept or changed it. */
  was_for_now?: { items?: string[] };
  /** What the operator wanted instead. */
  instead?: string;
}
/** One path in a project's files (§5). */
export interface ProjectFile {
  project: string;
  path: string;
  rev: string;
  sha: string;
  size: number;
  by: string;
  node: string;
  at: number;
  history: { sha: string; size: number; by: string; at: number }[];
  conflict?: boolean;
  /** This node holds the content. */
  here?: boolean;
  /** Who wrote it (person, console, node). */
  edited_by?: EditedBy | null;
  /** The peer this version came through, when that peer didn't make it. */
  via?: string;
}
export interface ProjectFiles {
  files: ProjectFile[];
  total: number;
  limit: number;
  /** The folder on the console's node, when a member is there. */
  folder: string | null;
}
/** A file or folder in a member's repo, pinned to a project
 *  (PROPOSALS-2026-12-E §E-1). `path` is relative to `repo` on `node`. */
export interface ProjectPin {
  id: string;
  node: string;
  repo: string;
  repo_name: string;
  path: string;
  kind: "file" | "dir";
  label?: string;
  by: string;
  at: number;
  removed?: boolean;
  /** From GET /pins: where it stands now. */
  state?: "ok" | "missing" | "away" | "refused" | "no_member";
  /** The member it opens through, and its full path on that node. */
  via?: string | null;
  abs?: string;
  size?: number | null;
  mtime?: number | null;
  error?: string;
}
/** One go-to-file match (PROPOSALS-2026-12-E §E-3). */
export interface FoundFile {
  path: string;
  rel: string;
  size: number | null;
  mtime: number | null;
  /** git ignores it (nodes from v0.86.1). */
  ignored?: boolean;
}
/** A folder on one node kept in sync with a project's files under a
 *  prefix (PROPOSALS-2026-12-C), with what its node says of it. */
export interface ProjectLink {
  id: string;
  node: string;
  path: string;
  prefix: string;
  mirror_deletes?: boolean;
  cap_mb?: number | null;
  label?: string | null;
  approved?: boolean | null;
  reachable?: boolean;
  status?: { scanned_at: number; error: string | null; files: number; offline: string[]; too_large: string[]; left_out?: number } | null;
  pending_deletes?: { path: string; at: number }[] | null;
}
export interface ProjectSearch {
  files: { path: string; lines: { n: number; text: string }[] }[];
  messages: BusMessage[];
}
export interface BenchEntry {
  agent: string;
  /** Epoch seconds it was benched. */
  at: number;
  slot?: { parent: string; index: number; size: number } | null;
}
/** What must be true when a project's work is done (docs/GOALS.md). */
export interface ProjectGoal {
  text: string;
  /** How we'll know: each can be shown. */
  lines?: string[];
  lead?: string;
  decide: "ask_first" | "undoable" | "all_but_list";
  always_ask?: string;
  /** At the end of a stage, wait for the operator. */
  stage_waits?: boolean;
  /** The operator said to go on after the stages that had ended then. */
  stage_ok_at?: number;
  life: "active" | "paused" | "met" | "stopped";
  set_at?: number;
  ended_at?: number;
  /** The lead says that it's met: what shows each line. */
  claim?: { at: number; evidence?: string[]; refused?: string };
}

/** Whose move it is, from the work items and the team. */
export type GoalMove =
  | { state: "under_way" }
  | { state: "needs_lead"; why: "nothing_left" | "outlines" | "stuck"; items?: string[] }
  | { state: "waiting_for_you" | "waiting" | "stage_end"; items?: string[] }
  | { state: "said_met" };

export interface GoalWakes {
  /** The newest first. `reasons` holds each kind and what it said. */
  log: { at: number; reasons: [string, string][]; result?: string }[];
  today: number;
  held?: "limit" | "no_progress" | "lead_off" | null;
}

export interface GoalView {
  goal: ProjectGoal | null;
  move: GoalMove | null;
  stages: { id: string; title: string; done: number; total: number; closed: boolean }[];
  work: boolean;
  wakes_a_day: number;
  lead_may_close: boolean;
  /** From the lead's node; absent when it can't be reached. */
  wakes?: GoalWakes | null;
  /** Items that only a person can move; what holds up the most is first. */
  needs_you?: { id: string; title: string; frees: number; note: { by: string; text: string } | null }[];
}

export interface ProjectSettings {
  /** `library`: it holds standards (docs/LIBRARIES.md). */
  kind?: string;
  /** Agents a usage limit stopped mid-work continue at the reset. */
  continue_at_reset?: boolean;
  /** Minutes before a busy agent with no word counts as quiet (default 15). */
  watch_quiet_min?: number;
  /** Minutes before one tool call counts as long (default 30). */
  watch_tool_min?: number;
  /** Work items are on for the project (§G1). Absent: off (a project from
   *  before v0.67); a project made since starts with it on. */
  work?: boolean;
  /** Project memory is on for the project (§G2), as `work`. */
  memory?: boolean;
  /** Members take ready work when idle (§G4). */
  take_work?: boolean;
  /** What they take: assigned, then ready (the default), or assigned only. */
  take?: "assigned_then_ready" | "assigned_only";
  /** A member that stops with an item in progress is told to go on, or to
   *  say what it waits for (docs/BOARDS.md §15). */
  nudge?: boolean;
  /** Minutes it's idle first (default 5). */
  nudge_min?: number;
  /** Who may close the project's goal: its operators (the default), or the
   *  lead too. */
  goal_close?: "operators" | "lead";
  /** How often a day the goal's lead is woken at most (default 24). */
  goal_wakes?: number;
}

/** A project this node was removed from. `hide` keeps the copy, read-only. */
export interface RemovedProject {
  id: string;
  name: string;
  mesh: string;
  at: number;
  mode: "hide" | "delete";
  record?: Board | null;
  work?: WorkItem[];
  files?: string[];
}

/** Which projects join which organization; `gone` names machines that you no longer have. */
export interface JoinAsk {
  org: string;
  projects: string[];
  gone?: string[];
}

export interface Board {
  id: string;
  name: string;
  layout: BoardNode;
  /** Pair mode (BOARDS.md §pairs): pane-id pairs joined on a bus thread. */
  pairs?: [string, string][] | null;
  /** The bench (PROPOSALS-2026-10-T §3): members not shown right now —
   *  still the team. `slot` is where the pane sat, to go back to. */
  bench?: BenchEntry[] | null;
  /** The tabs' order (PROPOSALS-2026-10-U §U-4): agent addresses (or
   *  `pane:<id>` for a viewer or empty pane); the rest in layout order. */
  tab_order?: string[] | null;
  /** A project's life (PROPOSALS-2026-11-A §A-1); absent is active. */
  status?: ProjectStatus | null;
  /** The project's charter: to every member at spawn and on change. */
  charter?: string | null;
  /** The mesh the project belongs to (PROPOSALS-2026-12-J §4.1), set when
   *  it's made and never changed. Absent on a project from before then:
   *  the node's primary mesh. */
  mesh?: string | null;
  /** The operator's notes; never shown to agents. */
  notes?: string | null;
  /** In the rail, and where (synced, A-7). */
  rail?: { shown?: boolean; order?: number } | null;
  /** Each field's hybrid-clock stamp (A-9); the node's to set. */
  stamps?: Record<string, number> | null;
  /** Whether it joined an organization (joins.ts); the node's to set. */
  joins?: { id: string }[] | null;
  /** The team's decisions (§5): a set merged by id. */
  decisions?: ProjectDecision[] | null;
  /** Folders served to its members, each on its node (PROPOSALS-2026-11-C). */
  roots?: { node: string; path: string }[] | null;
  /** Linked folders (PROPOSALS-2026-12-C); changed only through `/links`. */
  links?: ProjectLink[] | null;
  /** Pinned files and folders in the members' repos (PROPOSALS-2026-12-E);
   *  changed only through `/pins`. */
  pins?: ProjectPin[] | null;
  /** What the project works toward (docs/GOALS.md). */
  goal?: ProjectGoal | null;
  /** The project's settings (PROPOSALS-2026-12-F). */
  settings?: ProjectSettings | null;
  /** A dynamic board: panes are whatever matches. */
  query?: { node?: string; channel?: string; state?: "busy" | "live" | "attention" | "activity" | "any"; name?: string; style?: "grid" | "main" };
  updated_at: number;
  deleted?: boolean;
  /** What this console's person is on the project; only with more than one
   *  person on it, and never sent back (yours.ts). */
  yours?: {
    /** Null for the mesh's owner. */
    role: string | null;
    may: string[];
    /** Other people's agents that the role doesn't let them open. */
    closed: string[];
    /** Other people's agents, with each one's person. */
    whose: Record<string, string | null>;
    /** Set while no other person's machine that holds the project, and no
     *  project home, can be reached: this copy may be behind. `since` is
     *  when one was last linked, in seconds. Older nodes send nothing. */
    apart?: { who: string[]; home: boolean; since: number | null } | null;
  };
}

/** The target node's report after a move/copy (PROPOSALS §5). */
export interface MoveReport {
  name: string;
  node: string;
  repo: string;
  session_id: string;
  mode: string;
  files: number;
  bytes: number;
  memory_conflicts: string[];
  notes: string[];
  residue: number;
  revived: boolean;
  revive_note: string | null;
  rehomed: number;
  harness_version: string | null;
}

/** A pasted attachment on an outgoing message; `n` matches its marker. */
export interface OutgoingAttachment {
  n: number;
  name: string;
  media_type: string;
  /** base64 */
  data: string;
}

/** A file the session named in a tool call (artifacts.rs). */
export interface Artifact {
  path: string;
  kind: "wrote" | "edited" | "read" | string;
  at: string | null;
  tool: string;
}

/** Stat of a served file (GET …/file?stat=1). */
export interface FileStat {
  exists: boolean;
  path: string;
  is_dir?: boolean;
  size?: number;
  mtime?: number | null;
  media_type?: string;
  name?: string;
  /** Set when the file is one of a project's files: which, and its path there. */
  project?: { id: string; path: string };
}

export interface HistoryToolChip {
  id: string;
  name: string;
  /** Capped by the node (REHYDRATE_TOOL_CAP); long strings end in a "truncated" note. */
  input?: unknown;
  result?: string | null;
  is_error?: boolean;
}

/** A pasted image in a user message, as stored in the transcript. */
export interface HistoryImage {
  media_type: string;
  data?: string;
  /** Present instead of `data` when the node left the image out for size. */
  omitted_bytes?: number;
}

/** REST `TranscriptItem`: rehydrated history from the runtime's on-disk transcript. */
/** The newest part of a transcript; `earlier` when there is more before it. */
export type SessionPreview = { items: HistoryItem[]; earlier: boolean; title?: string | null; messages?: number | null };

export interface HistoryItem {
  /** `compaction` (v0.49.2): the harness replaced its context here. */
  role: "user" | "assistant" | "compaction";
  text: string;
  /** user items only: an [aspen bus] injection */
  bus?: boolean;
  /** assistant items only: what its thinking blocks say, when they say
   *  anything (Claude transcripts, v0.93). */
  thinking?: string | null;
  /** assistant items only */
  tools?: HistoryToolChip[];
  /** user items only: pasted images */
  images?: HistoryImage[];
  uuid?: string;
  timestamp?: string;
  /** assistant items: the model that produced the message. */
  model?: string | null;
  /** The folder the line was written in (Claude transcripts). */
  cwd?: string | null;
  /** user items from the node's input record: "mid-turn" (consumed by the
   *  harness without a transcript line) or "queued" (still held). */
  via?: string | null;
  /** compaction items: what started it, the context before and after, and
   *  the summary the harness continued from (capped). */
  trigger?: string | null;
  pre_tokens?: number | null;
  post_tokens?: number | null;
  summary?: string | null;
}

/** What forgetting an agent would do (forget.rs). */
export interface ForgetPlan {
  name: string;
  repo: string;
  transcript: boolean;
  projects: string[];
  work: string[];
  waiting: number;
  earlier: number;
  blockers: string[];
}

/** An agent that answers other people's questions about a project
 *  (docs/ASKING.md). */
export interface ProjectAnswer {
  /** Its full address. */
  id: string;
  agent: string;
  node: string;
  person_name: string;
  /** When to ask it. */
  text: string;
  text_by?: string | null;
  mine: boolean;
  /** Its machine is on. */
  up: boolean;
  /** It's in a stopped workspace, which a question can start. */
  starts?: boolean;
  /** Its person allows it there. Null when the machine can't say. */
  holds: boolean | null;
  answered: number | null;
  /** Only its own person gets these two. */
  allowance: number | null;
  used: number | null;
}
export interface ProjectAnswers {
  answers: ProjectAnswer[];
  /** The project's agents on your machines. */
  yours: string[];
  /** Someone else is on the project. */
  shared: boolean;
  may_list: boolean;
  admin: boolean;
}
/** A machine that offers a part of a project's code (docs/CODE.md). */
export interface CodePlace {
  id: string;
  node: string;
  person_name: string;
  mine: boolean;
  up: boolean;
  /** It's a stopped workspace, which a read can start. */
  starts: boolean;
  /** Its person lets the project read it. Null when the machine can't say. */
  holds: boolean | null;
  /** Only its own person gets these two. */
  path: string | null;
  leave_out: string[] | null;
}
export interface CodePart {
  id: string;
  name: string;
  what: string;
  kept: string;
  places: CodePlace[];
}
export interface ProjectCode {
  parts: CodePart[];
  /** What the team's folders hold that isn't listed; for whoever changes
   *  the list. `origin` is what the part keeps, to tell it from others. */
  found: { origin: string; name: string; kept: string; agents: string[] }[];
  /** The folders of your own agents. */
  folders: { node: string; agent: string; path: string | null; key: string }[];
  /** Your machines that are on. */
  nodes: string[];
  admin: boolean;
  may_offer: boolean;
  may_read: boolean;
  /** The organization doesn't allow it. */
  off: boolean;
}
/** What other people's agents could read in a folder. */
export interface CodeLook {
  git: boolean;
  origin: string | null;
  count: number;
  /** Left out because their kind usually holds secrets. */
  secrets: number;
  left_out: number;
  files: string[];
  /** Files with a line that looks like a password or a key. */
  check: string[];
}
export interface CodeRead {
  ts: number;
  part: string;
  person_name: string;
  role: string;
  by: string;
  what: string;
  path: string;
  refused: string | null;
  /** A side copy read it for them: whose agent's, and its person when
   *  that isn't you. */
  copy?: string;
  copy_person?: string | null;
}
/** One question from another person, as the agent's person sees it. */
export interface AskedOnce {
  agent: string;
  project: string;
  project_name: string;
  copy: string;
  ts: number;
  person: string;
  person_name: string;
  role: string;
  by: string;
  question: string;
  answer: string;
  refused?: string;
  counted: number;
  cost?: number;
  /** The MCP tools the copy called, as `server/tool`. */
  tools?: { tool: string; about: string; refused?: string }[];
}
export interface AgentAnswers {
  /** What a first question reads now. */
  tokens: number | null;
  /** Why it can't answer. */
  why_not: string | null;
  permits: { project: string; allowance: number; used: number; /** `server` or `server/tool` */ tools?: string[]; /** It gets Aspen's own reading tools. */ aspen?: boolean }[];
  /** The MCP servers a copy could be allowed to use. A node before v0.92
   *  doesn't say, and gives a copy no tools. */
  servers?: string[];
  projects: { id: string; name: string }[];
  log: AskedOnce[];
}

export interface SessionInfo {
  session_id: string;
  title: string | null;
  /** Which runtime wrote it (HARNESSES.md). */
  harness?: Harness;
  entrypoint: string | null;
  /** epoch seconds */
  modified: number;
  user_messages: number;
  /** Name from the repo's .mcc/sessions register, when present. */
  mcc_name: string | null;
  /** Args configured in mcc (permission flags already filtered out). */
  mcc_args: string | null;
  /** mcc had --dangerously-skip-permissions configured. */
  mcc_skip: boolean | null;
  /** The name on this transcript (its current one, or one it left), when
   *  the node knows. Local key (`bare@repo`) on its node. */
  agent?: string | null;
  /** Every name whose current transcript this is (more than one is a
   *  state to resolve). */
  agents?: string[];
  /** "current": the name's transcript now; "earlier": one it left (a
   *  bookmark, with `label` and `bookmark_id`). */
  state?: "current" | "earlier" | "moved" | null;
  /** On "moved": where the agent that left this copy is now. */
  moved_to?: string | null;
  label?: string | null;
  bookmark_id?: number | null;
  /** Whether the name on a current transcript is running. */
  agent_live?: boolean | null;
  /** The name this transcript was branched from, when lineage or an open
   *  adoption says so. */
  branch_of?: string | null;
  /** An open adoption (a branch made outside Aspen, unanswered). */
  adoption_id?: number | null;
  /** Names that are branches of this transcript waiting for their first
   *  turn (nothing of their own on disk yet). */
  pending?: string[];
}

/** A tip left behind by branch/swap, or a manual bookmark. */
export interface Bookmark {
  id: number;
  session_id: string;
  message_uuid: string | null;
  label: string | null;
  reason: "branch" | "swap" | "manual" | string;
  created_at: number;
}

/** GET /api/agents/{name}/bookmarks */
export interface BookmarksInfo {
  head: string | null;
  /** Parent chain of the head, nearest first. */
  lineage: { session_id: string; fork_message: string | null }[];
  bookmarks: Bookmark[];
}

/** What an agent is doing — accumulated by the node since this process started. */
export interface WorkSummary {
  last_ask: string | null;
  last_ask_at: number | null;
  last_reply: string | null;
  turns: number;
  idle_since: number | null;
  busy_since: number | null;
  last_tool: string | null;
  cost_usd: number | null;
  context_tokens: number | null;
  context_window: number | null;
  /** Where the runtime compacts, when known, and how the node knows:
   *  Claude's own reading, the runtime default Aspen passed, or Claude's
   *  settings files. */
  compact_window?: number | null;
  compact_source?: "claude" | "aspen" | "settings" | null;
  files_touched: number;
  files: string[];
  tool_calls: number;
  /** The model named in the latest assistant message (what actually runs). */
  model?: string | null;
  /** Paused by a usage limit (PROPOSALS-2026-12-F §F1); none before v0.65.0. */
  limit?: UsageLimitState | null;
  /** Messages queued for its next turns (F3); none before v0.65.0. */
  queued?: number;
  /** Quiet notes from Aspen that go with the next message; none before v0.81.0. */
  notes?: number;
  /** The watchdog's mark and the last "stuck or thinking?" answer (§G3). */
  watch?: WatchState | null;
  /** Whether it takes ready work when idle (§G4); null when on no project. */
  take?: { choice: "on" | "off" | "project" | "mixed"; on: boolean } | null;
  /** Claude's `/goal`, from the transcript; none before v0.67.3. */
  goal?: Goal | null;
}

/** A Claude session's goal (`/goal`), as the node reads it from the transcript. */
export interface Goal {
  condition: string;
  /** The latest entry says not met. */
  active: boolean;
  /** ISO timestamps from the transcript. */
  set_at?: string | null;
  checks: number;
  last_reason?: string | null;
  last_check_at?: string | null;
  /** "met" or "cleared"; null while active. */
  ended?: string | null;
  ended_at?: string | null;
  duration_ms?: number | null;
  tokens?: number | null;
  iterations?: number | null;
}
export interface WatchMark {
  kind: "quiet" | "tool" | "retrying";
  /** Epoch seconds: the last event (quiet), the tool's start (tool). */
  since: number;
  tool?: string;
  retries?: number;
}
export interface WatchState {
  mark?: WatchMark | null;
  glance?: { text: string; at: number } | null;
}

/** The Changes view (PROPOSALS-2026-12-F §F4). */
export type ChangeSource = "uncommitted" | "branch";
export interface ChangedFile {
  path: string;
  /** M, A, D, R, C, or ? for a new file git doesn't track yet. */
  status: string;
  old_path?: string | null;
  added: number;
  deleted: number;
  binary: boolean;
}
export interface ChangeList {
  source: ChangeSource;
  branch: string | null;
  /** The branch it is compared with (branch source). */
  base: string | null;
  files: ChangedFile[];
  total: number;
  /** Files this session edited, relative to the repo. */
  touched: string[];
  live: boolean;
}
export interface ChangeDiff {
  path: string;
  diff: string;
  truncated: boolean;
  size: number;
}

/** A message waiting for the agent's next turn (PROPOSALS-2026-12-F §F3). */
export interface QueuedInput {
  id: string;
  text: string;
  at: number;
  ord: number;
}
export type QueueAction =
  | { action: "add"; text: string }
  | { action: "edit"; id: string; text: string }
  | { action: "remove"; id: string }
  | { action: "move"; id: string; by: -1 | 1 }
  | { action: "send"; id: string };

/** An agent a usage limit stopped. */
export interface UsageLimitState {
  /** The window as the runtime names it: five_hour, seven_day, usage… */
  limit: string;
  /** Epoch seconds, when the runtime said. */
  resets_at: number | null;
  since: number;
  /** It was in the middle of work. */
  mid_turn: boolean;
  continue_at_reset: boolean;
  /** The project's setting is why it continues. */
  by_project?: boolean;
}

/** Repo git state (branch, dirty count, ahead/behind), refreshed by the node. */
export interface GitState {
  branch: string | null;
  dirty: number;
  ahead: number;
  behind: number;
  checked_at: number;
}

/** One directory of an agent's file space, or (no `dir`) its roots. */
export interface FileEntry {
  name: string;
  kind: "file" | "dir" | "link";
  is_dir: boolean;
  size: number | null;
  mtime: number | null;
  /** False for a link whose target leaves the file space: not openable. */
  served: boolean;
  /** Dotfile or gitignored. */
  hidden: boolean;
}
export interface FileListing {
  dir?: string;
  root?: string;
  root_label?: string;
  parent?: string | null;
  entries?: FileEntry[];
  truncated?: boolean;
  /** `scope` names who added a root (PROPOSALS-2026-11-C): `agent:<key>`,
   *  `repo:<path>`, `project:<id>`; absent for the ones the rule finds. */
  roots?: { label: string; path: string; exists: boolean; scope?: string | null }[];
  named?: { path: string; stat: { size?: number; mtime?: number; name?: string } }[];
  since?: number | null;
}
export interface RecentFile {
  path: string;
  name: string | null;
  size: number;
  mtime: number;
}

/** One entry in the fleet event log (GET /api/history). */
export interface FleetEvent {
  id: number;
  ts: number;
  agent: string;
  kind: "ask" | "turn" | "tool" | "prompt" | "exit" | "spawn" | "revive" | "branch" | string;
  detail: Record<string, unknown> | null;
  node: string;
}

export interface History {
  from: number;
  to: number;
  /** This node's name — `x@y@self` in peer-reported data is our local `x@y`. */
  self: string;
  events: FleetEvent[];
  messages: (BusMessage & { node?: string })[];
}

/** A declared pathway between two endpoints (GET /api/links). Endpoints:
 *  `agent:name@repo[@node]`, `repo:handle[@node]`, `node:name`, `operator`. */
export interface Link {
  id: number;
  src: string;
  dst: string;
  two_way: boolean;
  purpose: string | null;
  urgency: string | null;
  created_at: number;
}

/** A remembered repository (GET /api/repos). */
export interface Repo {
  path: string;
  /** Address segment + channel name; defaults to the basename, renamable. */
  handle?: string;
  git?: GitState | null;
  skip_permissions: boolean;
  /** The harness new sessions here run on unless told otherwise (null = claude). */
  default_harness?: Harness | null;
  /** While this node is in more than one mesh: which meshes see this repo. */
  meshes?: string[] | null;
  /** Present on remote (node_repos) rows; local rows use live_agents. */
  live?: number;
  /** epoch seconds (local rows only) */
  last_used_at?: number;
  sessions: number;
  /** local rows only; remote rows carry `live` instead */
  live_agents?: number;
  trusted?: boolean;
  has_autorun?: boolean;
  /** A linked git worktree (F5): its ⋯ menu offers to remove it. */
  worktree?: boolean;
}

export interface StartAgentRequest {
  name: string;
  repo: string;
  /** Start from this template (id or name); the other fields override it. */
  template?: string;
  charter?: string;
  model?: string;
  allow_all?: boolean;
  resume?: string;
  /** Run in bypassPermissions; omit to use the repo's stored default. */
  skip_permissions?: boolean;
  /** The operator reviewed the repo's autorun surface (trust gate). */
  acknowledge_trust?: boolean;
  /** When `resume` names a session being written elsewhere: the operator's
   *  answer. Absent → the node refuses (409) and the console asks. */
  resume_choice?: "fork" | "in_place";
  /** Display title for the new agent (e.g. an mcc session name). */
  title?: string;
  /** Per-session harness CLI args, appended after the harness defaults. */
  extra_args?: string;
  /** Which runtime; omit for the repo's default (then the node's). */
  harness?: Harness;
  /** Aspen's posture; the adapter maps it to its own mode. */
  posture?: Posture;
  /** Target node; omit or self name = local, a peer name spawns remotely. */
  node?: string;
  /** The starter prompt: the first message once it is up (PROPOSALS-2026-11-B). */
  prompt?: string;
  /** A project (board id) to put it on first. */
  project?: string;
  /** The effort it starts at (Claude). */
  effort?: string;
  /** Make a worktree of `repo` first and start there (F5); trust.start
   *  does this and sends the spawn without it. */
  worktree?: { branch?: string };
}

/** A node's repos in the mesh-wide Library view (GET /api/mesh/repos). */
export interface MeshRepoNode {
  node: string;
  self: boolean;
  reachable: boolean;
  repos: Repo[];
}

/** One repo found by POST /api/repos/discover. */
export interface DiscoveredRepo {
  path: string;
  sessions: number;
  added: boolean;
}

/** Node settings (GET/PUT /api/settings). PUT changes only the fields it is
 *  sent, in each section too; null clears one. */
export interface NotifySettings {
  webhook?: string | null;
  command?: string | null;
  kinds?: string[] | null;
}
export interface ReplicationSettings {
  to?: string | null;
  repos?: string[];
  accept?: boolean | null;
  keep_days?: number | null;
}
/** Speech to text (docs/SPEECH.md). */
export interface SpeechSettings {
  /** Read speech on this machine. */
  on?: boolean | null;
  /** Another machine reads it for the consoles here. */
  node?: string | null;
  /** Never use the GPU. */
  cpu?: boolean | null;
}
/** The machine that reads speech, and how it is with the model. */
export interface SpeechStatus {
  machine: string;
  state: "off" | "getting" | "ready" | "failed";
  /** The model's files are there, whether it's on or not. */
  here: boolean;
  /** Bytes so far, and all of them. */
  got: number | null;
  size: number;
  error: string | null;
  running: boolean;
  /** Where it reads, once it has started. */
  on_gpu: boolean | null;
  gpu: string | null;
  gpu_failed: boolean;
}

export interface Settings {
  harness?: Record<string, { args: string }>;
  update?: UpdatePolicy;
  notify?: NotifySettings;
  replication?: ReplicationSettings;
  memory?: MemorySettings;
  speech?: SpeechSettings;
  /** Whether the node measures how Aspen behaves (docs/MEASUREMENTS.md); absent: it does. */
  measure?: boolean | null;
  /** Its owner's name, as agents and other people see it. */
  owner_name?: string | null;
  /** `closed`: agents message each other only along links. Absent: open. */
  topology?: "open" | "closed" | null;
  /** How it starts: read-only here (`aspen config listen`). */
  daemon?: { listen?: string | null };
}

/** A session template (PLUGINS.md §templates): a named recipe, mesh-wide. */
export interface TemplateSpec {
  name?: string;
  repo?: string;
  /** Which runtime; omit for the repo's default. */
  harness?: Harness;
  model?: string;
  permission?: "ask" | "skip";
  charter?: string;
  extra_args?: string;
  plugins?: { marketplace: string; plugin: string; pin?: string | null }[];
  board?: { id: string; mode: "fill" | "right" | "down" } | null;
  title?: string;
  /** The node it is for (PROPOSALS-2026-11-B §B-2); absent: anywhere. */
  node?: string;
  /** The starter prompt, sent as the first message; `{{name}}`, `{{node}}`,
   *  `{{repo}}`, `{{project}}`, `{{charter}}` are filled in. */
  prompt?: string;
  /** The effort it starts at (Claude). */
  effort?: string;
}
/** A project template (PROPOSALS-2026-11-A §5): a charter and the roles
 *  to start, each in its repo on its node. */
export interface ProjectRole {
  name: string;
  repo: string;
  node?: string;
  harness?: Harness;
  model?: string;
  effort?: string;
  charter?: string;
}
export interface ProjectTemplateSpec {
  kind: "project";
  charter?: string;
  roles: ProjectRole[];
}
export const isProjectTemplate = (t: Template): boolean => (t.spec as { kind?: string }).kind === "project";
/** A session template that can start here (PROPOSALS-2026-11-B §B-2): its
 *  node is empty or this one, its repo empty or this one (handle, folder
 *  name or path). */
export function templateFits(t: Template, node: string, repo?: { path: string; handle?: string | null }): boolean {
  if (t.deleted || isProjectTemplate(t)) return false;
  if (t.spec.node && t.spec.node !== node) return false;
  const r = t.spec.repo?.trim();
  if (!r || !repo) return true;
  const base = repo.path.replace(/[\\/]+$/, "").split(/[\\/]/).pop();
  return r === repo.handle || r === base || r === repo.path;
}
export interface Template {
  id: string;
  name: string;
  spec: TemplateSpec;
  updated_at: number;
  deleted?: boolean;
}
export interface TemplateSpawnResult {
  name: string;
  bare: string;
  node: string;
  template: string;
  board: { id: string; mode: "fill" | "right" | "down" } | null;
}

/** What a move would involve (MIGRATION.md preflight). */
export interface MovePreflight {
  source_up: boolean;
  replica?: ReplicaInfo | null;
  source?: {
    tiers: { A: number; B: number; C: number };
    files: number;
    harness: string | null;
    harness_name?: Harness;
    dirty: number;
    branch: string | null;
    busy: boolean;
    live: boolean;
  };
  target?: { counterpart: string | null; harness: string | null; harness_name?: Harness; state: string; accepting: boolean; error?: string };
  blockers: string[];
  warnings?: string[];
}

/** A replica of a peer's session held on this node (REPLICATION.md). */
export interface ReplicaInfo {
  node: string;
  agent: string;
  session_id: string;
  repo: string;
  title: string | null;
  bytes: number;
  files: number;
  as_of: number;
  held_on: string;
  has_transcript: boolean;
}

/** Notices (NOTIFICATIONS.md). */
export type NoticeKind = "turn_ended" | "question" | "permission" | "activity_settled" | "exited" | "inbox" | "mcp_failed" | "mcp_recovered" | string;
export interface Notice {
  id: number;
  ts: number;
  node: string | null;
  agent: string;
  kind: NoticeKind;
  title: string;
  body: string | null;
  link: string | null;
}
/** Usage (USAGE.md). */
export interface ModelUsage {
  input: number;
  output: number;
  cache_read: number;
  cache_create: number;
  calls: number;
  cost_usd: number | null;
}
export interface SessionUsage {
  session_id: string;
  models: Record<string, ModelUsage>;
  total: ModelUsage;
  turns: number;
  cost_usd: number | null;
  subagents: number;
  subagent_tokens: number;
  first_ts: string | null;
  last_ts: string | null;
  lines_added: number | null;
  lines_removed: number | null;
  /** Questions to the agent's side copies, counted in the figures above. */
  side?: { asked: number; cost_usd: number; priced: number };
}
export interface UsageRow {
  agent: string;
  node: string | null;
  repo: string;
  channel: string;
  title: string | null;
  session_id: string;
  live: boolean;
  usage: SessionUsage;
  /** The chosen range: what its turns cost, how many there were, and how
   *  many the runtime priced (absent from a node before v0.76). */
  window: { cost_usd: number; turns: number; priced?: number };
}
/** Rows whose runtime reported usage. A node before v0.68.1 sends
 *  `usage: null` for a session whose file it can't read yet (a new Codex
 *  session before its first turn is written). */
export function withUsage(rows: UsageRow[]): UsageRow[] {
  return rows.filter((r) => r.usage != null && typeof r.usage === "object");
}

export interface NoticesPage {
  notices: Notice[];
  cursors: Record<string, number>;
}

export interface BusSendRequest {
  to: string;
  body: string;
  urgency?: Urgency;
  thread?: string;
  record?: string;
}

/** A skill or slash-command file found under a repo's `.claude/` tree. */
export interface SkillEntry {
  name: string;
  rel: string;
  kind: "skill" | "command";
  description: string | null;
}

export interface SkillSaveResult {
  ok: boolean;
  /** Live sessions in the repo that were reloaded (when `reload` was set). */
  reloaded_sessions: number;
}

export interface PermissionAnswer {
  allow: boolean;
  /** Shown to the model on deny. */
  message?: string;
  /** Replacement tool input on allow — for questions, {questions, answers, response?} per §7.6. */
  updated_input?: unknown;
  /** "Always allow": echo the prompt's `suggestions` verbatim. */
  updated_permissions?: unknown;
  /** Which of the prompt's `decisions` this is. */
  decision_id?: string;
}

/** A channel the operator can address (GET /api/channels). */
export interface Channel {
  name: string;
  kind: "repo" | "custom";
  topic: string | null;
  /** member addresses (bare names, `name@node`, or `operator`) */
  members: string[];
  member_count: number | null;
  /** The channel's last message, unix seconds (v0.62); absent from older
   *  nodes and for a channel with no message. */
  last_at?: number | null;
}

/** One logical channel post — a fan-out collapsed to a single entry. */
export interface ChannelPost {
  post: string;
  sender: string;
  urgency: Urgency;
  body: string;
  thread: string | null;
  record: string | null;
  created_at: number;
  recipients: number;
  delivered: number;
  ingested: number;
}

/** A session in the mesh-wide activity snapshot. */
export interface ActivitySession {
  name: string;
  node: string;
  channel: string;
  repo: string | null;
  title?: string | null;
  live: boolean;
  turn_state: TurnState | null;
  busy_since?: number | null;
  last_tool?: string | null;
  pending: number;
  remote: boolean;
}

export interface Activity {
  sessions: ActivitySession[];
  trail: BusMessage[];
  inbox: number;
  /** Likely-waiting-on inference from the trail (honest heuristic). */
  waiting: WaitingEdge[];
}

/** One open permission prompt / question, mesh-wide (GET /api/needs). */
export interface OpenPrompt {
  /** `name` locally, `name@node` for remote agents — answer via that name. */
  agent: string;
  /** null = this node. */
  node: string | null;
  request_id: string;
  tool_name: string;
  input: unknown;
  /** PermissionUpdate[] from the CLI — echo verbatim as updated_permissions for "always allow". */
  suggestions: unknown;
  asked_at: number;
  is_question: boolean;
  prompt_kind?: PromptKind;
  tool_kind?: ToolKind;
  /** The bounded answers this prompt takes, in order; empty = allow/deny only. */
  decisions?: DecisionOption[];
  /** For question prompts: the harness's question payload. */
  questions?: unknown;
}

/** A session that happened to an agent outside Aspen (adoption.rs): a
 *  fork of its session, or its session driven from a terminal. */
export interface Adoption {
  id: number;
  repo: string;
  session_id: string;
  kind: "fork" | "resumed";
  /** The agent it relates to (`name@repo`, `@node` appended for peers). */
  of_agent: string | null;
  parent_session: string | null;
  fork_message: string | null;
  title: string | null;
  entrypoint: string | null;
  first_seen: number;
  resolved: "carry" | "split" | "ignore" | "revive" | null;
  resolved_at: number | null;
  resolved_as: string | null;
  node: string | null;
}

/** A memory conflict (MEMORY.md): both nodes edited a memory file. */
export interface MemoryConflict {
  node: string | null;
  repo: string;
  handle: string;
  rel: string;
  from: string;
  /** `repo`: an agent moved here from that repo on the same node; `node`: sync or a move from that node. */
  from_kind?: "repo" | "node";
  copy: string;
  at: number;
}
export interface Needs {
  prompts: OpenPrompt[];
  inbox: (BusMessage & { node: string | null })[];
  adoptions?: Adoption[];
  memory?: MemoryConflict[];
  /** Sign-ins that ended, end soon, or wait for you to confirm the account. */
  signin?: (SignInStatus & { node: string; self: boolean })[];
  /** Nodes that can't write to their data folder: `said` in plain words, `error` the system's own. */
  disk?: { node: string; since: number; said: string; error: string }[];
  /** Runtime updates that ended badly, until dismissed. `said`: the ending in words. */
  runtimes?: (RuntimeRun & { node: string; said: string })[];
  /** Organizations whose controller asks a node for a sign-in (`aspen login` again). */
  /** Organizations that ask this node for a sign-in, or say it is out of them (`stopped`: `removed`, `unknown_machine`, or `person_inactive`). */
  org_sign_in?: { node: string; mesh: string; name: string; url: string; message: string; stopped?: string | null }[];
  /** Organizations whose terms wait for the node's owner; `refused` is the controller's message when it stopped renewing until then. */
  org_terms?: { node: string; mesh: string; name: string; terms: OrgTerms | null; refused: string | null }[];
  /** Newer versions an organization asks for, when the node's owner decides or the organization stopped renewing until then. */
  org_fleet?: { node: string; mesh: string; name: string; notice: OrgFleet | null; refused: string | null }[];
  /** Trust-class actions done from a console, on any node (Part 2 §5.3). */
  trust?: Notice[];
  /** Work items assigned to you that aren't done (Part 2 §5.6). */
  work?: (WorkItem & { project_name?: string })[];
  /** Open requests to projects where you are owner or builder. */
  requests?: (WorkItem & { project_name?: string })[];
  /** Which nodes answered, and how long ago (PROPOSALS-2026-11-D §D-2). */
  nodes?: MeshAnswer[];
}
/** One node's part in a mesh-wide answer. */
export interface MeshAnswer {
  node: string;
  self: boolean;
  /** Seconds since its answer; null when it has not answered. */
  age: number | null;
  answered?: boolean;
  /** Linked now; when not, its mail is its last known. */
  linked?: boolean;
}
/** One measured figure (docs/MEASUREMENTS.md): how often, how much in all,
 *  and how many in each of the entry's ranges, then above them. */
export interface Figure {
  n: number;
  sum?: number;
  ranges?: number[];
}
export interface MeasureEntry {
  name: string;
  unit: string;
  ranges: number[];
  labels: string[];
  asks: string;
}
export interface MeasuredWeek {
  week: string;
  by_version: Record<string, { since: number; until: number; figures: Record<string, Record<string, Figure>> }>;
}
export interface MeasuredNode extends MeshAnswer {
  /** Its version doesn't measure. */
  older?: boolean;
  /** Null when it hasn't answered. */
  on: boolean | null;
  weeks: MeasuredWeek[];
}
/** `GET /api/mesh/report`: Markdown, and the name to save it under. */
export interface MeasuredReport {
  name: string;
  text: string;
  machines: number;
}
/** `GET /api/mesh/measurements`. */
export interface MeshMeasurements {
  this_week: string;
  last_week: string;
  list: MeasureEntry[];
  nodes: MeasuredNode[];
}
/** Where a library skill applies (PROPOSALS-2026-11-F). */
export interface SkillScope {
  kind: "everywhere" | "node" | "repo" | "project" | "agent";
  value?: string;
}
/** A skill in the mesh's library: every Claude agent it applies to sees it as `aspen:<name>`. */
export interface LibrarySkill {
  id: string;
  name: string;
  description: string | null;
  body: string | null;
  scopes: SkillScope[];
  updated_at: number;
}
/** A message to the operator (PROPOSALS-2026-11-D): kept, read or unread. */
export type MailItem = BusMessage & { node: string; self: boolean; uuid?: string };
export interface OperatorMail {
  mail: MailItem[];
  unread: number;
  nodes: MeshAnswer[];
}
export interface MemorySettings {
  sync?: boolean;
}

export interface DmPair {
  a: string;
  b: string;
  last_at: number;
  messages: number;
}


export interface PeerHealth {
  last_error: string | null;
  last_error_at: number | null;
  last_up: number | null;
  last_down: number | null;
  last_roster: number | null;
  version: string | null;
  sha: string | null;
  fingerprint: string | null;
  /** Servicing, from the peer's roster. */
  update_available?: string | null;
  service_state?: "ready" | "draining" | "updating" | "evacuating" | null;
  service_detail?: string | null;
  policy?: string | null;
  inventory?: Inventory | null;
  last_outcome?: Partial<UpdateOutcome> | null;
}

export type Whose = "you" | "other" | "service";

export interface MeshPeer {
  node: string;
  /** With no link: the agents its last roster had running under a host,
   *  which keep running without a node (PROPOSALS-2026-12-A §H-3). */
  no_node?: string[];
  /** Which mesh the peer is in (MESHES.md). */
  mesh?: string | null;
  /** Whose machine it is: `service` is an organization's own. Null when the
   *  certificates don't name people; absent before 0.85.1. */
  whose?: Whose | null;
  url: string | null;
  /** That node's console, derived from its dial URL (a guess when headless). */
  console_url?: string | null;
  link_up: boolean;
  agents: number;
  fingerprint?: string;
  /** The peer holds the mesh's root key — certify happens there. */
  has_root?: boolean | null;
  /** "direct" or "relay:<url>" while linked. */
  link_kind?: string | null;
  /** Where the peer says it can be reached (empty = a spoke by choice). */
  advertised?: { dial_urls: string[]; relay_urls: string[]; https_urls?: string[]; hint?: string | null } | null;
  /** Every URL this node may dial for the peer, with reach memory:
   *  consecutive failures, seconds of backoff left, last success. */
  candidates?: DialCandidate[] | null;
  health?: PeerHealth;
}

export interface DialCandidate {
  url: string;
  fails: number;
  retry_in_secs: number;
  last_ok: number | null;
  last_error: string | null;
}

/** A queued mesh change (the console authors; `aspen mesh apply` executes). */
export interface MeshProposal {
  id: string;
  kind: "enroll" | "certify" | "join" | "peers_add" | "relay" | "init" | "peers_remove" | "leave" | string;
  args: Record<string, unknown>;
  created_at: number;
  source: string;
}
export interface MeshOutcome {
  id: string;
  kind: string;
  ok: boolean;
  message: string;
  artifact?: string | null;
  applied_at: number;
}
export interface MeshPending {
  proposals: MeshProposal[];
  outcomes: MeshOutcome[];
}

export interface MeshMembership {
  mesh: string;
  primary: boolean;
  policy: "full" | "observe" | string;
  peers: string[];
  relays: string[];
  root_here: boolean;
  /** The mesh's TLS certificate authority, once the root minted one (TLS.md). */
  tls_ca?: { fingerprint: string; not_after: number | null } | null;
  /** A membership made with `aspen login`: the organization's controller. */
  controller?: OrgController | null;
  /** What the node last told that controller about itself, exactly as sent (after 0.77.0). */
  report?: { at: number; report: unknown } | null;
  /** The organization's terms on the node (after 0.77.0). Null when it has none. */
  terms?: OrgTerms | null;
  /** The newer versions its organization asks for (after 0.77.0). Null when the node has them. */
  fleet?: OrgFleet | null;
}

/** An organization's fleet notice, as far as a node is behind it. */
export interface OrgFleet {
  serial: number;
  /** The node updates by itself: the owner accepted `updates: managed`. */
  managed: boolean;
  urgent: boolean;
  by: number | null;
  /** After `by`, the organization stops renewing the node's certificate. */
  required: boolean;
  note: string;
  /** The node runs from a container image, so a new image brings updates. */
  from_image: boolean;
  /** `what` is `aspen` or a runtime. */
  items: OrgFleetItem[];
}

export interface OrgFleetItem {
  what: string;
  installed: string;
  wants: string;
  /** An update on its way: it waits for a quiet moment, or it runs. */
  state?: "waiting" | "updating" | null;
  /** How Aspen's last update ended, when it didn't work. A runtime's shows on its own. */
  failed?: { to: string; rolled_back: boolean; error: string | null } | null;
}

/** What an organization asks of a node, in the node's own words. Accepted only in a shell on the node. */
export interface OrgTerms {
  accepted: { serial: number; at: number; words: string[] } | null;
  /** Terms that wait for the node's owner; `words` says only what changes. */
  open: {
    serial: number;
    words: string[];
    /** Terms the node's release doesn't know: update Aspen first. */
    unknown: string[];
    accept_by: number | null;
    /** After `accept_by`, the organization stops renewing the node's certificate. */
    required: boolean;
    note: string;
    command: string;
  } | null;
}

/** An organization membership's controller (proposals 2026-12-K). */
export interface OrgController {
  url: string;
  name: string;
  renew_every: number;
  renewed_at: number;
  /** When this node's certificate in the organization ends. */
  until: number | null;
  /** The controller asked for a sign-in: run `aspen login <url>` again. */
  needs_sign_in: string | null;
  /** The organization said this node is out of it: renewal and its relays stop until `aspen login`. The node's own words. */
  stopped: string | null;
  /** Why: `removed`, `unknown_machine`, or `person_inactive`. */
  stopped_code?: string | null;
  /** The controller renews no more until the node's owner accepts its terms. */
  terms_refused?: string | null;
  /** The controller renews no more until the node has the versions it asks for. */
  behind_refused?: string | null;
  dev: boolean;
}

/** `GET /api/tls` (TLS.md §5). */
export interface TlsStatus {
  mesh: string | null;
  root_here: boolean;
  ca: { mesh: string; fingerprint: string; not_after: number | null; root_sig_ok: boolean | null; here: boolean; pem: string; urls?: { crt: string; mobileconfig: string } | null } | null;
  leaf: { names: string[]; not_before: number; not_after: number; fingerprint: string; issuer: string; covers_current_names: boolean; serving: boolean } | null;
  names: string[];
  https_port: number | null;
  separate_port: boolean;
  last_error: string | null;
  last_attempt: number | null;
  last_ok: number | null;
  /** This computer's trust stores (the node's computer, not the browser's unless they are one). */
  stores?: TrustStore[];
}
export interface TrustStore {
  id: string;
  label: string;
  installed: boolean | null;
  writable: boolean;
  needs_terminal: boolean;
  detail: string;
  command: string | null;
}
export interface TrustOutcome {
  id: string;
  ok: boolean;
  detail: string;
}
export interface MeshInfo {
  in_mesh: boolean;
  mesh?: string;
  /** Every mesh this node is in (MESHES.md), the primary first. */
  meshes?: MeshMembership[];
  multi_mesh?: boolean;
  node: string;
  identity?: {
    node: string;
    fingerprint: string;
    certified: boolean;
    cert_blob?: string | null;
    enroll_blob?: string | null;
    version?: string;
    sha?: string;
    has_root?: boolean;
    root_key_path?: string | null;
    /** What this node tells peers about reaching it; empty = spoke. */
    advertised?: { dial_urls: string[]; relay_urls: string[]; https_urls?: string[]; hint?: string | null };
  } | null;
  root_public?: string;
  peers?: MeshPeer[];
  relay?: {
    url: string | null;
    connected_at: number | null;
    /** Every configured relay with its client state. */
    relays?: {
      url: string;
      connected_at: number | null;
      last_error: string | null;
      last_error_at: number | null;
      /** Who else the relay says is present (the first thing to check when two nodes on one relay don't see each other). */
      present?: string[];
      /** The node hosting this relay, when it is a node. */
      host?: string | null;
    }[];
    /** Relays peers host, learned from their rosters (not configured). */
    discovered?: { url: string; from: string; connected_at: number | null }[];
    /** Bus rows handed to a relay mailbox, awaiting the peer's ack. */
    mailed?: number;
    hosted_path?: string;
    hosted_present?: string[];
    /** Mail waiting in this node's own relay: recipient → items. */
    hosted_waiting?: Record<string, number>;
  };
  pending?: MeshPending;
}

/** POST /api/mesh/inspect — what a pasted blob is and would do here. */
export interface BlobInfo {
  kind: "enroll" | "bundle" | "cert";
  node: string;
  mesh?: string;
  fingerprint: string;
  certifier?: string;
  certifier_fingerprint?: string;
  certifier_url?: string | null;
  relay?: string | null;
  warnings: string[];
  next: string;
}

/** { handshake, inventory } — the runtime's own view of a session. */
export interface RuntimeInfo {
  handshake: {
    commands?: { name: string; description?: string; argumentHint?: string }[];
    models?: unknown[];
    output_style?: string;
    [k: string]: unknown;
  } | null;
  inventory: Record<string, unknown> | null;
  /** Which runtime, and what it can do (HARNESSES.md). */
  harness?: Harness;
  capabilities?: HarnessCapabilities;
  /** The harness's own modes, for the mode select. */
  modes?: { id: string; label: string; hint?: string; posture?: Posture | null }[];
  /** The neutral runtime info: model, mode, models, commands, skills. */
  runtime?: {
    model?: string | null;
    mode?: string | null;
    models?: unknown[];
    commands?: unknown[];
    skills?: { name?: string; description?: string | null; path?: string; scope?: string }[];
    context_window?: number | null;
  } | null;
}

export interface WaitingEdge {
  agent: string;
  on: string;
  since: number;
  snippet: string;
}

/** The repo's autorun surface, shown by the trust gate before first spawn. */
export interface RepoAutorun {
  hooks: string[];
  mcp_servers: string[];
  skills: string[];
  plugins: string[];
  has_autorun: boolean;
}

export class ApiError extends Error {
  readonly status: number;
  /** The parsed JSON body, when the server sent one (structured refusals
   *  like the trust gate and live-elsewhere carry their details here). */
  readonly body: Record<string, unknown> | null;

  constructor(status: number, message: string, body: Record<string, unknown> | null = null) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.body = body;
  }
}

/** The node token. A daemon listening beyond loopback requires it on every
 *  API call; the console URL carries it once (`?token=…`), we keep it for
 *  the session (per origin) and send it as a header from then on. Loopback
 *  daemons need none, and a stale token is simply ignored by them. */
const TOKEN_KEY = "aspen.token";
export function nodeToken(): string | null {
  try {
    const fromConnection = connectionToken();
    if (fromConnection) return fromConnection;
    const fromUrl = new URLSearchParams(window.location.search).get("token");
    if (fromUrl) {
      sessionStorage.setItem(TOKEN_KEY, fromUrl);
      localStorage.setItem(TOKEN_KEY, fromUrl);
      return fromUrl;
    }
    return sessionStorage.getItem(TOKEN_KEY) ?? localStorage.getItem(TOKEN_KEY);
  } catch {
    return null;
  }
}

/** Server clock minus browser clock, in seconds, from the `Date` header
 *  of every response. Elapsed-time displays use `serverNow()` so a browser
 *  whose clock drifts from the node (WSL vs Windows, a laptop vs a server)
 *  still shows "running 42s" rather than "0s". */
let clockSkew = 0;
export function serverNow(): number {
  return Date.now() / 1000 + clockSkew;
}
function noteServerDate(res: Response): void {
  const d = res.headers.get("date");
  if (!d) return;
  const t = Date.parse(d);
  if (Number.isFinite(t)) clockSkew = (t - Date.now()) / 1000;
}

/** The console-as-peer tunnel (tunnel.ts): when on, every request goes
 *  through the relay to the attached node instead of this origin. */
import type { JoinChecks, JoinChoice, JoinRun, JoinsAnswer, JoinSince, JoinWaits } from "./joins";
import type { SayAnswer, SayBody } from "./speech/dictation";
import { feedOpens } from "./feed";
import { CHANGES, tunnel } from "./tunnel";
import { sendWith, timed, type Sent } from "./measure";
/** Hosted console: a direct connection prefixes every request (connections.ts). */
import { apiBase, connectionToken } from "./connections";

/** How much history one transcript request asks for (bytes of JSON). */
export const TRANSCRIPT_PAGE_BYTES = 8 * 1024 * 1024;

/** A response, however it came (relay tunnel or fetch): a non-2xx status
 *  throws ApiError with the body's `error`/`message` when it is JSON;
 *  otherwise the JSON body. One copy (there were two; the 2026-10 quality
 *  pass). */
function finish<T>(status: number, statusText: string, text: string): T {
  if (status < 200 || status >= 300) {
    let detail = text.trim();
    let parsedBody: Record<string, unknown> | null = null;
    try {
      const parsed: unknown = JSON.parse(text);
      if (parsed && typeof parsed === "object") {
        parsedBody = parsed as Record<string, unknown>;
        const msg = parsedBody["error"] ?? parsedBody["message"];
        if (typeof msg === "string" && msg) detail = msg;
      }
    } catch {
      // plain-text body; keep as-is
    }
    throw new ApiError(status, detail || `${status}${statusText ? ` ${statusText}` : ""}`, parsedBody);
  }
  if (!text) return {} as T;
  return JSON.parse(text) as T;
}

/** An answer of any status, as text. */
interface Answer {
  status: number;
  statusText: string;
  text: string;
}

/** A repository's work that's only on its machine. */
export interface BackupWork {
  path: string;
  uncommitted: number;
  unpushed: number;
  included: boolean;
}

/** One thing a restore does to a project. */
export interface BackupStep {
  why: "gone" | "changed" | "added";
  what: string;
  name: string;
}

export interface BackupProject {
  id: string;
  name: string;
  library: boolean;
  state: "here" | "deleted" | "missing" | "elsewhere";
  mesh?: string;
  steps: BackupStep[];
  lost: string[];
  mark: string;
}

/** An open backup, against how things are now. */
export interface BackupPlan {
  session: string;
  id: string;
  node: string;
  at: number;
  projects: BackupProject[];
  /** Projects it was made without, with the organization's mesh. */
  theirs: [string, string][];
  agents: { name: string; repo: string; there: boolean }[];
  conversations: number;
  templates: string[];
  skills: string[];
}

export interface BackupRestored {
  run: string;
  at: number;
  back: boolean;
  backup: string;
  safety: string | null;
  projects: { id: string; name: string; did: number; lost: string[] }[];
  agents: string[];
  conversations: number;
  shared: number;
  failed: [string, string][];
}

export interface BackupState {
  node: string;
  /** An organization's project home. */
  home: boolean;
  dir: string | null;
  /** Whether the folder is there now, and why it can't be read. */
  there: boolean | null;
  place_error: string | null;
  /** How it reaches cloud storage, without the secret. */
  cloud: { endpoint: string | null; region: string | null; id: string | null } | null;
  same_disk: boolean | null;
  /** The recovery key's id, and its public half. */
  key: string | null;
  public: string;
  key_at: number | null;
  nightly: boolean;
  days: number;
  weeks: number;
  work: string[];
  /** The meshes it has the root key of. */
  roots: string[];
  good: number | null;
  last: {
    run: string;
    at: number;
    took: number;
    id: string | null;
    error: string | null;
    folder: string | null;
    files: number;
    bytes: number;
    written: number;
    same_disk: boolean;
    missing: [string, string][];
    /** Projects an organization has, with its mesh. */
    theirs: [string, string][];
    work: BackupWork[];
  } | null;
  running: { run: string; since: number; bytes: number } | null;
  /** Newest first. */
  history: { id: string; at: number | null; files?: number; bytes?: number; written?: number; missing?: number; why?: string | null }[];
  size: number | null;
  /** Other folders beside its own, with their backups. */
  others: { part: string; ids: string[] }[];
  restoring: { run: string; since: number; step: string } | null;
  restored: BackupRestored | null;
}

export interface MeshBackup {
  node: string;
  nodes: {
    node: string;
    self: boolean;
    up: boolean;
    whose?: Whose | null;
    said?: BackupState;
    error?: string;
    /** What a machine that's off last said. */
    known?: { good: number | null; dir: string | null; key: string | null };
  }[];
}

/** Lists that several views ask for in the same moment, when the node says
 *  they changed: one call answers them all. */
const TOGETHER = new Set(["/api/boards", "/api/needs"]);
const together = new Map<string, { at: number; answer: Promise<Answer> }>();

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  if (init?.method && init.method !== "GET") {
    // What was asked before a change doesn't answer what is asked after it.
    together.clear();
    return ask(path, init).then((r) => finish<T>(r.status, r.statusText, r.text)).finally(() => together.clear());
  }
  if (!init && TOGETHER.has(path)) {
    const had = together.get(path);
    const r = had && Date.now() - had.at < 50 ? had.answer : ask(path);
    if (r !== had?.answer) together.set(path, { at: Date.now(), answer: r });
    const { status, statusText, text } = await r;
    return finish<T>(status, statusText, text);
  }
  const r = await ask(path, init);
  return finish<T>(r.status, r.statusText, r.text);
}

function ask(path: string, init?: RequestInit): Promise<Answer> {
  const linked = !tunnel.enabled || tunnel.state === "up";
  return timed(init?.method ?? "GET", path, linked, async () => {
    const { via, ...value } = await answer(path, init);
    return { via, status: value.status, value };
  });
}

async function answer(path: string, init?: RequestInit): Promise<Answer & { via: "direct" | "relay" }> {
  if (tunnel.enabled) {
    let r: { status: number; body?: string; body_b64?: string; direct?: boolean };
    try {
      const h: Record<string, string> = {};
      new Headers(init?.headers ?? {}).forEach((v, k) => {
        h[k] = v;
      });
      r = await tunnel.http(init?.method ?? "GET", path, typeof init?.body === "string" ? init.body : undefined, h);
    } catch (e) {
      throw new ApiError(0, e instanceof Error ? e.message : "tunnel error");
    }
    const text = r.body ?? (r.body_b64 ? atob(r.body_b64) : "");
    return { via: r.direct ? "direct" : "relay", status: r.status, statusText: "", text };
  }
  let res: Response;
  try {
    const token = nodeToken();
    const headers = new Headers(init?.headers ?? {});
    if (token) headers.set("X-Aspen-Token", token);
    res = await fetch(apiBase() + path, { ...init, headers });
    noteServerDate(res);
  } catch (e) {
    throw new ApiError(0, e instanceof Error ? e.message : "network error");
  }
  return { via: "direct", status: res.status, statusText: res.statusText, text: await res.text() };
}

// `keepalive`: what a closing page sends still goes out.
sendWith((items: Sent[]) =>
  request<{ on: boolean }>("/api/measure", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ items }), keepalive: document.hidden }),
);

function post<T>(path: string, body?: unknown): Promise<T> {
  return request<T>(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
}

const enc = encodeURIComponent;

const whichQuery = (w: StandardWhich) => ("draft" in w ? `draft=${enc(w.draft)}` : "library" in w ? `name=${enc(w.name)}&library=${enc(w.library)}` : `name=${enc(w.name)}&version=${w.version}`);

/** A library changed here: its page and the rail's badge follow at once. */
function saidLibraries<T>(r: T): T {
  window.dispatchEvent(new Event("aspen:libraries"));
  return r;
}

/** What the other names on a transcript get when one keeps it. */
export type OthersGet = "copy" | "fresh" | "merge";

/** Bytes at an API path, as a Blob with its media type: through the
 *  tunnel when attached, else straight from the node. */
/** A tunnel answer's body, as the bytes it stands for. */
function tunnelBlob(r: { status: number; content_type?: string; body?: string; body_b64?: string }): Blob {
  if (r.status < 200 || r.status >= 300) return finish<Blob>(r.status, "", r.body ?? "");
  const type = r.content_type ?? "application/octet-stream";
  if (r.body_b64) {
    const bin = atob(r.body_b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return new Blob([bytes], { type });
  }
  return new Blob([r.body ?? ""], { type });
}

/** A file through the tunnel, in pieces: one answer has 20 seconds and a
 *  size limit, which a big file on a phone's connection goes past.
 *  `onProgress` answers false to stop. A node from before v0.83 doesn't
 *  know pieces and sends the whole file at the first ask. */
export async function inPieces(
  piece: (from: number, to: number) => Promise<{ status: number; blob: Blob }>,
  size: number,
  onProgress?: (got: number, size: number) => boolean | void,
): Promise<Blob> {
  const first = await piece(0, Math.min(PIECE, size));
  if (first.status !== 206) return first.blob;
  const parts: Blob[] = [first.blob];
  const starts: number[] = [];
  for (let at = PIECE; at < size; at += PIECE) starts.push(at);
  let got = first.blob.size;
  let next = 0;
  let stopped = onProgress?.(got, size) === false;
  const lane = async () => {
    while (!stopped && next < starts.length) {
      const i = next++;
      const from = starts[i];
      const to = Math.min(from + PIECE, size);
      try {
        const r = await piece(from, to);
        if (r.status !== 206 || r.blob.size !== to - from) throw new Error("The file changed while it downloaded. Download it again.");
        parts[i + 1] = r.blob;
      } catch (e) {
        stopped = true;
        throw e;
      }
      got += to - from;
      if (onProgress?.(got, size) === false) stopped = true;
    }
  };
  await Promise.all([lane(), lane(), lane()]);
  if (stopped) throw new Error("stopped");
  return new Blob(parts, { type: first.blob.type });
}

function tunnelPieces(url: string, size: number, onProgress?: (got: number, size: number) => boolean | void): Promise<Blob> {
  return inPieces(
    async (from, to) => {
      const r = await tunnel.http("GET", url, undefined, { range: `bytes=${from}-${to - 1}` });
      return { status: r.status, blob: tunnelBlob(r) };
    },
    size,
    onProgress,
  );
}

async function blobAt(p: string): Promise<Blob> {
  if (tunnel.enabled) return tunnelBlob(await tunnel.http("GET", p));
  const token = nodeToken();
  const headers = new Headers();
  if (token) headers.set("X-Aspen-Token", token);
  const res = await fetch(`${apiBase()}${p}`, { headers });
  if (!res.ok) return finish<Blob>(res.status, res.statusText, await res.text());
  return res.blob();
}

let lastBoards: Board[] = [];
/** A project as the last list had it, to show while a new list is on its
 *  way (w-f369). */
export const knownBoard = (id: string): Board | null => lastBoards.find((b) => b.id === id) ?? null;

export const api = {
  node: () => request<NodeInfo>("/api/node"),

  agents: () => request<Agent[]>("/api/agents"),
  startAgent: (req: StartAgentRequest) => post<Agent>("/api/agents", req),
  deleteAgent: (name: string) =>
    request<Record<string, never>>(`/api/agents/${enc(name)}`, { method: "DELETE" }),
  /** `choice` answers the live-elsewhere gate (409) the same way a start does. */
  revive: (name: string, choice?: "fork" | "in_place") =>
    post<Agent>(`/api/agents/${enc(name)}/revive`, choice ? { resume_choice: choice } : {}),
  /** Branch here: bookmark the current tip, fork, move the head (carry) —
   *  or, with `as`, start the fork as a NEW agent and keep this one (split).
   *  Returns the agent that continues on the fork. */
  branch: (name: string, label?: string, at?: string, as?: string) =>
    post<Agent>(`/api/agents/${enc(name)}/branch`, {
      ...(label ? { label } : {}),
      ...(at ? { at } : {}),
      ...(as ? { as } : {}),
    }),
  /** Move a name onto a transcript: it relaunches on a branch of it; the
   *  transcript it was on is kept as an earlier point. */
  moveTo: (name: string, session: string, at?: string) =>
    post<Agent>(`/api/agents/${enc(name)}/move-to`, { session, ...(at ? { at } : {}) }),
  /** Two names on one transcript: `name` keeps it; each other name gets
   *  its own copy (a branch, started and waiting), a fresh start, or is
   *  folded into it (everything that named it names `name`). */
  keepTranscript: (name: string, othersGet: OthersGet) =>
    post<{ others: string[] }>(`/api/agents/${enc(name)}/keep-transcript`, { others_get: othersGet }),
  /** Rename a stopped name; answers the new key. */
  rename: (name: string, to: string) => post<{ name: string; bare: string }>(`/api/agents/${enc(name)}/rename`, { to }),
  /** Undo a branch before its first turn: the name goes back in place. */
  undoBranch: (name: string) => post<Agent>(`/api/agents/${enc(name)}/branch/undo`, {}),
  bookmarks: (name: string) => request<BookmarksInfo>(`/api/agents/${enc(name)}/bookmarks`),
  resolveAdoption: (id: number, action: Adoption["resolved"] & string, name?: string, node?: string | null) =>
    post<{ ok: boolean; agent?: string }>(`/api/adoptions/${id}`, {
      action,
      ...(name ? { name } : {}),
      ...(node ? { node } : {}),
    }),
  deleteBookmark: (name: string, id: number) =>
    request<{ ok: boolean }>(`/api/agents/${enc(name)}/bookmarks/${id}`, { method: "DELETE" }),

  /** `queued` (HTTP 202) when the agent's node is unreachable right now:
   *  the text went on the bus and delivers when the link returns. */
  sendMessage: (name: string, text: string, attachments?: OutgoingAttachment[]) =>
    post<{ uuid?: string; queued?: boolean; note?: string }>(`/api/agents/${enc(name)}/message`, {
      text,
      attachments: attachments && attachments.length ? attachments : undefined,
    }),
  interrupt: (name: string) =>
    post<Record<string, never>>(`/api/agents/${enc(name)}/interrupt`),
  /** The agent's repo changes (F4): uncommitted, or the branch against its base. */
  changes: (name: string, source: ChangeSource) =>
    request<ChangeList>(`/api/agents/${enc(name)}/changes?source=${source}`),
  changesDiff: (name: string, source: ChangeSource, path: string) =>
    request<ChangeDiff>(`/api/agents/${enc(name)}/changes/diff?source=${source}&path=${encodeURIComponent(path)}`),
  /** The agent's queued messages, in order. */
  queue: (name: string) => request<{ queue: QueuedInput[]; notes?: { at: number; text: string }[] }>(`/api/agents/${enc(name)}/queue`),
  queueAct: (name: string, act: QueueAction) => post<{ queue: QueuedInput[] }>(`/api/agents/${enc(name)}/queue`, act),
  /** Continue at the usage limit's reset, or not, for this pause. */
  limitContinue: (name: string, on: boolean) =>
    post<{ limit: UsageLimitState }>(`/api/agents/${enc(name)}/limit/continue`, { on }),
  answerPermission: (name: string, requestId: string, answer: PermissionAnswer) =>
    post<Record<string, never>>(
      `/api/agents/${enc(name)}/permission/${enc(requestId)}`,
      answer,
    ),
  /** A page of history (the newest ~8 MB, or the page before `before`),
   *  or the delta after `after` when it fits. `earlier` is the cursor for
   *  the page before, null when this reaches the start. A node before
   *  v0.49.1 answers whole (no `earlier`). Anything that is not a list of
   *  items is an error, never an empty history (an over-cap relay reply
   *  once arrived as `{}`). */
  transcriptPage: async (name: string, opts: { after?: string | null; before?: string | null } = {}) => {
    const q = new URLSearchParams({ tail_bytes: String(TRANSCRIPT_PAGE_BYTES) });
    if (opts.after) q.set("after", opts.after);
    if (opts.before) q.set("before", opts.before);
    const r = await request<unknown>(`/api/agents/${enc(name)}/transcript?${q}`);
    if (Array.isArray(r)) return { items: r as HistoryItem[], after_found: false, earlier: null as string | null };
    const o = r as { items?: unknown; after_found?: unknown; earlier?: unknown } | null;
    if (!o || !Array.isArray(o.items)) {
      throw new ApiError(502, "the node sent no history (the reply was empty or not a list — possibly too large for the relay)");
    }
    return {
      items: o.items as HistoryItem[],
      after_found: o.after_found === true,
      earlier: typeof o.earlier === "string" ? o.earlier : null,
    };
  },
  artifacts: (name: string) => request<Artifact[]>(`/api/agents/${enc(name)}/artifacts`),
  activities: (name: string) => request<Activity[]>(`/api/agents/${enc(name)}/activities`),
  /** One workflow run: phases, agents, results, logs (PROPOSALS-2026-09-O §2.3). */
  workflow: (name: string, run: string) => request<WorkflowRun>(`/api/agents/${enc(name)}/workflows/${enc(run)}`),
  processes: (name: string) => request<{ pid: number | null; processes: ProcessInfo[] }>(`/api/agents/${enc(name)}/processes`),
  processStop: (name: string, what: { activity?: string; pid?: number }) =>
    post<{ ok: boolean; pid: number; cmdline: string }>(`/api/agents/${enc(name)}/processes/stop`, what),
  mcp: (name: string, refresh = false) => request<McpList>(`/api/agents/${enc(name)}/mcp${refresh ? "?refresh=1" : ""}`),
  mcpReconnect: (name: string, server: string) =>
    post<{ ok: boolean; error?: string; servers: McpServerState[] }>(`/api/agents/${enc(name)}/mcp/${enc(server)}/reconnect`, {}),
  mcpToggle: (name: string, server: string, enabled: boolean) =>
    post<{ ok: boolean; servers: McpServerState[] }>(`/api/agents/${enc(name)}/mcp/${enc(server)}/toggle`, { enabled }),
  mcpAuth: (name: string, server: string) => post<{ url?: string | null; requires_user: boolean }>(`/api/agents/${enc(name)}/mcp/${enc(server)}/auth`, {}),
  mcpAdd: (name: string, server: string, config: Record<string, unknown>) =>
    post<{ ok: boolean; servers: McpServerState[] }>(`/api/agents/${enc(name)}/mcp`, { name: server, config }),
  harnessDefaults: () => request<HarnessDefaultsView>("/api/harness-defaults"),
  putHarnessDefault: (scope: string, harness: string, args: string, compactWindow?: number | null) =>
    request<{ ok: boolean }>("/api/harness-defaults", { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ scope, harness, args, compact_window: compactWindow ?? null }) }),
  deleteHarnessDefault: (scope: string, harness: string) =>
    request<{ ok: boolean }>("/api/harness-defaults", { method: "DELETE", headers: { "content-type": "application/json" }, body: JSON.stringify({ scope, harness }) }),
  fleetActivities: () => request<FleetActivityItem[]>("/api/activities"),
  /** Every node's sessions, and which nodes have answered (a node before
   *  v0.76 answers with the rows alone, once every node has). */
  usage: (from: number) =>
    request<UsageRow[] | { rows: UsageRow[]; nodes: MeshAnswer[] }>(`/api/usage?from=${from}&nodes=true`).then((r) =>
      Array.isArray(r) ? { rows: withUsage(r), nodes: [] as MeshAnswer[] } : { rows: withUsage(r.rows), nodes: r.nodes },
    ),
  agentUsage: (name: string) => request<UsageRow[]>(`/api/agents/${enc(name)}/usage`).then(withUsage),
  notices: (since: string) => request<NoticesPage>(`/api/notices?since=${encodeURIComponent(since)}`),
  /** Web Push (CONSOLE_APP.md §5): subscribe/unsubscribe, a test. */
  pushSubscribe: (subscription: unknown, consoleName: string, kinds: string[], vapid?: { private_key: string; public_key: string }) =>
    post<{ ok: boolean; kinds: string[] }>("/api/push/subscribe", { subscription, console: consoleName, kinds, vapid }),
  pushUnsubscribe: (endpoint: string) =>
    request<{ ok: boolean; found: boolean }>("/api/push/subscribe", { method: "DELETE", headers: { "content-type": "application/json" }, body: JSON.stringify({ endpoint }) }),
  pushTest: (endpoint: string) => post<{ ok: boolean }>("/api/push/test", { endpoint }),
  subagent: (name: string, id: string) => request<HistoryItem[]>(`/api/agents/${enc(name)}/subagent/${enc(id)}`),
  plugins: () => request<PluginRegistry>("/api/plugins"),
  pluginsSync: (marketplace?: string) =>
    request<PluginCatalog>(`/api/plugins/sync${marketplace ? `?marketplace=${enc(marketplace)}` : ""}`, { method: "POST" }),
  putMarketplace: (name: string, source: MarketSource, library?: "all" | "picked" | null) =>
    request<{ ok: boolean }>(`/api/plugins/marketplaces/${enc(name)}`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ source, library: library ?? null }) }),
  setMarketplaceLibrary: (name: string, library: "all" | "picked" | null) =>
    request<{ ok: boolean }>(`/api/plugins/marketplaces/${enc(name)}/library`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ library }) }),
  addToLibrary: (marketplace: string, plugin: string) =>
    request<{ ok: boolean }>(`/api/plugins/library/${enc(marketplace)}/${enc(plugin)}`, { method: "PUT" }),
  removeFromLibrary: (marketplace: string, plugin: string) =>
    request<{ ok: boolean }>(`/api/plugins/library/${enc(marketplace)}/${enc(plugin)}`, { method: "DELETE" }),
  pluginsInspect: (marketplace: string, plugin: string) =>
    request<{ provides: PluginProvides }>("/api/plugins/inspect", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ marketplace, plugin }) }),
  pluginsStatus: () => request<{ nodes: NodePluginStatus[] }>("/api/plugins/status"),
  /** Sync every node (no `node`) or one node; each remote node gets this
   *  node's registry first (L-7). */
  pluginsSyncMesh: (node?: string, marketplace?: string) => {
    const q = new URLSearchParams(node ? { node } : { scope: "mesh" });
    if (marketplace) q.set("marketplace", marketplace);
    return request<{ nodes: { node: string; ok: boolean; error?: string; errors?: Record<string, string> | null; synced_at?: Record<string, number> | null }[] }>(`/api/plugins/sync?${q}`, { method: "POST" });
  },
  deleteMarketplace: (name: string) => request<{ ok: boolean }>(`/api/plugins/marketplaces/${enc(name)}`, { method: "DELETE" }),
  putPluginRule: (r: PluginRule) =>
    request<{ ok: boolean }>(`/api/plugins/rules/${enc(r.id)}`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(r) }),
  deletePluginRule: (id: string) => request<{ ok: boolean }>(`/api/plugins/rules/${enc(id)}`, { method: "DELETE" }),
  pluginsEffective: (agent: string) =>
    request<{ would_start_with: ActivePlugin[]; missing: string[]; running: ActivePlugin[]; updates: PluginUpdate[] }>(`/api/plugins/effective?agent=${enc(agent)}`),
  boards: () => request<Board[]>("/api/boards").then((b) => (lastBoards = b)),
  /** Projects this node was removed from (PROPOSALS-2026-12-J §4.5). */
  removedProjects: () => request<{ projects: RemovedProject[] }>("/api/projects/removed"),
  deleteRemovedProject: (id: string) => request<{ ok: boolean; blobs: number }>(`/api/projects/removed/${enc(id)}`, { method: "DELETE" }),
  /** A whole board (create, import). */
  putBoard: async (b: Board) => {
    const r = await request<{ ok: boolean }>(`/api/boards/${enc(b.id)}`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(b) });
    window.dispatchEvent(new Event("aspen:boards"));
    return r;
  },
  /** Only the fields that changed (PROPOSALS-2026-11-A §A-9): the node
   *  stamps each and keeps the rest, so a stale copy cannot revert an edit
   *  made elsewhere. `null` clears a field. */
  patchBoard: async (id: string, patch: Partial<Board>) => {
    const r = await request<{ ok: boolean }>(`/api/boards/${enc(id)}`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(patch) });
    window.dispatchEvent(new Event("aspen:boards"));
    return r;
  },
  projectGoal: async (id: string): Promise<GoalView> => {
    const r = await request<Partial<GoalView>>(`/api/boards/${enc(id)}/goal`);
    return { goal: null, move: null, stages: [], work: false, wakes_a_day: 24, lead_may_close: false, ...r };
  },
  projectActivity: (id: string) => request<{ items: ProjectActivityItem[] }>(`/api/boards/${enc(id)}/activity`),
  projectPost: (id: string, body: string, kind: "message" | "decision" = "message") =>
    post<{ ok: boolean; notes: string[] }>(`/api/boards/${enc(id)}/post`, { body, kind }),
  projectDecision: (id: string, text: string) => post<{ ok: boolean }>(`/api/boards/${enc(id)}/decisions`, { text }),
  projectDecisionPin: (id: string, did: string, pinned: boolean) =>
    post<{ ok: boolean }>(`/api/boards/${enc(id)}/decisions/${enc(did)}`, { pinned }),
  /** Answer a choice the team made for now: keep it, or say what instead. */
  projectDecisionAnswer: (id: string, did: string, answer: { keep: true } | { instead: string }) =>
    post<{ ok: boolean }>(`/api/boards/${enc(id)}/decisions/${enc(did)}`, answer),
  projectFiles: (id: string) => request<ProjectFiles>(`/api/boards/${enc(id)}/files`),
  projectWork: (id: string) => request<{ items: WorkItem[] }>(`/api/boards/${enc(id)}/work`),
  workOpen: () => request<{ now: number; projects: WorkShape[]; items: OpenWork[] }>("/api/work"),
  workFinished: (days: number) => request<{ now: number; older: number; items: FinishedWork[]; projects: { id: string; name: string }[] }>(`/api/work/finished?days=${days}`),
  workItem: (id: string, wid: string) => request<{ item: WorkItem; links?: WorkLinks }>(`/api/boards/${enc(id)}/work/${enc(wid)}`),
  projectWorkAdd: (id: string, item: { title: string; body?: string; kind?: WorkKind; priority?: number; assignee?: string; blocks?: string[]; parent?: string }) =>
    post<{ ok: boolean; item: WorkItem }>(`/api/boards/${enc(id)}/work`, item),
  projectWorkUpdate: (id: string, wid: string, patch: WorkPatch) =>
    post<{ ok: boolean; item: WorkItem }>(`/api/boards/${enc(id)}/work/${enc(wid)}`, patch),
  /** Ask project `to` for work, for project `id` (PROPOSALS-2026-12-I §I3). */
  workRequest: (id: string, to: string, title: string, body: string) =>
    post<{ ok: boolean; item: WorkItem }>(`/api/boards/${enc(id)}/work/request`, { to, title, body }),
  workSent: (id: string) =>
    request<{ items: (WorkItem & { to_name?: string | null; state_text: string })[] }>(`/api/boards/${enc(id)}/work/sent`),
  workAccept: (id: string, wid: string, opts: { kind?: WorkKind; priority?: number; assignee?: string } = {}) =>
    post<{ ok: boolean; item: WorkItem }>(`/api/boards/${enc(id)}/work/${enc(wid)}/accept`, opts),
  workDecline: (id: string, wid: string, reason: string) =>
    post<{ ok: boolean; item: WorkItem }>(`/api/boards/${enc(id)}/work/${enc(wid)}/decline`, { reason }),
  libraries: () => request<{ libraries: LibraryInfo[] }>("/api/libraries"),
  collections: () => request<{ collections: Collection[] }>("/api/collections"),
  collectionPattern: (id: string, name: string, version: number) =>
    request<StandardVersion & { text?: string | null }>(`/api/collections/${enc(id)}/pattern?name=${enc(name)}&version=${version}`),
  required: () => request<{ node: string; required: RequiredPattern[] }>("/api/required"),
  /** Why a project doesn't use a required pattern; null takes it back. */
  requiredAnswer: (id: string, body: { library: string; name: string }, note: string | null) =>
    request<unknown>(`/api/boards/${enc(id)}/standards/answer`, { method: note === null ? "DELETE" : "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ ...body, note: note ?? "" }) }).then(saidLibraries),
  libraryMake: (body: { name: string; about?: string; mesh?: string }) => post<{ id: string }>("/api/libraries", body).then(saidLibraries),
  library: (id: string) => request<LibraryView>(`/api/boards/${enc(id)}/standards`),
  libraryText: (id: string, w: StandardWhich) =>
    request<{ text?: string | null; arriving?: boolean }>(`/api/boards/${enc(id)}/standards/one?${whichQuery(w)}`),
  libraryFile: (id: string, w: StandardWhich, path: string) => blobAt(`/api/boards/${enc(id)}/standards/file?${whichQuery(w)}&path=${enc(path)}`),
  /** What a draft's file changed from the one it was copied from. */
  libraryOrigin: (id: string, draft: string, path: string) =>
    request<{ from: string; same?: boolean; diff?: string | null; unreadable?: string }>(`/api/boards/${enc(id)}/standards/origin?draft=${enc(draft)}&path=${enc(path)}`),
  /** What a draft changes in the newest version of its standard. */
  libraryDraftChanges: (id: string, draft: string) =>
    request<Pick<StandardChanges, "from" | "files" | "diff" | "cut">>(`/api/boards/${enc(id)}/standards/changes?draft=${enc(draft)}`),
  libraryDraft: (id: string, draft: string, patch: { state: DraftState }) =>
    post<unknown>(`/api/boards/${enc(id)}/standards/drafts/${enc(draft)}`, patch).then(saidLibraries),
  libraryPublish: (id: string, draft: string, note: string) =>
    post<{ catalog?: CatalogAsk }>(`/api/boards/${enc(id)}/standards/drafts/${enc(draft)}/publish`, { note }).then(saidLibraries),
  libraryMark: (id: string, body: { name: string; version: number; what: "withdrawn" | "built"; note?: string }) =>
    post<{ catalog?: CatalogAsk }>(`/api/boards/${enc(id)}/standards/mark`, body).then(saidLibraries),
  /** Ask the organization for what its catalog doesn't say yet. */
  libraryAskCatalog: (id: string) => post<{ asked: number; catalog?: CatalogAsk | null }>(`/api/boards/${enc(id)}/standards/catalog`, {}).then(saidLibraries),
  libraryNoteAdd: (id: string, body: { what: "question" | "decision" | "fault"; text: string; touches?: string[] }) =>
    post<LibraryNote>(`/api/boards/${enc(id)}/standards/notes`, body).then(saidLibraries),
  libraryNote: (id: string, note: string, patch: { answer?: string; sent?: string; drop?: boolean }) =>
    post<LibraryNote>(`/api/boards/${enc(id)}/standards/notes/${enc(note)}`, patch).then(saidLibraries),
  librarySourceDrop: (id: string, project: string) =>
    request<unknown>(`/api/boards/${enc(id)}/standards/sources`, { method: "DELETE", headers: { "content-type": "application/json" }, body: JSON.stringify({ project }) }).then(saidLibraries),
  libraryHarvest: (id: string, ask: HarvestAsk) =>
    post<{ librarian: string; started: boolean }>(`/api/boards/${enc(id)}/standards/harvest`, ask).then(saidLibraries),
  /** The librarian has these agents read its drafts: by project, their addresses. */
  libraryAsk: (id: string, ask: Record<string, string[]>) => post<{ librarian: string }>(`/api/boards/${enc(id)}/standards/ask`, { ask }).then(saidLibraries),
  standardChanges: (id: string, library: string, name: string) =>
    request<StandardChanges>(`/api/boards/${enc(id)}/standards/changes?library=${enc(library)}&name=${enc(name)}`),
  /** The project uses a version of a standard from now on. */
  standardUse: (id: string, body: { library: string; name: string; version?: number }) => post<unknown>(`/api/boards/${enc(id)}/standards/use`, body).then(saidLibraries),
  /** The patterns a project uses. */
  projectUses: (id: string) => request<ProjectUses>(`/api/boards/${enc(id)}/standards`),
  standardDrop: (id: string, body: { library: string; name: string }) =>
    request<unknown>(`/api/boards/${enc(id)}/standards/use`, { method: "DELETE", headers: { "content-type": "application/json" }, body: JSON.stringify(body) }).then(saidLibraries),
  standardReview: (id: string, body: { library: string; name: string; word: "taken" | "later" | "differs"; note?: string; until?: number }) =>
    post<unknown>(`/api/boards/${enc(id)}/standards/review`, body),
  projectWorkImport: (id: string, jsonl: string) =>
    post<{ ok: boolean; added: number; updated: number }>(`/api/boards/${enc(id)}/work/import`, { jsonl }),
  projectMemory: (id: string) =>
    request<{ notes: MemoryNote[]; bytes: number; budget: number; left_out: number }>(`/api/boards/${enc(id)}/memory`),
  projectRemember: (id: string, key: string, text: string, type: MemoryType) =>
    post<{ ok: boolean; replaced: boolean }>(`/api/boards/${enc(id)}/memory`, { key, text, type }),
  projectForget: (id: string, key: string) => post<{ ok: boolean }>(`/api/boards/${enc(id)}/memory/forget`, { key }),
  /** The items as Beads JSONL. */
  projectWorkExport: (id: string) => blobAt(`/api/boards/${enc(id)}/work/export`),
  projectPins: (id: string) => request<{ pins: ProjectPin[] }>(`/api/boards/${enc(id)}/pins`),
  projectPinAdd: (id: string, agent: string, path: string, label?: string) =>
    post<{ ok: boolean; pin: ProjectPin }>(`/api/boards/${enc(id)}/pins`, { agent, path, label }),
  projectPinRemove: (id: string, pin: string) =>
    request<{ ok: boolean }>(`/api/boards/${enc(id)}/pins/${enc(pin)}`, { method: "DELETE" }),
  projectLinks: (id: string) => request<{ links: ProjectLink[] }>(`/api/boards/${enc(id)}/links`),
  projectLinkAdd: (id: string, spec: { node: string; path: string; prefix?: string; label?: string; mirror_deletes?: boolean; cap_mb?: number }) =>
    post<{ ok: boolean; link: ProjectLink }>(`/api/boards/${enc(id)}/links`, spec),
  /** Change a linked folder's settings, on the node that keeps it. */
  projectLinkUpdate: (
    id: string,
    link: string,
    spec: { mirror_deletes?: boolean; label?: string; cap_mb?: number | null; delete_waiting?: string[] },
  ) => post<{ ok: boolean; link: ProjectLink; failed: string[] }>(`/api/boards/${enc(id)}/links/${enc(link)}`, spec),
  projectLinkRemove: (id: string, link: string) =>
    request<{ ok: boolean }>(`/api/boards/${enc(id)}/links/${enc(link)}`, { method: "DELETE" }),
  projectLinkAct: (id: string, link: string, action: "delete" | "keep" | "download" | "rescan", path?: string) =>
    post<{ ok: boolean }>(`/api/boards/${enc(id)}/links/${enc(link)}/act`, { action, path }),
  /** A project file's bytes (an earlier version by sha). */
  projectFileBlob: (id: string, path: string, v?: string) =>
    blobAt(`/api/boards/${enc(id)}/files/raw?path=${enc(path)}${v ? `&v=${enc(v)}` : ""}`),
  /** One version of a project's file, by its hash, whatever its size:
   *  through the tunnel it comes in pieces, all of that version. */
  projectFileWhole: (id: string, path: string, v: { sha: string; size: number }, onProgress?: (got: number, size: number) => boolean | void): Promise<Blob> => {
    const url = `/api/boards/${enc(id)}/files/raw?path=${enc(path)}&v=${enc(v.sha)}`;
    if (!tunnel.enabled || v.size === 0) return blobAt(url);
    return tunnelPieces(url, v.size, onProgress);
  },
  projectFileUpload: async (id: string, path: string, data: Blob) => {
    const buf = new Uint8Array(await data.arrayBuffer());
    let bin = "";
    for (let i = 0; i < buf.length; i += 0x8000) bin += String.fromCharCode(...buf.subarray(i, i + 0x8000));
    return post<{ ok: boolean; entry: ProjectFile }>(`/api/boards/${enc(id)}/files/upload`, { path, data_b64: btoa(bin) });
  },
  projectFileDelete: (id: string, path: string) =>
    request<{ ok: boolean }>(`/api/boards/${enc(id)}/files?path=${enc(path)}`, { method: "DELETE" }),
  projectFileRestore: (id: string, path: string, sha: string) =>
    post<{ ok: boolean }>(`/api/boards/${enc(id)}/files/restore`, { path, sha }),
  projectSearch: (id: string, q: string) => request<ProjectSearch>(`/api/boards/${enc(id)}/search?q=${enc(q)}`),
  setSideTools: (name: string, allow: string[]) =>
    request<{ ok: boolean; side_tools: string[] }>(`/api/agents/${enc(name)}/side-tools`, { method: "PUT", body: JSON.stringify({ allow }), headers: { "content-type": "application/json" } }),
  setConsults: (name: string, on: boolean) => post<{ ok: boolean }>(`/api/agents/${enc(name)}/consults`, { on }),
  setEffort: (name: string, effort: string | null) => post<{ ok: boolean }>(`/api/agents/${enc(name)}/effort`, { effort }),
  deleteBoard: async (id: string) => {
    const r = await request<{ ok: boolean }>(`/api/boards/${enc(id)}`, { method: "DELETE" });
    window.dispatchEvent(new Event("aspen:boards"));
    return r;
  },
  /** Move (or copy) a session to another node; resolves the target's report. */
  replicas: () => request<ReplicaInfo[]>("/api/replicas"),
  exposeRepo: (path: string, meshes: string[]) => post<{ ok: boolean }>("/api/repos/expose", { path, meshes }),
  templates: () => request<Template[]>("/api/templates"),
  putTemplate: (id: string, name: string, spec: TemplateSpec) =>
    request<{ ok: boolean; template: Template }>(`/api/templates/${enc(id)}`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ name, spec }) }),
  deleteTemplate: (id: string) => request<{ ok: boolean }>(`/api/templates/${enc(id)}`, { method: "DELETE" }),
  templateSpawn: (id: string, body: { node?: string; name?: string; repo?: string; charter?: string; model?: string; extra_args?: string; skip_permissions?: boolean; title?: string; acknowledge_trust?: boolean; role?: number; prompt?: string; project?: string; effort?: string }) =>
    post<TemplateSpawnResult>(`/api/templates/${enc(id)}/spawn`, body),
  evacuate: (node: string, to: string) => post<unknown>(`/api/mesh/${enc(node)}/evacuate`, { to }),
  movePreflight: (name: string, to: string) => request<MovePreflight>(`/api/agents/${enc(name)}/move/preflight?to=${enc(to)}`),
  resolveMemory: (c: MemoryConflict, choice: "mine" | "theirs") =>
    post<{ ok: boolean }>("/api/memory/resolve", { node: c.node, repo: c.repo, rel: c.rel, copy: c.copy, choice }),
  agentReplica: (name: string) => request<{ replica: ReplicaInfo | null; home_up: boolean }>(`/api/agents/${enc(name)}/replica`),
  /** The harness's own one-line recap (PROPOSALS-2026-09-C.md §1); 409 while busy, 501 without one. */
  /** Whether the agent takes ready work when idle, on all its projects (§G4). */
  take: (name: string, choice: "on" | "off" | "project") => post<{ ok: boolean; projects: number }>(`/api/agents/${enc(name)}/take`, { choice }),
  /** "Stuck or thinking?": one line from a side copy of the agent (§G3). */
  glance: (name: string) => post<{ text: string; at: number }>(`/api/agents/${enc(name)}/glance`, {}),
  recap: (name: string) => post<{ text: string; took_ms: number; at: number }>(`/api/agents/${enc(name)}/recap`, {}),
  /** Text search over every session the mesh holds (PROPOSALS-2026-09-C.md §2). */
  search: (q: string, opts?: { limit?: number; repo?: string; mesh?: boolean; project?: string; kind?: string; stream?: boolean }) =>
    request<SearchResult>(
      `/api/search?q=${enc(q)}${opts?.limit ? `&limit=${opts.limit}` : ""}${opts?.repo ? `&repo=${enc(opts.repo)}` : ""}${opts?.mesh === false ? "&mesh=false" : ""}${opts?.project ? `&project=${enc(opts.project)}` : ""}${opts?.kind ? `&kind=${enc(opts.kind)}` : ""}${opts?.stream ? "&stream=true" : ""}`,
    ),
  /** A streamed search's answer so far. */
  searchJob: (id: string) => request<SearchResult>(`/api/search/job/${enc(id)}`),
  /** Stop waiting on the nodes that haven't answered. */
  searchCancel: (id: string) => request<SearchResult>(`/api/search/job/${enc(id)}`, { method: "DELETE" }),
  autostart: (node?: string) => request<AutostartInfo>(`/api/node/autostart${node ? `?node=${enc(node)}` : ""}`),
  setAutostart: (enabled: boolean, node?: string) =>
    request<{ started: boolean; pid: number; enabled: boolean }>("/api/node/autostart", { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ enabled, node }) }),
  moveAgent: (name: string, body: { to: string; mode: "move" | "copy"; repo?: string; name?: string; apply_patch?: boolean; from_replica?: boolean }) =>
    post<MoveReport>(`/api/agents/${enc(name)}/move`, body),
  fileStat: (name: string, path: string) =>
    request<FileStat>(`/api/agents/${enc(name)}/file?path=${enc(path)}&stat=1`),
  /** The file's bytes (viewer), as a Blob with its media type — through
   *  the tunnel when attached (a plain fetch would leave for whatever
   *  origin served this page), else straight from the node. */
  fileBlob: (name: string, path: string): Promise<Blob> => blobAt(`/api/agents/${enc(name)}/file?path=${enc(path)}`),
  /** The file's bytes whatever its size, for a download or a big preview:
   *  through the tunnel it comes in pieces (`inPieces`). */
  fileWhole: async (name: string, path: string, onProgress?: (got: number, size: number) => boolean | void): Promise<Blob> => {
    const url = `/api/agents/${enc(name)}/file?path=${enc(path)}&download=1`;
    if (!tunnel.enabled) return blobAt(url);
    const st = await api.fileStat(name, path);
    if (!st.exists) throw new Error("The file isn't there any more.");
    const size = st.size ?? 0;
    if (size === 0) return new Blob([], { type: st.media_type });
    const blob = await tunnelPieces(url, size, onProgress);
    const after = await api.fileStat(name, path);
    if (after.size !== st.size || after.mtime !== st.mtime) throw new Error("The file changed while it downloaded. Download it again.");
    return blob;
  },
  /** The file's text (viewer). */
  fileText: async (name: string, path: string): Promise<string> => {
    const b = await api.fileBlob(name, path);
    return b.text();
  },
  /** A URL for <img>/<iframe>/<a>: carries the token as a query param.
   *  Not reachable through a relay — the viewer uses fileBlob there. */
  fileUrl: (name: string, path: string, opts?: { download?: boolean }): string => {
    const token = nodeToken();
    return `${apiBase()}/api/agents/${enc(name)}/file?path=${enc(path)}${opts?.download ? "&download=1" : ""}${token ? `&token=${enc(token)}` : ""}`;
  },
  /** True when file URLs cannot be linked directly (attached through a relay). */
  filesViaTunnel: (): boolean => tunnel.enabled,
  /** The agent's file space (PROPOSALS-2026-10-R.md): one directory, or
   *  with no `dir` the roots and the files named outside them. */
  files: (name: string, dir?: string) =>
    request<FileListing>(`/api/agents/${enc(name)}/files${dir ? `?dir=${enc(dir)}` : ""}`),
  /** Serve a folder for this agent or every agent of its repo (C-3). */
  addRoot: (name: string, path: string, scope: "agent" | "repo") =>
    post<{ ok: boolean }>(`/api/agents/${enc(name)}/roots`, { path, scope }),
  removeRoot: (name: string, path: string, scope: string) =>
    request<{ ok: boolean }>(`/api/agents/${enc(name)}/roots`, { method: "DELETE", headers: { "content-type": "application/json" }, body: JSON.stringify({ path, scope }) }),
  /** Go to file: paths under `root` (the repo by default) matching `q`. */
  filesFind: (name: string, q: string, root?: string, limit = 50) =>
    request<{ root: string; files: FoundFile[] }>(
      `/api/agents/${enc(name)}/files/find?q=${enc(q)}${root ? `&root=${enc(root)}` : ""}&limit=${limit}`,
    ),
  filesRecent: (name: string, limit = 50) =>
    request<{ repo: string; files: RecentFile[] }>(`/api/agents/${enc(name)}/files/recent?limit=${limit}`),
  reloadAgent: (name: string) =>
    post<Record<string, unknown>>(`/api/agents/${enc(name)}/reload`),
  sessions: (repo: string, node?: string) =>
    request<SessionInfo[]>(
      `/api/sessions?repo=${enc(repo)}${node ? `&node=${enc(node)}` : ""}`,
    ),
  discoverRepos: (node?: string) =>
    post<{ found: DiscoveredRepo[] }>("/api/repos/discover", node ? { node } : {}),
  meshRepos: () => request<{ nodes: MeshRepoNode[] }>("/api/mesh/repos"),
  /** Each node's machine: CPU, load, memory and busiest programs, the
   *  last 15 minutes (`GET /api/mesh/hosts`). */
  meshHosts: () => request<MeshHosts>("/api/mesh/hosts"),
  meshReport: (weeks: number, node?: string) => request<MeasuredReport>(`/api/mesh/report?weeks=${weeks}${node ? `&node=${enc(node)}` : ""}`),
  meshMeasurements: (weeks: number) => request<MeshMeasurements>(`/api/mesh/measurements?weeks=${weeks}`),
  meshPeople: () => request<MeshPeople>("/api/mesh/people"),
  /** Each project's signed role list (PROPOSALS-2026-12-I Part 2 §5.3). */
  meshRoles: () => request<MeshRoles>("/api/mesh/roles"),
  /** Where the agent that had this address is now; null when none left it. */
  agentMoved: (name: string) => request<{ to: string | null }>(`/api/agents/${enc(name)}/moved`),
  /** Forget a stopped agent: the plan, then the act (w-0c31). */
  projectAnswers: (id: string) => request<ProjectAnswers>(`/api/boards/${enc(id)}/answers`),
  answerText: (id: string, entry: string, text: string) =>
    request<{ ok: boolean }>(`/api/boards/${enc(id)}/answers`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ id: entry, text }) }),
  answerRemove: (id: string, entry: string) =>
    request<{ ok: boolean }>(`/api/boards/${enc(id)}/answers`, { method: "DELETE", headers: { "content-type": "application/json" }, body: JSON.stringify({ id: entry }) }),
  projectCode: (id: string) => request<ProjectCode>(`/api/boards/${enc(id)}/code`),
  codePart: (id: string, part: { id?: string; name: string; what: string; kept: string; origin?: string }) =>
    request<{ id: string }>(`/api/boards/${enc(id)}/code`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(part) }),
  codeRemove: (id: string, entry: string) =>
    request<{ ok: boolean }>(`/api/boards/${enc(id)}/code`, { method: "DELETE", headers: { "content-type": "application/json" }, body: JSON.stringify({ id: entry }) }),
  codeLook: (id: string, body: { node: string; path: string; leave_out: string[] }) =>
    request<CodeLook>(`/api/boards/${enc(id)}/code/look`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) }),
  codeAllow: (id: string, body: { node: string; part: string; path: string; leave_out: string[] }) =>
    request<{ ok: boolean }>(`/api/boards/${enc(id)}/code/place`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(body) }),
  codeStop: (id: string, body: { node: string; part: string }) =>
    request<{ ok: boolean }>(`/api/boards/${enc(id)}/code/place`, { method: "DELETE", headers: { "content-type": "application/json" }, body: JSON.stringify(body) }),
  codeReads: (id: string, node: string) => request<{ reads: CodeRead[] }>(`/api/boards/${enc(id)}/code/reads?node=${encodeURIComponent(node)}`),
  agentAnswers: (agent: string) => request<AgentAnswers>(`/api/agents/${enc(agent)}/answers`),
  answersSet: (agent: string, body: { project: string; allowance: number; text?: string; tools?: string[]; aspen?: boolean }) =>
    request<{ ok: boolean }>(`/api/agents/${enc(agent)}/answers`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(body) }),
  answersStop: (agent: string, project: string) =>
    request<{ ok: boolean }>(`/api/agents/${enc(agent)}/answers?project=${encodeURIComponent(project)}`, { method: "DELETE" }),
  forgetPlan: (name: string) => request<{ plan: ForgetPlan }>(`/api/agents/${enc(name)}/forget`),
  forgetAgent: (name: string) => post<{ forgotten: ForgetPlan }>(`/api/agents/${enc(name)}/forget`, {}),
  /** Move an agent to another repo on its node (PROPOSALS-2026-12-I §I4). */
  moveRepoPlan: (name: string, q: URLSearchParams) =>
    request<{ plan: { from: string; to: string; old_repo: string; new_repo: string; harness: string; memory_files: number; dirty: number; live: boolean; warnings: string[]; blockers: string[] } }>(
      `/api/agents/${enc(name)}/move-repo?${q.toString()}`,
    ),
  moveRepo: (name: string, b: { repo: string; name?: string; memory: boolean }) =>
    post<{ name: string; revived: boolean; revive_note: string | null; warnings: string[] }>(`/api/agents/${enc(name)}/move-repo`, b),
  /** Model sign-in on a node (PROPOSALS-2026-12-I §I2). */
  runtimesCheck: () => post<{ ok: boolean }>("/api/runtimes/check", {}),
  machineNotices: (node: string) => request<MachineNotices>(`/api/machine/notices?node=${enc(node)}`),
  machineNoticePost: (node: string, text: string, expires: number | null) => post<MachineNotices>("/api/machine/notices", { node, text, expires }),
  machineNoticeRetract: (node: string, id: string) => request<MachineNotices>(`/api/machine/notices/${enc(id)}?node=${enc(node)}`, { method: "DELETE" }),
  runtimeUpdate: (node: string, harness: string) => post<{ run: RuntimeRun }>("/api/runtimes/update", { node, harness }),
  runtimeAgain: (node: string, harness: string) => post<{ again: RuntimeStatus["again"] }>("/api/runtimes/again", { node, harness }),
  runtimeDismiss: (node: string, harness: string) => post<{ ok: boolean }>("/api/runtimes/dismiss", { node, harness }),
  runtimeUpdateAll: (harness: string) => post<{ update_all: RuntimeUpdateAll }>("/api/runtimes/update-all", { harness }),
  runtimeUpdateAllStop: () => request<{ ok: boolean }>("/api/runtimes/update-all", { method: "DELETE" }),
  signin: (node?: string) => request<SignInNode>(`/api/signin${node ? `?node=${enc(node)}` : ""}`),
  signinCheck: (node?: string) => post<SignInNode>("/api/signin/check", { node }),
  signinStart: (node: string | undefined, harness: string) =>
    post<{ job: SignInJob }>("/api/signin/start", { node, harness }),
  signinCode: (node: string | undefined, id: string, code: string) =>
    post<{ job: SignInJob }>("/api/signin/code", { node, id, code }),
  signinCancel: (node: string | undefined, id: string) => post<{ job: SignInJob }>("/api/signin/cancel", { node, id }),
  signinConfirm: (node: string | undefined, harness: string) => post<{ ok: boolean }>("/api/signin/confirm", { node, harness }),
  trustSeen: () => post<Record<string, never>>("/api/needs/read", { trust: true }),
  history: (from: number, to: number, agent?: string) =>
    request<History>(
      `/api/history?from=${from}&to=${to}${agent ? `&agent=${enc(agent)}` : ""}`,
    ),
  links: () => request<Link[]>("/api/links"),
  addLink: (l: { from: string; to: string; two_way?: boolean; purpose?: string; urgency?: string }) =>
    post<{ ok: boolean; id: number }>("/api/links", l),
  deleteLink: (id: number) => request<{ ok: boolean }>(`/api/links/${id}`, { method: "DELETE" }),
  /** `node`: a peer's (a node from v0.84 on). */
  settings: (node?: string) => request<Settings>(`/api/settings${node ? `?node=${enc(node)}` : ""}`),
  saveSettings: (s: Settings, node?: string) =>
    request<{ ok: boolean }>(`/api/settings${node ? `?node=${enc(node)}` : ""}`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(s),
    }),

  /** `node`: how that machine is; else the one that reads for this console. */
  speech: (node?: string) => request<SpeechStatus>(`/api/speech${node ? `?node=${enc(node)}` : ""}`),
  say: (b: SayBody) => post<SayAnswer>("/api/speech", b),
  dropSpeech: (node?: string) => request<SpeechStatus>(`/api/speech${node ? `?node=${enc(node)}` : ""}`, { method: "DELETE" }),

  repos: () => request<Repo[]>("/api/repos"),
  /** `node`: register on that peer (the path is one on that node). */
  addRepo: (path: string, skipPermissions?: boolean, node?: string, opts?: { create?: boolean; gitInit?: boolean }) =>
    post<Repo>("/api/repos", {
      path,
      ...(skipPermissions !== undefined ? { skip_permissions: skipPermissions } : {}),
      ...(node ? { node } : {}),
      ...(opts?.create ? { create: true } : {}),
      ...(opts?.gitInit ? { git_init: true } : {}),
    }),
  /** A new folder inside `dir` on a node (PROPOSALS-2026-11-B §B-1). */
  fsMkdir: (node: string | undefined, dir: string, name: string) => post<{ path: string }>("/api/fs/mkdir", { node, dir, name }),
  setRepoHarness: (path: string, harness: Harness | null, node?: string) =>
    post<{ ok: boolean }>("/api/repos/harness", { path, harness, ...(node ? { node } : {}) }),
  setRepoSkip: (path: string, skipPermissions: boolean, node?: string) =>
    post<{ ok: boolean }>("/api/repos/skip", {
      path,
      skip_permissions: skipPermissions,
      ...(node ? { node } : {}),
    }),
  renameRepo: (path: string, handle: string, node?: string) =>
    post<{ ok: boolean }>("/api/repos/rename", { path, handle, ...(node ? { node } : {}) }),
  /** The next agent there asks you to review what the repo runs by itself. */
  untrustRepo: (path: string) => post<{ ok: boolean }>("/api/repos/untrust", { path }),
  forgetRepo: (path: string, node?: string) =>
    post<{ ok: boolean }>("/api/repos/forget", { path, ...(node ? { node } : {}) }),
  /** Make (or reuse) a worktree of a repo for a new agent; answers its folder. */
  worktreeAdd: (repo: string, name: string, branch?: string, node?: string) =>
    post<{ path: string }>("/api/repos/worktree", { repo, name, ...(branch ? { branch } : {}), ...(node ? { node } : {}) }),
  /** Remove a worktree and forget it (refused while agents run there or it has uncommitted work). */
  worktreeRemove: (path: string, node?: string) =>
    post<{ ok: boolean }>("/api/repos/worktree/remove", { path, ...(node ? { node } : {}) }),

  busLog: (
    n = 200,
    filters?: {
      sender?: string;
      recipient?: string;
      thread?: string;
      record?: string;
      urgency?: string;
      q?: string;
      /** only rows not yet delivered */
      pending?: boolean;
    },
  ) => {
    const qs = new URLSearchParams({ n: String(n) });
    for (const [k, v] of Object.entries(filters ?? {})) {
      if (v === true) qs.set(k, "true");
      else if (typeof v === "string" && v) qs.set(k, v);
    }
    return request<BusMessage[]>(`/api/bus/log?${qs.toString()}`);
  },
  postReceipts: (post: string) => request<BusMessage[]>(`/api/bus/post/${enc(post)}`),
  busSend: (req: BusSendRequest) => post<{ notes: string[] }>("/api/bus/send", req),

  repoSkills: (repo: string) =>
    request<SkillEntry[]>(`/api/repo/skills?repo=${enc(repo)}`),
  readSkill: (repo: string, rel: string) =>
    request<{ content: string }>(`/api/repo/skill?repo=${enc(repo)}&rel=${enc(rel)}`),
  writeSkill: (repo: string, rel: string, content: string, reload = true) =>
    request<SkillSaveResult>("/api/repo/skill", {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ repo, rel, content, reload }),
    }),
  deleteSkill: (repo: string, rel: string) =>
    request<{ ok: boolean }>(`/api/repo/skill?repo=${enc(repo)}&rel=${enc(rel)}`, {
      method: "DELETE",
    }),

  inbox: () => request<BusMessage[]>("/api/operator/inbox"),

  activity: () => request<Activity>("/api/activity"),

  channels: () => request<Channel[]>("/api/channels"),
  createChannel: (name: string, topic?: string, members?: string[]) =>
    post<{ ok: boolean; name: string }>("/api/channels", { name, topic, members }),
  deleteChannel: (name: string) =>
    request<{ ok: boolean }>(`/api/channels/${enc(name)}`, { method: "DELETE" }),
  channelLog: (name: string, n = 100) =>
    request<ChannelPost[]>(`/api/channels/${enc(name)}/log?n=${n}`),
  runtime: (name: string) => request<RuntimeInfo>(`/api/agents/${enc(name)}/runtime`),
  contextUsage: (name: string) =>
    request<Record<string, unknown>>(`/api/agents/${enc(name)}/context`),
  setModel: (name: string, model: string | null) =>
    post<Record<string, never>>(`/api/agents/${enc(name)}/model`, { model }),
  setMode: (name: string, mode: string) =>
    post<Record<string, never>>(`/api/agents/${enc(name)}/mode`, { mode }),
  setTitle: (name: string, title: string | null) =>
    post<Record<string, never>>(`/api/agents/${enc(name)}/title`, { title }),
  setCharter: (name: string, charter: string | null) =>
    post<Record<string, never>>(`/api/agents/${enc(name)}/charter`, { charter }),

  needs: () => request<Needs>("/api/needs"),
  markNeedsRead: (ids?: number[], node?: string | null) => post<Record<string, never>>("/api/needs/read", ids ? { ids, node: node ?? undefined } : undefined),

  dms: () => request<DmPair[]>("/api/dms"),
  /** The operator's mail from every node (PROPOSALS-2026-11-D §D-2). */
  operatorMail: (limit = 300) => request<OperatorMail>(`/api/operator/mail?limit=${limit}`),
  /** Read, or unread again, each on its own node. */
  markMail: (items: { node: string | null; id: number }[], read = true) =>
    post<{ changed: number }>("/api/operator/mail/read", { items, read }),
  /** The mesh's skill library (PROPOSALS-2026-11-F). */
  librarySkills: () => request<LibrarySkill[]>("/api/library/skills"),
  putLibrarySkill: (id: string, skill: { name: string; description: string; body: string; scopes: SkillScope[] }) =>
    request<{ ok: boolean; skill: LibrarySkill }>(`/api/library/skills/${enc(id)}`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(skill) }),
  deleteLibrarySkill: (id: string) => request<{ ok: boolean }>(`/api/library/skills/${enc(id)}`, { method: "DELETE" }),
  dmLog: (a: string, b: string, n = 200) =>
    request<BusMessage[]>(`/api/dm?a=${enc(a)}&b=${enc(b)}&n=${n}`),

  repoAutorun: (repo: string) =>
    request<RepoAutorun>(`/api/repo/autorun?repo=${enc(repo)}`),

  mesh: () => request<MeshInfo>("/api/mesh"),
  tls: () => request<TlsStatus>("/api/tls"),
  // Repo bundles (docs/BUNDLES.md). `node` targets a peer's repo.
  // Projects of your own mesh that join an organization (docs/JOIN.md).
  joins: () => request<JoinsAnswer>("/api/joins"),
  checkJoins: (b: JoinAsk) => post<JoinChecks>("/api/joins/check", b),
  startJoins: (b: JoinAsk) => post<JoinRun>("/api/joins", b),
  actJoins: (what: "again" | "skip" | "stop" | "accept") => post<unknown>("/api/joins/act", { what }),
  joinLeft: (id: string) => request<{ since: JoinSince | null; choices: JoinChoice[]; waits?: JoinWaits | null }>(`/api/boards/${enc(id)}/join`),
  chooseJoin: (id: string, key: string, take: boolean) => post<{ choices: JoinChoice[] }>(`/api/boards/${enc(id)}/join`, { key, take }),
  undoJoin: (id: string) => request<{ ok: boolean }>(`/api/boards/${enc(id)}/join`, { method: "DELETE" }),
  // Backups (docs/BACKUP.md): each machine's own part.
  meshBackup: () => request<MeshBackup>("/api/mesh/backup"),
  backUpAll: () => post<{ nodes: { node: string; up: boolean; error?: string; said?: { run: string } }[] }>("/api/mesh/backup"),
  backup: (node?: string) => request<BackupState>(`/api/backup${node ? `?node=${enc(node)}` : ""}`),
  openBackup: (b: { id: string; key: string; part?: string }, node?: string) => post<BackupPlan>(`/api/backup/open${node ? `?node=${enc(node)}` : ""}`, b),
  planBackup: (session: string, node?: string) => post<BackupPlan>(`/api/backup/plan${node ? `?node=${enc(node)}` : ""}`, { session }),
  restoreBackup: (b: { session: string; back: boolean; projects: { id: string; mark: string; copy: boolean }[]; agents: string[]; conversations: boolean; shared: boolean }, node?: string) =>
    post<{ run: string }>(`/api/backup/restore${node ? `?node=${enc(node)}` : ""}`, b),
  closeBackup: (node?: string) => post<{ ok: boolean }>(`/api/backup/close${node ? `?node=${enc(node)}` : ""}`),
  backUp: (node?: string) => post<{ run: string }>(`/api/backup/run${node ? `?node=${enc(node)}` : ""}`),
  backupWork: (node?: string) => request<{ repos: BackupWork[] }>(`/api/backup/work${node ? `?node=${enc(node)}` : ""}`),
  saveBackup: (patch: { dir?: string | null; cloud?: { endpoint: string | null; region: string | null; id: string | null; secret: string } | null; key?: string; nightly?: boolean; days?: number; weeks?: number; work?: string[] }, node?: string) =>
    request<{ ok: boolean }>(`/api/backup${node ? `?node=${enc(node)}` : ""}`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(patch) }),
  fsList: (node?: string | null, dir?: string | null) => {
    const q = new URLSearchParams();
    if (node) q.set("node", node);
    if (dir) q.set("dir", dir);
    return request<FsList>(`/api/fs/list?${q}`);
  },
  transferStart: (body: Record<string, unknown>) => post<{ id: string }>("/api/repos/transfers", body),
  transferGet: (id: string, node?: string | null) => request<TransferJob>(`/api/repos/transfers/${enc(id)}${node ? `?node=${enc(node)}` : ""}`),
  transferInstall: (id: string, node?: string | null) => post<BundleImportReport>(`/api/repos/transfers/${enc(id)}/install`, { node: node ?? undefined }),
  bundleExportPreflight: (path: string, node?: string | null) => post<BundleExportPreflight>("/api/repos/export/preflight", { path, node: node ?? undefined }),
  bundleExport: (req: BundleExportRequest) => post<BundleExportResult>("/api/repos/export", req),
  bundleImportPreflight: (req: BundleImportRequest) => post<BundleImportPlan>("/api/repos/import/preflight", req),
  bundleImport: (req: BundleImportRequest & { staging_id: string }) => post<BundleImportReport>("/api/repos/import", req),
  /** A transcript read without resuming it (Mesh list → preview). */
  sessionPreview: (q: { repo: string; session: string; harness?: string | null; node?: string | null }) =>
    request<HistoryItem[] | SessionPreview>(
      `/api/sessions/preview?recent=true&repo=${enc(q.repo)}&session=${enc(q.session)}${q.harness ? `&harness=${enc(q.harness)}` : ""}${q.node ? `&node=${enc(q.node)}` : ""}`,
      // An older node sends the whole transcript, as a list.
    ).then((v): SessionPreview => (Array.isArray(v) ? { items: v, earlier: false } : v)),
  tlsTrust: (stores?: string[], remove?: boolean) =>
    post<{ ok: boolean; results: TrustOutcome[]; stores: TrustStore[] }>("/api/tls/trust", { stores: stores ?? [], remove: !!remove }),

  // servicing (docs/SERVICING.md)
  update: (node?: string) => request<UpdateStatus>(`/api/update${node ? `?node=${enc(node)}` : ""}`),
  requestUpdate: (when: "quiet" | "now", node?: string) =>
    post<ServiceState>("/api/update", { when, ...(node ? { node } : {}) }),
  cancelUpdate: (node?: string) =>
    request<{ ok: boolean; cancelled: boolean }>("/api/update", {
      method: "DELETE",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(node ? { node } : {}),
    }),
  checkUpdate: (node?: string) =>
    post<{ ok: boolean; latest: string; behind: boolean }>("/api/update/check", node ? { node } : {}),
  /** Check the release channel on this node and every linked peer. */
  checkUpdatesAll: () =>
    post<{ ok: boolean; behind: number; results: Record<string, { ok: boolean; latest?: string; behind?: boolean; error?: string }> }>(
      "/api/update/check",
      { node: "*" },
    ),
  /** `node: "*"` sets the policy on this node and every linked peer. */
  setUpdatePolicy: (policy: UpdatePolicy, node?: string) =>
    request<{ ok: boolean; results?: Record<string, { ok: boolean; error?: string }> }>("/api/update/policy", {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ policy, ...(node ? { node } : {}) }),
    }),
  updateFleet: (when: "quiet" | "now") => post<Rollout>("/api/update/fleet", { when }),
  stopFleet: () => request<{ ok: boolean; stopping: boolean }>("/api/update/fleet", { method: "DELETE" }),
  logs: (node?: string, lines = 200) =>
    request<{ lines: string[] }>(`/api/logs?lines=${lines}${node ? `&node=${enc(node)}` : ""}`),
  meshInspect: (blob: string) => post<BlobInfo>("/api/mesh/inspect", { blob }),
  meshPropose: (kind: string, args: Record<string, unknown>) =>
    post<{ ok: boolean; proposal: MeshProposal; apply: string }>("/api/mesh/pending", { kind, args }),
  meshWithdraw: (id: string) => request<{ ok: boolean }>(`/api/mesh/pending/${enc(id)}`, { method: "DELETE" }),
  meshClearOutcomes: () => request<{ ok: boolean }>("/api/mesh/pending/outcomes", { method: "DELETE" }),

  addChannelMember: (name: string, member: string) =>
    post<{ ok: boolean }>(`/api/channels/${enc(name)}/members`, { member }),
  removeChannelMember: (name: string, member: string) =>
    post<{ ok: boolean }>(`/api/channels/${enc(name)}/members/remove`, { member }),
};

/** WebSocket URL for a session's event stream, honoring the page origin. */
/** A session's live event stream: a WebSocket to this origin, or a `sub`
 *  over the tunnel. Returns a closer. */
export function openSessionEvents(
  name: string,
  handlers: { onOpen: () => void; onMessage: (data: string) => void; onClose: () => void },
): () => void {
  if (tunnel.enabled) {
    let opened = false;
    const stop = tunnel.subscribe(
      name,
      (ev) => {
        if (!opened) {
          opened = true;
          handlers.onOpen();
        }
        handlers.onMessage(typeof ev === "string" ? ev : JSON.stringify(ev));
      },
      () => handlers.onClose(),
    );
    // The node answers the first event only when something happens;
    // report open once the tunnel itself is up.
    if (tunnel.state === "up") {
      opened = true;
      handlers.onOpen();
    }
    return stop;
  }
  const ws = new WebSocket(sessionEventsUrl(name));
  ws.onopen = () => handlers.onOpen();
  ws.onmessage = (e: MessageEvent) => handlers.onMessage(String(e.data));
  ws.onclose = () => handlers.onClose();
  ws.onerror = () => ws.close();
  return () => {
    ws.onclose = null;
    ws.close();
  };
}

export function sessionEventsUrl(name: string): string {
  return socketUrl(`/api/agents/${enc(name)}/events`);
}

function socketUrl(path: string): string {
  const base = apiBase();
  const origin = base ? new URL(base) : window.location;
  const proto = origin.protocol === "https:" ? "wss" : "ws";
  const token = nodeToken();
  return `${proto}://${origin.host}${path}${token ? `?token=${enc(token)}` : ""}`;
}

// The node's change feed (feed.ts), the way everything else goes.
feedOpens(({ frame, end }) => {
  if (tunnel.enabled) return tunnel.subscribe(CHANGES, frame, end);
  const ws = new WebSocket(socketUrl("/api/changes"));
  ws.onmessage = (e: MessageEvent) => {
    try {
      frame(JSON.parse(String(e.data)));
    } catch {
      // not a frame of ours
    }
  };
  ws.onclose = end;
  return () => {
    ws.onclose = null;
    ws.close();
  };
});

/** Is the node this console talks to on this very computer? Only then can
 *  "trust on this computer" mean the browser's own trust store (TLS.md §6). */
export function attachedIsLocal(): boolean {
  if (tunnel.state === "up") return false;
  try {
    const u = new URL(apiBase() || window.location.origin);
    return u.hostname === "127.0.0.1" || u.hostname === "localhost" || u.hostname === "[::1]" || u.hostname === "::1";
  } catch {
    return false;
  }
}

/** Hand the browser a file to save (a PEM for a phone or a hand install). */
export function downloadText(name: string, text: string, type = "application/x-x509-ca-cert"): void {
  const url = URL.createObjectURL(new Blob([text], { type }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
