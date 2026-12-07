# Proposal 2026-12-B: Codex closer to Claude, and project files that read well

**Status:** accepted 2026-12-07 (the operator asked to close the Codex gaps and to render project
files the way the file viewer does); built for v0.60.0.

## 1. The need

- Codex agents lack features Claude agents have in Aspen (the list given 2026-12-05). Some are
  limits of the runtime; several are only missing on Aspen's side.
- A project's **Files** tab shows every file as plain text in a box. Most project files are
  markdown, and the file viewer (`/view`) already renders markdown, with a source toggle.

## 2. The design

### B-1 Project files read like the file viewer

- One renderer for both (`fileBody.tsx`): markdown rendered with a **rendered / source** toggle,
  JSON indented (**pretty / source**), text with line numbers, images and PDFs shown, anything
  else a download.
- In a project file, a link to another project file opens it in the Files tab; an image a document
  refers to comes from the project's files; an outside link opens in a new tab. Raw HTML in a
  document is shown as text, never run.
- **Edit** stays (on the source), and so do the earlier versions.

### B-2 Codex: background work in the ledger

What Codex runs in the background is its own subagents (`spawn_agent`). Each is a thread with its
own rollout; the rollout's `session_meta.source.subagent.thread_spawn` names the parent thread,
the agent path and a nickname. So:

- The Codex store's `activities` lists a thread's subagents as `agent` activities: running until
  the subagent's last `task_started` has a `task_complete`, with its nickname and path, the time
  it started and ended. A subagent started before the agent's current process counts as stopped
  (the rule Claude's ledger uses).
- The counts, the sidebar pips, the status line, *activity settled* notices, and a node taking the
  agent back (v0.59.2) all read this, as they do for Claude.
- A subagent's transcript opens from the Activity panel (its rollout).
- Subagent rollouts are not separate sessions: they are left out of the repo's session lists and
  of the outside-fork check, which saw each one as a fork of the agent.

Codex's background terminals (unified exec) are not in the ledger yet.

### B-3 Codex: effort

- **Effort** works for Codex agents: Aspen passes it at start (`model_reasoning_effort`) and with
  every turn (`turn/start`'s `effort`), so a change applies from the next turn. Aspen's *max* is
  Codex's *xhigh*.

### B-4 Codex: skills from Aspen

- A Codex agent gets the same per-agent skills folder as a Claude agent (Proposal 2026-11-F), as an
  extra skills root (`skills/extraRoots/set`). When a skill changes, the node rewrites the folder
  and Codex reloads its skills (`skills/list` with `forceReload`), with no restart.

### B-5 Codex: new aspen tools after an update

- When a newer node takes a Codex agent back from its host, it reloads the agent's MCP servers
  between turns (`config/mcpServer/reload`), which restarts the `aspen` bridge with the new node's
  tool list.

### B-6 Codex: branch from an earlier message

- Branching a Codex agent at a message forks its thread through the turn that holds the message
  (`thread/fork` with `lastTurnId`).

### B-7 Codex: recap

- **Recap** works for Codex agents: a short-lived app server forks the thread without saving the
  fork (`ephemeral`), asks for the recap in a read-only sandbox, and closes. The agent's own thread
  is not touched.

### Still Claude-only (limits of the runtime, or out of scope)

- Cost in dollars, deny with a reason, the delivery receipt, plugins and slash commands, and
  workflows (a Claude Code tool).
- Turning an MCP server off and on, or adding one, for a single Codex agent: Codex keeps MCP
  servers in its user config, so this would change every Codex session on the machine.

## 3. Order

One release (v0.60.0): B-1 … B-7.

## 4. As built (v0.60.0)

- Verified on a rig with a real Codex agent (codex-cli 0.153.4): a library skill listed as
  `aspen:rig-greeting` at start, and a skill added while the agent ran came in without a restart;
  effort *max* went out as *xhigh* with the next turn; a subagent showed as a running `agent`
  activity, then completed when it finished, and its transcript opened; recap answered in about
  6 seconds from an ephemeral fork; a branch at the first turn's reply kept that turn and dropped
  the next; the agent was taken back from its host after a node restart.
- **Found on the way:**
  - A Codex subagent that finished after its parent's turn ended was reported as a tool item, and
    the node marked the parent busy with no turn to end it. Between turns, subagent news is now a
    status event: it refreshes the ledger (and raises *activity settled*) without marking the
    agent busy.
  - Subagent rollouts carry `forked_from_id`, so the repo's session list and the outside-fork check
    saw each one as a fork of its parent. They are left out now.
  - `aspen down --stop-agents` (v0.59.0) left each stopped host's file behind, recording the exit,
    so the next start read it as an exit while the node was away and kept the agent stopped
    instead of resuming it. The node now removes those files as it stops them.
- The subagent's task text is not shown yet: Codex sends it to the subagent encrypted, and the
  subagent's rollout does not always repeat it as a user message.
- Project files were checked in the browser: rendered markdown with a table, code, a relative link
  that opened another project file, an image from the project's files, raw HTML shown as text;
  JSON pretty and source; both themes; phone width.
