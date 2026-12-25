# Usage: tokens and cost, per session, repo, node, model

**Status:** reference for what is built (2026-09-07, v0.15; turn costs,
reading, and projects redone 2026-12-22, w-ada2). Proposal:
PROPOSALS-2026-09-B.md §4. Code: `crates/aspen-claude/src/usage.rs`,
`crates/aspen-node/src/turn_cost.rs`, `node::usage_rows`,
`store::turn_costs`, the `usage` op, `GET /api/usage` and `GET
/api/agents/{name}/usage`, `ui/src/pages/Usage.tsx`,
`ui/src/usageGroups.ts`, the status-bar popover in `Session.tsx`.

## 1. Where the numbers come from

Two sources, kept apart on purpose:

- **Tokens, from the transcript.** An assistant line carries
  `message.usage` (input, output, cache read, cache creation) and
  `message.model`. Claude writes a line for each content block and repeats
  the message's usage on each, so a message counts once, by its id (before
  v0.76 every line counted, which came to about twice the tokens and
  calls). `usage::session_usage` folds them per model over the main
  transcript and every subagent file, and counts operator prompts as turns.
- **Money, from the runtime.** Aspen does not keep a price table. Claude
  reports a running total at each turn's end, and saves it to the
  transcript in a `cost-state` line when its process ends.

### What a turn cost

A turn's cost (`cost_delta` on its `turn` event) is the total at its end
less the total before it. The total before a process's first turn is where
the process started counting:

| The process | Starts from |
|---|---|
| New session | zero |
| Resumed session, or a fork | the last total saved in the transcript (the parent's, for a fork) |
| Taken back by a restarted node | its last recorded turn: it is the same process |
| Resumed, but nothing was saved | zero |

A total lower than the one before it started again from zero. Each `turn`
event names its `session`.

Before v0.76 a process's first turn had no total before it, and was
recorded at the session's whole lifetime cost. At its first start, v0.76
works those turns out again from the totals saved in the transcript, and
keeps what each said in `cost_was`. When the transcript can't be read, the
turn before gives the figure; when that can't either, the turn's cost is
unknown and counts as nothing.

### Side copies

A question to a side copy ([CONSULT.md](CONSULT.md)) leaves no transcript, so its
figures come from the `consulted` event on the agent that was asked. They are
added to that agent's tokens, its lifetime, and the range. The event names the
model and the cost since v0.82.0. An older one adds only its tokens, to the
total.

### Lifetime

A session's lifetime cost is the largest of the total saved in its
transcript, its last turn's total, and the sum of its agent's recorded
turns. The saved total is behind while the session runs, and a process that
was cut off never saved its own, so Claude's total goes back when that
session is resumed. A range is therefore never more than the lifetime. A
fork's lifetime includes its parent's, up to the fork.

### Reading it quickly

A transcript only grows, so a node keeps how far it read each file and
reads what was added. A session whose files didn't change isn't read at
all. Both are kept in `usage-cache.json` in the data folder, so a restart
goes on from there; if you delete the file, the node reads the transcripts
again. A node brings this up to date at start and every five minutes.

## 2. Surfaces

- **Usage page** (`/usage`, `u`): one row per session across the estate
  (this node plus every linked peer, `usage` op), grouped by session, node,
  repo, model, or project (`1`–`5`), over today / this week / all (`t`).
  Today starts at midnight where the reader is, the same moment for every
  node. Columns: turns, calls, in, cache read, cache write, out, models
  (subagent count folded in), lifetime, and what the range's turns cost.
  A dash means that no turn in the range has a cost.
- **By project**: a session on two projects counts in full on each, and
  once in the page's total; the row says how many it shares. Sessions on
  none are under "Not on a project".
- **A slow node doesn't hold the page.** After 1.5 seconds the page shows
  the nodes that answered, with a late node's last answer if it gave one,
  and names the ones it waits for. It also names nodes before v0.76, whose
  range costs can be too high.
- **Session status bar**: the cost figure opens a popover with tokens
  by model and the subagent share; when the harness has not priced the
  session it shows the observed spend instead and says so.
- `<synthetic>` model rows with no output are hidden.

## 3. Verified (rig, 2026-09-07)

Six sessions on three nodes listed with tokens from their transcripts
(one with three subagents folded in) and today's observed spend; the
popover on a live session showed its model split.

## 4. Not built

An estimate from a configurable price table for models the harness has
not priced; per-turn tokens on the turn-end marker; budgets and alerts.
