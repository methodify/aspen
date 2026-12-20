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
