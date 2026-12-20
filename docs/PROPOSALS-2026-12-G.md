# Proposal 2026-12-G: Project work

**Status:** accepted 2026-12-19 (the operator: "let's run proposed slate G", with taking work from
the ledger opt-in, and easy to turn on for a project or its agents). Open points below are decided
with the operator before the build.

A project today has a team, a charter, a thread, decisions, files and pins. What it doesn't have
is a list of the work itself, a memory its members share, or anything that notices when the team
needs the operator. Agents keep their work in their heads, in a markdown file, or in `bd` in one
repo; a lesson one member learns stays with it; and a stalled agent looks the same as a busy one
until someone opens it.

The ideas come from the Gas Town and Beads deep dive (`research/2026-12-19-gastown-beads-deep-dive.md`
in the aspen project's files, §5), built natively on Aspen's own sync instead of Dolt and git.

| Tranche | Item | Size |
|---|---|---|
| G1 | A work ledger per project | Medium to large |
| G2 | Project memory (M-1) | Small to medium |
| G3 | A watchdog that tells you (covers B-5) | Medium |
| G4 | Agents take ready work when idle (N-2), opt-in | Small to medium |

G1 comes first and G4 needs it. G2 and G3 stand alone.

## G1. A work ledger per project

**The need.** A team of agents needs one list of what is to be done, who is on it, and what waits
on what, that every member and the operator read and change, on every node.

**The item.** One row per item:

- `id`: `w-` and 4 to 6 hex characters from a hash of the project, the node, the time and the
  title, lengthened on a collision. Short enough to say in a message (`w-3f9a`), unique across
  nodes without asking anyone.
- `project`, `title`, `body` (markdown), `kind` (`task`, `bug` or `question`), `priority` (0 to 3,
  default 2).
- `status`: `open`, `in_progress`, `blocked`, `deferred` or `done`. `done` carries a `reason`.
- `assignee`: an agent's address, `operator`, or none. `claimed_on`: the node that granted the
  claim.
- `deps`: `{blocks: [ids], parent: id}`. Only these two affect readiness. `found_from` records the
  item a new one came out of.
- `defer_until` (epoch seconds), `labels`, `metadata` (an object, for anything else).
- `by`, `at`, `edited`, and a stamp per field.

**Ready** means open, no open item blocks it, not deferred past now, and unassigned or assigned to
whoever asks.

**Storage and sync.** Its own table (`project_work`), not inside the board row: hundreds of items
would otherwise ride every board sync. It rides the roster like project files: a digest, and a
pull from a peer whose digest differs. Two edits merge field by field by stamp, as boards do. A
claim is decided on the node that holds the item's latest revision; two claims made apart keep the
earlier one and tell the later claimant it lost.

**Agent tools**, beside the `project_*` tools, on the agent's own project when it is on one:

- `work_list` (`ready`, `mine` or `all`, with a status or label filter)
- `work_get` (an id)
- `work_add` (title, body, kind, priority, deps, assignee)
- `work_update` (status, notes appended to the body, deps, assignee, labels)
- `work_claim` (an id, or `next` for the best ready item)
- `work_close` (an id and a reason)

The names follow beads-mcp where they fit, so prompts written for Beads mostly work.

**Console.**

- A **Work** view on the project page: the list with filters (ready, in progress, blocked, done,
  by member), add and edit in place, drag to reorder priority, and a strip showing what blocks
  what.
- The open items count, and what each member is on, in Brief and on the project card.
- An item links to the agent on it; an agent's header shows the item it is on.

**Interop.** Import and export Beads JSONL (the `.beads/issues.jsonl` shape), so items already
kept in `bd` come in, and can go back out.

## G2. Project memory

**The need.** A lesson one member learns ("the staging deploy needs `--no-cache`") should reach
the rest of the team, on every node and in every repo, and the operator should see and edit it.

**The design.**

- Keyed notes on the project: `{id, key, text, type, by, at, edited, removed?}`, a set merged by id
  like decisions. Types as in Claude's memory: `feedback`, `project`, `reference`.
- Agent tools: `project_remember` (key, text, type; the same key replaces), `project_recall` (all,
  or matching a word), `project_forget` (a key).
- Each member's start instructions carry the notes after the project's charter, within a byte
  budget. Past 80% of the budget, Brief warns; past the budget, the oldest notes are left out of
  the instructions and stay reachable through `project_recall`.
- A note added while members run reaches them as an ambient notice, as a charter edit does.
- The operator reads, adds, edits and removes notes in Brief.
- Claude's own memory, and its sync between nodes (MEMORY.md), stay as they are.

## G3. A watchdog that tells you

**The need.** A stalled agent, a test run that hangs, or a team that went quiet look the same as
work in progress until someone opens each agent.

**The rule.** The node notices and tells the operator. It doesn't restart anything on its own, it
doesn't call an agent stuck from one signal, and an agent paused at a usage limit is paused, not
stuck. Everything comes from data the node already has; nothing asks a model.

**Signals.**

- **Quiet while busy.** A turn is busy, no event has come from the runtime for N minutes, and no
  tool is running.
- **Long tool.** One tool call has run past M minutes.
- **Retrying.** The runtime has retried its API calls several times in a row.
- **Exited mid-turn.** The process ended while busy. The notice offers **start again**.
- **A project went quiet (B-5).** The last busy member of an active project went idle, exited or
  paused. One notice per project, with each member's last reply line; members paused at a limit
  are listed as paused.
- **Work with nobody on it.** An item in progress whose assignee is stopped. The item and Brief
  show it; it goes back to ready only when the operator says so.

**Where it shows.** A mark on the agent (`quiet 14m`, `tool running 40m`) on its row, card and
status line; one notice per occurrence, gathered like the usage-limit notice; and a short list in
Brief.

**Stuck or thinking?** A button on a quiet agent asks a side copy of it (the recap path, an
ephemeral fork) for one line on what it is doing, and shows the answer beside the mark. It doesn't
disturb the agent. Claude and Codex only; agy has no recap.

## G4. Agents take ready work when idle

**The need.** An agent that finishes its item should go on to the next one without the operator
handing it over.

**The design.**

- **Off unless turned on.** A project setting, **members take ready work when idle**, and a
  per-agent choice of on, off, or as the project says. The project also says what members take:
  **assigned, then ready** (items assigned to the agent first, then unassigned ready items by
  priority; the default) or **assigned only**. Both are one switch away: on the project
  page's settings and the Work view, and in the agent's ⋯ menu.
- When an agent with it on goes idle, and it is not paused, not waiting on the operator, holds no
  question, and has nothing queued from slate F, the node sends it its next item as an ordinary
  message naming the item, and marks the item in progress and assigned to it.
- One item in progress per agent at a time.
- Permission prompts apply as always; taking an item never approves anything.
- Items carry the operator's intent already, so there is no extra confirmation per item.
- The queue from slate F goes first: a message the operator queued is sent before the next item.
- N-3 (scheduled sessions) can later reuse `defer_until`: an item that becomes ready on a schedule.

## The project as the root

The operator is weighing whether agents should belong to exactly one project, with the project as
the root of most things. This slate doesn't make that change. It is built so the change stays
cheap either way:

- The ledger, memory and the work setting all hang off the project, never off a repo or a board's
  layout.
- An agent's tools default to its project when it is on one, and ask which when it is on several,
  as `project_*` does today. With one project per agent, the question never comes up.
- A one-agent project gets every feature here; nothing assumes a team of several.
- Where the slate meets an agent on several projects (which project's next item it takes, whose
  notes it gets), the choice and its cost are written down in the as-built notes, as evidence for
  the decision.

## Decisions (the operator, 2026-12-19)

| # | Point | Decision |
|---|---|---|
| 1 | What an agent takes when idle | A project setting: **assigned, then ready** (the default) or **assigned only** |
| 2 | Memory at start | Notes in the start instructions within a budget, plus the tools |
| 3 | Watchdog defaults | On everywhere, notices only; quiet at 15 minutes, long tool at 30; changeable per project |
| 4 | Who may change items | Any member adds, claims, updates, closes, and assigns to a teammate |
| 5 | Beads import and export | In this slate |
| 6 | Stuck or thinking? | In this slate, as a button |

## Open points, as proposed

1. **What an agent takes when idle.** Items assigned to it first, then unassigned ready items by
   priority (recommended); or only items assigned to it.
2. **Memory at start.** Notes in the start instructions within a budget, plus the tools
   (recommended); or the tools only.
3. **Watchdog defaults.** On for every project, notices only, with quiet at 15 minutes and a long
   tool at 30, changeable per project (recommended); or off until turned on.
4. **Who may change items.** Any member adds, claims, updates and closes items, and may assign to a
   teammate (recommended); or members may only assign to themselves, and closing someone else's
   item is the operator's.
5. **Beads import and export.** In this slate (recommended; small), or later.
6. **Stuck or thinking?** In this slate as a button (recommended), or later.

## As built (2026-12-19)

- **G1.** The ledger is `work.rs`, one row per item in the table `project_work`, synced by its own
  roster digest (`work_digest`) and op (`project_work`). Fields merge one by one by hybrid-clock
  stamp; `assignee`, `claimed_on` and `claimed_at` merge as one group, and of two claims made on
  different nodes the earlier wins, as the decision said. A node whose agent lost a claim, or was
  handed an item, tells it with an ambient notice. Ids are `w-` and four or more hex characters
  that grow on a clash; an imported Beads item keeps its own id (`bd-1`), and every tool accepts
  it as given. The agent tools are `work_list` (ready, mine or all, with filters), `work_get`,
  `work_add`, `work_update` (a note is appended with the author and the time), `work_claim` (an
  id, or `next`) and `work_close` (it reports items that became ready). The console's **Work**
  tab on the project page filters by status and assignee, adds items in a dialog, changes status,
  assignee, priority and kind in place, and imports and exports Beads JSONL (status `closed` ↔
  `done`; `blocks`, `parent-child` and `discovered-from` dependencies; description, design,
  acceptance criteria and notes folded into the body). `project_get` gives each agent a work line
  and its own open items.
- **G2.** Memory is a set field on the board (`Board.memory`), merged by id like the decisions; a
  note's id is its key, normalized (lower case, spaces as dashes), so the same key remembered on
  two nodes is one note. Start instructions carry the newest notes that fit the budget (4,000
  bytes, `settings.memory_budget`), oldest first, with a line saying how many were left out; a
  member added later gets them in its briefing. A change reaches running members as one ambient
  notice listing what was added, changed or forgotten. The **Memory** card in Brief shows the
  bytes against the budget, warns past 80%, marks notes left out of start instructions, and adds,
  edits and forgets notes. A console write to the board can't touch memory; it goes through
  `/memory`.
- **G3.** The watchdog is `watchdog.rs`: every runtime event passes through it in the session's
  pump (the time, tool calls in flight from `ToolUse` to `ToolResult`, API retries from Claude's
  `api_retry` and Codex's retrying errors), and a 30-second loop looks at busy sessions that are
  not paused, not asking the operator and not in a recap. It skips `Agent`, `Task` and `Workflow`
  for long tools, since those run as long as the work they start. One notice per kind per look
  (`watch`, gathered like the usage-limit notice), once per stretch. An exit mid-turn raises
  `watch` in place of `exited`, except when the operator stopped it or the node is going down. The
  project-quiet notice (`project_quiet`, B-5) comes from the node whose member ran last, a minute
  after the last member stopped running, with each member's state and the first line of its
  last reply. The mark shows on the Now card, the working-set row, Brief's team list and the
  status line. **Stuck or thinking?** asks Codex's ephemeral fork; for Claude it runs
  `claude -p --resume <session> --fork-session --no-session-persistence --tools ""`, which reads
  the transcript as it stands, even mid-turn, and saves nothing (about 11 seconds on the rig).
  agy has no side copy, so the button is hidden for it. Thresholds come from the lowest any of
  the agent's projects sets (`watch_quiet_min`, `watch_tool_min`; the project ⋯ menu steps
  through them). **Nobody on it**: the Work list flags an in-progress item whose assignee is
  stopped, and Brief's Work card lists those items; nothing moves on its own.
- **G4.** `take.rs`. The node looks after the slate F queue has had its turn (the queue's own
  gates: idle and settled, not paused, no open prompt, nothing queued), and again when something
  on the project may have become ready or the setting changed. It claims the item and sends
  it as an ordinary message that names the item and says how to close it; if the send fails, the
  item goes back to open. The settings are `take_work`, `take` (`assigned_then_ready` or
  `assigned_only`) and `take_agents` (per agent: true or false; absent means as the project
  says). `work_claim next` follows `take` too. On the rig, a Claude agent took four items in turn
  by priority (it set the one with no details to blocked, with a reason) and stopped when none
  was left.

**Optional per project (the operator, 2026-12-20).** Work items and project memory change how a
team works, so each is a project setting: `settings.work` and `settings.memory`, both shown as
rows in the project ⋯ menu. Absent means off, so every project from before v0.67, and any
project that reaches a node from an older one, stays as it was until the operator turns them
on. The node turns both on for a project the console makes from this version on (the row is new
and the write comes from the console). Off, a project keeps its items and notes: the Work tab
and Brief's Work and Memory cards are hidden, the `work_*` and memory tools refuse with a
reason, start instructions and `project_get` leave them out, and nobody takes work. Opening the
Work tab by its link while off offers **turn on work items**. The watchdog doesn't depend on
either and stays on everywhere.

**The project as the root: evidence.** Where an agent is on several projects, the slate had to
choose, and each choice cost something:

- Taking work goes through its projects in the order the node lists them and takes the first
  ready item; there is no ranking across projects. "One item in progress" counts across all of
  them.
- The per-agent take choice in the agent's ⋯ menu writes to every project it is on, because the
  menu has no good way to ask which. Different choices on different projects read as "as the
  project says" there.
- The watchdog's thresholds are the lowest of its projects', since a session has one clock.
- Start instructions carry the notes of every project it is on, each under its own heading,
  each within its own budget, so the total grows with the number of projects.

With one project per agent, none of these comes up.
