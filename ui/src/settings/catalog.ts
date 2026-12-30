// Every setting the Settings page has, by section: what search, the
// palette, and each row's address go by. `words` are other names people
// know a setting by, such as the one it had before it moved here.

export interface Section {
  id: string;
  title: string;
  about: string;
  group: string;
}

const DEVICE = "On this device";
const YOU = "You, on every device";
const MESH = "The mesh";
const ONE = "One at a time";

export const SECTIONS: Section[] = [
  { id: "appearance", title: "Appearance", about: "Saved in this browser.", group: DEVICE },
  { id: "conversations", title: "Conversations", about: "How every agent's conversation looks. Saved in this browser.", group: DEVICE },
  { id: "notices", title: "Notices", about: "What tells you that something happened. Saved in this browser.", group: DEVICE },
  { id: "speech", title: "Speech to text", about: "Speak into the message box. Your own machine turns it into text: your voice goes nowhere else, and isn't saved.", group: DEVICE },
  { id: "connections", title: "Meshes and connections", about: "The meshes this console opens, and how it reaches them. Saved in this browser.", group: DEVICE },
  { id: "you", title: "You", about: "The same in every console you open.", group: YOU },
  { id: "machines", title: "Machines", about: "Each machine keeps its own. Pick one, or copy a setting to the others.", group: MESH },
  { id: "agents", title: "Agent defaults", about: "What agents start with, on every machine. A repository, a template, or an agent can differ.", group: MESH },
  { id: "backup", title: "Backup", about: "Each machine saves its own part, always encrypted. Only your recovery key opens a backup.", group: MESH },
  { id: "members", title: "Members and relays", about: "The machines in this mesh, how they reach each other, and how to add one. For the people on it, see Mesh, People.", group: MESH },
  { id: "organization", title: "Organization", about: "What your organization asks of this machine, and what it can see.", group: MESH },
  { id: "projects", title: "Projects", about: "The same settings open from a project's ⋯ menu.", group: ONE },
  { id: "repositories", title: "Repositories", about: "The same settings open from a repository's ⋯ menu in Mesh.", group: ONE },
];

interface Entry {
  section: string;
  label: string;
  words?: string;
}

export const CATALOG = {
  theme: { section: "appearance", label: "Theme", words: "dark light system mode colors" },
  column: { section: "appearance", label: "Agents and projects column", words: "sidebar rail collapse working set" },

  show: { section: "conversations", label: "Show conversations as", words: "render mode chat replies only console source raw" },
  times: { section: "conversations", label: "Message times", words: "timestamps clock" },
  recap: { section: "conversations", label: "Recap when you come back", words: "catch up summary away" },

  toasts: { section: "notices", label: "Show in the page", words: "toasts pop-ups notifications" },
  browser: { section: "notices", label: "Show from the browser when this tab is hidden", words: "desktop notifications" },
  kinds: { section: "notices", label: "Which notices", words: "kinds questions permissions turn ended exits mail notifications" },
  muted: { section: "notices", label: "From these machines", words: "nodes mute notifications" },
  push: { section: "notices", label: "Send to this device", words: "push to this device phone notifications closed" },
  "push-kinds": { section: "notices", label: "Which ones it sends", words: "push kinds phone" },

  "speech-on": { section: "speech", label: "Turn speech into text", words: "voice dictation microphone transcribe stt talk model download" },
  "speech-node": { section: "speech", label: "Which machine reads it", words: "voice node gpu transcribe" },
  "speech-gpu": { section: "speech", label: "Use its graphics card", words: "voice gpu cpu processor" },
  "speech-live": { section: "speech", label: "Show the words", words: "voice streaming live as you speak dictation" },
  "speech-key": { section: "speech", label: "Hold this key to speak", words: "voice hotkey shortcut push to talk ctrl option" },
  "speech-language": { section: "speech", label: "Language you speak", words: "voice dictation" },
  "speech-verbatim": { section: "speech", label: "Keep every “um” and repeated word", words: "voice filler verbatim clean" },

  direct: { section: "connections", label: "Connect straight to a machine when it's near", words: "stay on the relay prefer direct path https" },
  connect: { section: "connections", label: "Meshes, connections, and this browser's identity", words: "attach relay token switch mesh certify enroll node direct" },

  name: { section: "you", label: "Your name", words: "owner-name operator" },
  "column-projects": { section: "you", label: "Projects in the column", words: "show hide rail sidebar" },

  autostart: { section: "machines", label: "Start Aspen when you sign in", words: "autostart login boot systemd launchagent scheduled task" },
  updates: { section: "machines", label: "Updates", words: "update policy mode notify auto automatic version" },
  "update-window": { section: "machines", label: "Install only between", words: "update window night hours" },
  "update-soak": { section: "machines", label: "Wait after a release", words: "update soak delay" },
  "update-check": { section: "machines", label: "Look for new versions", words: "check the release channel updates" },
  "update-skip": { section: "machines", label: "Skipped version", words: "skip update offer again" },
  replicate: { section: "machines", label: "Copy conversations to", words: "replicate to replication transcripts" },
  accept: { section: "machines", label: "Keep copies for other machines", words: "replicas accept replication" },
  "keep-days": { section: "machines", label: "Keep those copies for", words: "keep_days replicas retention" },
  "memory-sync": { section: "machines", label: "Share repository memory with your other machines", words: "memory sync" },
  hook: { section: "machines", label: "Send notices to another service", words: "outbound hook webhook url slack ntfy" },
  "hook-command": { section: "machines", label: "Run a command for each notice", words: "outbound hook command" },
  "hook-kinds": { section: "machines", label: "Which notices go out", words: "outbound hook kinds" },
  measure: { section: "machines", label: "Measure how Aspen behaves", words: "measurements telemetry health statistics" },
  listen: { section: "machines", label: "Where it listens", words: "address port network loopback" },

  compact: { section: "agents", label: "Shorten a Claude conversation at", words: "compact at window context tokens" },
  "args-claude": { section: "agents", label: "Extra arguments for Claude", words: "runtime defaults command line flags" },
  "args-codex": { section: "agents", label: "Extra arguments for Codex", words: "runtime defaults command line flags" },
  "args-agy": { section: "agents", label: "Extra arguments for agy", words: "runtime defaults command line flags antigravity" },
  topology: { section: "agents", label: "Agents may message", words: "topology open closed links bus" },
  "per-machine": { section: "agents", label: "A machine that differs", words: "runtime defaults override per node" },

  "backup-key": { section: "backup", label: "Recovery key", words: "encryption password restore open" },
  "backup-machines": { section: "backup", label: "Your machines' backups", words: "back up now last save copy" },
  "backup-dir": { section: "backup", label: "Where they go", words: "folder place disk drive onedrive network share path s3 azure cloud storage bucket machine" },
  "backup-nightly": { section: "backup", label: "Every night", words: "nightly schedule automatic daily" },
  "backup-keep": { section: "backup", label: "How many to keep", words: "retention daily weekly old" },
  "backup-work": { section: "backup", label: "Include work that isn't pushed", words: "uncommitted unpushed git repositories env" },
  "backup-restore": { section: "backup", label: "Bring something back", words: "restore undo go back missing deleted recover project agent conversation" },
  "backup-history": { section: "backup", label: "Backups made", words: "history list" },

  members: { section: "members", label: "Machines, relays, and adding a machine", words: "nodes certify enroll join bundle root key leave evacuate peers setup" },
  certificate: { section: "members", label: "The mesh's certificate", words: "https tls trust ca" },
  links: { section: "members", label: "Links between agents", words: "declared topology" },

  organization: { section: "organization", label: "Terms, versions, and what administrators see", words: "sign-in report controller fleet" },

  work: { section: "projects", label: "Work items", words: "work tab ledger" },
  memory: { section: "projects", label: "Project memory", words: "notes" },
  take: { section: "projects", label: "Members take ready work", words: "take work idle assigned" },
  nudge: { section: "projects", label: "Ask a member who stopped partway to go on", words: "nudge remind stopped" },
  continue: { section: "projects", label: "Go on when a usage limit resets", words: "continue at the reset" },
  goal_close: { section: "projects", label: "Who may close the goal", words: "goal met finish lead operator" },
  goal_wakes: { section: "projects", label: "Wake the goal's lead at most", words: "goal limit wakes a day tokens" },
  quiet: { section: "projects", label: "Tell me when a busy member is quiet for", words: "watchdog quiet after" },
  tool: { section: "projects", label: "Tell me when one tool runs for", words: "watchdog long tool after" },

  handle: { section: "repositories", label: "Name", words: "handle rename channel" },
  runtime: { section: "repositories", label: "Runtime for new agents", words: "harness claude codex agy default" },
  skip: { section: "repositories", label: "Agents run without asking permission", words: "skip permissions bypass allow all yolo" },
  trust: { section: "repositories", label: "Trusted", words: "trust review autorun hooks" },
  exposed: { section: "repositories", label: "Meshes that see it", words: "exposed to exposure" },
} satisfies Record<string, Entry>;

export type SettingId = keyof typeof CATALOG;

export const sectionOf = (id: string | undefined): Section | undefined => SECTIONS.find((s) => s.id === id);
export const labelOf = (id: SettingId): string => CATALOG[id].label;

/** Whether every word typed is somewhere in the setting's names. */
export function matches(id: SettingId, typed: string): boolean {
  const e: Entry = CATALOG[id];
  const all = `${e.label} ${e.words ?? ""} ${sectionOf(e.section)?.title ?? ""}`.toLowerCase();
  return typed
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((w) => all.includes(w));
}

export const found = (typed: string): SettingId[] => (Object.keys(CATALOG) as SettingId[]).filter((id) => matches(id, typed));

/** A setting's address. */
export const settingPath = (id: SettingId): string => `/settings/${CATALOG[id].section}?at=${id}`;
