# Activity: tasks, subagents, workflows, monitors

**Status:** design reference for what is built (2026-09-07, v0.14).
Proposal: PROPOSALS-2026-09.md §8. Code: `crates/aspen-claude/src/
activity.rs` (the ledger), `transcript.rs::rehydrate_file` (subagent
transcripts), counts in `node.rs`, routes and ops in `api.rs` /
`federation.rs`, the drawer and subagent mode in `ui/src/pages/Session.tsx`,
chips in Now, the board pane bar, and the rail.

## 1. Where the facts are

A session's side work leaves a complete trail in its own transcript:

| activity | start | id | end |
|---|---|---|---|
| task | `Bash` or `PowerShell` tool_use with `run_in_background: true` | its tool_result: "Command running in background with ID: X" | a `<task-notification>` user line with `<task-id>X</task-id>` and `<status>` |
| agent | `Agent` (or `Task`) tool_use | its tool_result: "agentId: X" (async); a synchronous agent returns its result in the same call and is *done* at once | the notification, as above |
| workflow | `Workflow` tool_use | "Task ID:" in the result (run id `wf_…` kept as `detail.run_id`; see §Workflows) | the notification, or the run's state file |
| monitor | `ScheduleWakeup` / `CronCreate` / `Monitor` tool_use | the tool_use id | (a wakeup fires once; shown as scheduled) |

A subagent's own transcript lives beside the session's: `<project>/
<session>/subagents/agent-<id>.jsonl`, with `agent-<id>.meta.json`
carrying the tool_use id — which is how a synchronous agent's transcript
is found too.

## 2. The ledger

`activity::derive` replays lines into `Activity {id, kind, label,
tool_use_id, started_at, ended_at, status, detail, has_transcript}`;
`activities(repo, session)` caches the result by the transcript file's
size and mtime, so the roster can carry counts every tick without
re-parsing a large file, and a live session's ledger is always as fresh
as its last write. **The stale rule**: an activity still "running" that
started before the current process was spawned (`agents.last_spawned_at`)
is marked `unknown` — the harness that owned it is gone and its
notification will never come. **A shell command runs only while its
process does**: Claude reports a command's end at the next turn, and
sometimes never, so a command with no matching process under the agent
reads `ended`. When the node can't read the processes, the ledger stands.

A process is matched to a command (`runs` in `procs.rs`) by the first of
these that applies:

1. **Its output file.** On Linux, a command's output goes to
   `…/tasks/<id>.output`, and `<id>` is the command's.
2. **Its text**, on the command line, when the process started when the
   command did. Many commands start alike, and the same one runs again and
   again, so the text alone isn't enough.
3. **Its time.** Claude can also give a shell its command in a variable or
   through its input, and the command line then doesn't show it. Such a
   shell matches the command that was launched when it started: at most 20
   seconds before Claude recorded the call, and 10 after. PowerShell on
   Windows is always such a shell.
`node::background` applies both rules, and every list, count, notice, and
"start idle agents again" uses it. The node looks again every minute at each
agent that is mid-turn, and at each idle one with a command running, so a
count can be up to about a minute behind. A look during a turn changes the
counts only: the notice that work has ended waits for the turn's end. Counts (`running`, `agents`, `tasks`,
`workflows`, `monitors`) ride the agent JSON and the roster as
`activities`, for live sessions only.

## 3. Surfaces

- **Signal**: the status line above the message box says it after the
  agent's state (`idle · 1 command running`), and a click opens the drawer;
  the agent's header doesn't repeat it. A Now card has the same words
  (`background.ts`: commands, subagents, workflows, monitors). The rail's pinned/recent rows show
  a green pip beside the name while anything runs (v0.31.3) — separate
  from the presence bars, which say whether the agent is in a turn. A
  **red pip** (v0.34.1) means the session is waiting on the operator: a
  permission prompt or an `AskUserQuestion` is open (`/api/needs`
  prompts, polled every 3 s). A board in the rail carries the net of its
  panes' red pips, so a board with any waiting session lights up too.
  Dynamic boards accept `has activity` as a state.
- **Drawer** (*activity* in the session bar's ⋯ menu, page or pane; the
  status line's count opens it too): the
  ledger newest first, running first, each with kind, label, elapsed or
  duration, status, and detail — a task's command and summary, an
  agent's type and prompt, a workflow's run id, a monitor's schedule.
  Polled every 3 s while open. The panel's head has a time range (8 hours,
  24 hours, 7 days, or all; 8 hours until you choose, and the browser
  remembers it): what still runs always shows, the rest by when it ended,
  and the last line says how many older items are left out.
- **Subagent view**: an agent with a transcript opens at
  `/session/<name>/agent/<id>` — the session view in read-only mode over
  the subagent's file, same tool cards and markdown, re-fetched every 3 s
  while the agent runs; served locally or over the mesh (`subagent` op).
- API: `GET /api/agents/{name}/activities`, `GET /api/agents/{name}/
  subagent/{id}`; mesh ops `activities`, `subagent`.
- **Fleet-wide (v0.15)**: `GET /api/activities` gathers every running
  item on this node and every up peer (`fleet_activities` op), tagged
  with the agent's full address; Now shows them as an **Activity** band
  between *Needs you* and *The fleet*, grouped by agent, present only
  while something runs. Remote agents' counts now survive the roster
  (`RemoteAgent.activities`), so chips show for peers' sessions too.
- **Task notifications (v0.15)**: a `<task-notification>` user line
  renders as a collapsed card (summary, status, task id) instead of a
  bubble; click to read it.

## 4. Verified (rig, 2026-09-07)

A session asked to start a 50 s background command and an Explore
subagent: the ledger showed the task running with its id and command and
the (synchronous) agent done with its result; counts reported one
running task; the subagent's transcript rendered in the subagent view.
Tasks from before a restart were settled as `unknown`.

## 5. Not built

Cost roll-up from subagent transcripts (USAGE.md folds their tokens);
a live tail of a subagent over a socket rather than a poll;
recognizing tasks the harness stopped without a notification (they age
out with the stale rule at the next restart).

## A resumed agent (v0.54.2)

A finished (or interrupted) agent can be resumed: the session calls `SendMessage` to its id,
and the result says so with `resumedAgentId` (`"Resuming agent …"`, or "was stopped …; resumed
it in the background"). A message to an agent still running only queues ("Message queued for
delivery … at its next tool round") and changes nothing. On a resume the agent's row runs again:
`status: running`, `ended_at` cleared, `detail.resumes` counted and `detail.resumed_at` set; the
next `<task-notification>` for the id ends it as before. An agent this transcript never launched
gets a row of its own from the resume. Settling after a restart counts from the resume, so an
agent resumed after a reboot is not marked `unknown` for having first started before it. Rows read
*resumed* (or *resumed ×N*) and time from the resume.

Checked against a real session with twelve resumed agents (one resumed five times): each ran
again from its resume and ended at its later notification.

## Details, stop, processes (v0.24, PROPOSALS-MCP.md §6.4)

The composer's status line carries the running count (`1 monitor ·`)
and opens the drawer; a row opens to status, runtime, script, purpose
and output; **stop** terminates the process running the script (a child
of the session's process, matched as described above; when only the time
matches and another command could be meant, it refuses), after which the
harness reports the task ended and the ledger settles it — until it
does, the row reads `stopped (by you)`. Child processes no ledger row
explains (a hook-launched monitor) are listed under "processes under
this session" with a stop of their own. Monitors keep the whole script
and the tool's replies in `detail.command` / `detail.output`.

## Where a task's end is read from (v0.34.3)

A background task's end reaches the transcript in more than one shape
(all seen in real sessions, CLI 2.1.25x–2.1.27x): a `user` line whose
content is the `<task-notification>` as a plain string; a `user` line
carrying it as a text block; and — when the harness absorbed the
notification mid-turn — only an `attachment` line (`commandMode:
task-notification`) plus the `queue-operation` enqueue/remove pair,
never a user line at all. The ledger read only user text blocks, so
tasks that ended mid-turn showed *running* for hours. It now reads all
four carriers (the first report ends the task), and the node adds a
second source for shell tasks: a task the ledger still calls running
whose command no child process runs any more is reported `ended` with
a note, so the panel never says *running 2h* about a process that is
gone.

**Subagent traffic (v0.34.4).** A running subagent's frames ride the
parent session's stream marked with `parent_tool_use_id`
(CLAUDE_RUNTIME_REFERENCE.md §5.2). They painted the subagents' web
fetches into the main transcript and set the session's "last tool". The
normalizer now drops a subagent's text, deltas and tool results; its
tool calls pass, still marked, and the node and console ignore them for
the transcript, the last tool and History. The subagent's work is in
the activity panel (its own transcript opens from there).


## Workflows (v0.46, PROPOSALS-2026-09-O §2)

**The ledger.** A workflow's launch result reads `Workflow launched in
background. Task ID: w… / Summary: … / Transcript dir: …/wf_<run>`. The
row's id is the **Task ID** (the `<task-notification>` that ends it names
that); `detail.run_id` is the run (`wf_<run>`, or the `resumeFromRunId`
input on a resume); the label is the script's `meta.name` (quoted), else
the saved script's file name on a resume, else the Summary line;
`detail.description` is `meta.description` or the Summary. A resume is
the same run under a new Task ID: the rows fold into the newest launch
with `detail.attempts`. Before v0.46 the id was the run id, so no
notification ever matched and every workflow read *running* until the
process restarted; and the name parse stopped at the quote.

**The state file as a second source.** When a run ends the harness
writes `<session>/workflows/wf_<run>.json` (`status`, `workflowName`,
`phases`, `workflowProgress`, `result`, `logs`, `agentCount`,
`totalTokens`, `totalToolCalls`, `durationMs`, `scriptPath`). If it was
written after the launch started, its status settles the row (so a run
that ended across a restart reads *completed*, not *unknown*) and its
totals land in `detail`.

**Live progress.** Claude Code streams `system/task_progress {task_id,
usage{total_tokens, tool_uses, duration_ms}, last_tool_name, summary,
workflow_progress[]}`; the node keeps the latest frame per task on the
live session (`task_progress`, 64 max) and summarizes a running
workflow's onto its row as `detail.progress {agents, done, running,
queued, failed, phase, tokens, tool_uses}`.

**One run.** `GET /api/agents/{name}/workflows/{run}` (mesh op
`workflow`) answers `{run_id, task_id, name, description, status,
started_at, ended_at, duration_ms, total_tokens, total_tool_calls,
agent_count, attempts, logs, phases[{index, title, detail, agents[{agent_id,
label, phase, model, state, attempt, retry_reason, started_at,
last_progress_at, duration_ms, tokens, tool_calls, last_tool,
last_tool_summary, prompt_preview, result_preview, has_transcript}]}],
results[{key, report}], script_path, source, live?}` — from the streamed
progress while it runs (`source: live`), else the state file (`state`),
else the live journal (`subagents/workflows/wf_<run>/journal.jsonl`:
`started`, `result`) plus each agent's transcript, read for its start,
model, tool calls, last tool and context size, cached by size and mtime
(`journal`). An agent's *tokens* is its final context (input + cache of
its last turn), as the harness counts it.

**The page.** `/session/<name>/workflow/<run>` (from the Activity row's
name): the header (status, elapsed, agents, tokens, tool calls, attempts,
source), the phase rail (done / total, running), the selected phase's
agents (state, label, model, elapsed, tokens, tools, last tool; a row
expands to its prompt and report; the label opens its transcript in the
subagent view, which now finds workflow agents under
`subagents/workflows/`), the logs (retries, stalls) and the script.
Polls every 3 s. On a phone the row keeps the label, elapsed, last tool
and tokens.

### Progress frames, one row per agent (v0.55.2)

A running workflow's live frames are merged as they come (the node keeps the latest list). An
agent is keyed by its run `index`, which its first, queued frame already has; its `agentId` comes
only once it starts. A newer frame's fields replace the held ones, and a field it lacks (an id
learned earlier) stays. Keying by `agentId` alone had made a queued agent and the same agent
running two rows, both in the phase's count.

