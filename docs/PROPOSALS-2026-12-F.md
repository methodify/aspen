# Proposal 2026-12-F: The long run

**Status:** accepted 2026-12-19 (the operator: "Let's go ahead and run slate F", with C-1 kept,
C-4 added, continuing at the reset as a project opt-in, and a disk reading added to Machines).
Built in tranches F0 to F5, 2026-12-19. Where the build differs from the design below, an
**As built** note says how.

Ideas F-B1 to F-C4 come from the 2026-12-16 research review ("Aspen research and design review",
the T3 Code study). Each one helps with agents that run for days and are mostly watched from a
phone.

| Tranche | Item | Size |
|---|---|---|
| F0 | Free disk space on Mesh → Machines | Small |
| F1 | B-1: pause at a usage limit, continue at the reset | Small to medium |
| F2 | Replies-only render mode | Small |
| F3 | B-2: steer now or queue, with a queue you can edit (closes H-5, starts N-2) | Medium |
| F4 | C-1: a read-only Changes view | Medium |
| F5 | C-4: an optional worktree at start | Medium |

## F0. Free disk space on Mesh → Machines

**The need.** Disks fill up: transcripts, build folders, caches. A full disk stops agents in ways
that are hard to read (a failed write, a test that can't build).

**The design.**

- Each machine reading carries the disks the node uses: the one under the home folder, the one
  under the node's data folder, and the one under each repo its agents work in. Each disk is listed
  once, with its mount point, its free and total bytes, and what it holds.
- The node reads the disks once a minute (CPU and memory stay at every 10 seconds) and sends them
  with the roster, as it does the other readings.
- Machines shows a line per disk: a bar of the used share and "120 GB free of 1 TB". Hovering
  shows what it holds.
- A disk is **low** below 10% free or below 10 GB free. A low disk turns its bar red and puts a
  **disk low** chip in the machine's head.
- A node older than this release sends no disks; its card shows none.

## F1. Pause at a usage limit, continue at the reset

**The need.** A Claude subscription has a 5-hour and a weekly limit. When one runs out, every
Claude agent on that account stops at the same moment, on every node. Today each one ends its
turn with an error, and nothing says why or when it can go on. Long workflows stop with them.

**What the runtimes report.**

- Claude sends `rate_limit_event` frames: `rate_limit_info.status` is `allowed`,
  `allowed_warning` or `rejected`, with `rateLimitType` (`five_hour`, `seven_day`, …) and
  `resetsAt` (epoch seconds). A turn stopped by a limit also carries the same information on its
  last assistant message (`error: "rate_limit"`, `api_error_params.rate_limit_info`). Extra usage
  ("overage") that is allowed or in use means the agent is not stopped.
- Codex reports a usage limit as a turn error. Where it gives a reset time, the node uses it.

**The design.**

- The adapters turn these into one neutral event: `UsageLimit {limit, blocked, resets_at}`.
- **Paused.** When a limit stops an agent, the node marks it paused: which limit, when it resets,
  and whether it was in the middle of work. The agent's status line reads
  `paused · Claude's 5-hour limit · resets 4:00 PM`, and the agent's row and card show
  **paused until 4:00 PM** in place of idle.
- **One notice.** The node waits 20 seconds after the first agent stops, then raises one notice
  for every agent the same limit stopped: "Claude's 5-hour limit stopped 4 agents; it resets at
  4:00 PM."
- **Continue at the reset.** A paused agent that was in the middle of work can continue when the
  limit resets:
  - A project setting, **Continue at the reset**, off by default, does this for every member.
  - The paused line also offers **continue at 4:00 PM** for one agent, and **continue now**.
  - At the reset, plus a minute, the node sends the agent: "Your usage limit has reset. Continue
    where you left off." It does this only if the agent is still paused, still idle, and hasn't
    been given anything else since.
  - An agent that was idle when the limit came stays idle. Nothing continues on its own unless a
    project setting or the operator asked for it.
- **Cleared.** The pause clears when the runtime reports the limit allowed again, when a turn
  completes normally, or when the operator sends the agent a message.

## F2. Replies-only render mode

**The need.** A long agent read on the phone is mostly tool cards, even folded.

**The design.** A fourth render mode, **replies**, next to chat, console and source. It shows
your messages and the agent's replies only: no tool cards, no thinking, no subagent cards. A
folded line between two messages says what was left out ("12 tool calls"), and opens the turn in
chat mode. The mode is kept per device like the others.

## F3. Steer now or queue

**The need.** You often line up the next instruction for a busy agent. Today a message sent
mid-turn steers the running turn (Codex), or is coalesced into the next turn (Claude). There is
no way to say "after this turn", and no way to take a message back.

**The design.**

- While the agent works, the composer offers two ways to send: **steer** (Enter, today's
  behavior) and **queue** (Alt+Enter, or the queue button).
- A queued message waits on the node, not in the console, so it survives closing the console and
  it works from any device. The node sends the first queued message when the agent finishes its
  turn and is idle, as its own turn; then the next, one per turn.
- The queue shows above the composer: each message with **edit**, **remove** and **send now**
  (which steers it into the running turn). It can be reordered by dragging.
  **As built:** ↑ and ↓ buttons reorder it (they work the same by touch). The node also waits
  until Claude holds nothing written during the turn, since Claude takes held input up on its own
  when the turn ends.
- A paused agent (F1) holds its queue until the pause clears.
- Agents see nothing new: a queued message arrives as an ordinary message from the operator.

## F4. A read-only Changes view

**The need.** Edits made through the shell never show as Edit cards, and on the phone there is no
way to see what an agent changed without SSH.

**The design.**

- A **Changes** view per agent, from its ⋯ menu and the Files page: the repo's changes as git sees
  them. Two sources:
  - **Uncommitted:** `git status` and `git diff HEAD` (new files shown whole).
  - **Branch:** the branch against its base (the merge base with the default branch).
- A **this session** filter narrows the list to files the agent edited since it started.
- Diffs load per file, capped, so a big change doesn't fill the relay.
- **Quote:** select lines in a diff, then **quote** puts them in the composer as a fenced block
  with the file and line numbers.
- Read-only: no staging, committing or reverting. Agents commit under their own rules.
- The node reads git through `quiet_command`, through new federated ops (Observe class), so
  Changes works for an agent on any node.

## F5. An optional worktree at start

**The need.** Two agents in one checkout can edit the same files.

**The design.**

- The start dialog gets **In a new worktree**, off by default, with a branch name (default
  `aspen/<agent>`).
- The node runs `git worktree add -b <branch> <folder>`, then starts the agent in that folder.
  The folder is beside the repo: `<repo>-worktrees/<agent>`.
- The worktree is a repo of its own on the node, with its own handle (`hub-fix` for agent `fix`
  in `hub`), so its address is `fix@hub-fix`. A project keeps the team together across repos, as
  it already does across nodes.
- Stopping or forgetting the agent leaves the worktree. Removing it is a separate action on the
  repo's menu, refused while the worktree has uncommitted changes.
- Migration and repo bundles treat a worktree like any repo.

**As built.** The console makes the worktree first (op `worktree_add`, trust class), then starts
the agent in it, so the spawn itself is unchanged and templates and other nodes work the same.
The folder is `<repo>-worktrees/<repo>-<agent>`, so the handle comes out as `hub-fix`. A branch
that already exists is checked out instead of made, and asking again for the same worktree
reuses it. The worktree inherits the parent repo's trust. **Remove worktree…** (op
`worktree_remove`) shows only on a worktree's repo menu; it is refused while agents run there or
the worktree has uncommitted changes, and it keeps the branch.

## Open points, with my recommendation

1. **F1, Codex:** Codex reports its limits differently and less clearly than Claude. The first
   build reads Codex's usage-limit turn error and shows the pause, without a reset time when
   Codex doesn't give one. *Recommended: yes.*
2. **F5, address:** a worktree agent gets its own repo handle, so it isn't on its parent repo's
   channel. *Recommended: accept that, since projects already group agents across repos.*
