# Proposal 2026-12-A: Agents that outlive their node

**Status:** accepted 2026-12-02 (the operator asked for a design: update a node without
interrupting its agents); built for v0.59.0. Section 8 says what changed while building it.

## 1. The need

The operator runs projects whose Claude agents work for days or weeks without stopping: long
workflows, and chains of workflows. Many of the fixes made in Aspen come from those projects, but
the projects can't use them. To update, a node has to restart, and when a node stops, its agents
stop too. So the busiest nodes stay far behind the release (on 2026-12-02 this node is on v0.56.2,
two releases back). The drain policy only helps an agent that goes idle, and these agents don't.

The goal: **update a node, or restart it, or survive its crash, while its agents keep working**,
and have the new node pick them up where they are.

## 2. Why an agent stops today

The node is the agent's parent, and the agent's only line to the world is a pipe the node holds.

| Runtime | How the node runs it | What else goes through the node |
|---|---|---|
| Claude | `claude --print --input-format stream-json --output-format stream-json --permission-prompt-tool stdio`, with stdin, stdout and stderr piped to the node (`aspen-claude/src/process.rs`, `kill_on_drop`) | Every permission prompt (`can_use_tool`), and the `aspen` MCP server itself: its calls arrive as `mcp_message` control requests on the same pipe and the node answers them in process (`mcp.rs`). |
| Codex | `codex app-server --listen stdio://`, JSON-RPC over the pipes (`aspen-codex/src/rpc.rs`) | Approvals come over the pipe. The `aspen` MCP server is a separate `aspen mcp` bridge that Codex starts, which calls the node's HTTP API. |

When the node exits, the pipes close. Claude reads end of file on stdin and exits, and Codex does
the same. On start, the node resumes every agent that was marked running (`auto_revive`, `claude
-r`). The conversation survives, but whatever was running inside the process does not: background
subagents, workflows, monitors, and the turn in flight.

So the requirement is concrete: **something other than the node must hold the agent's pipes, and
the node must be able to let go of them and take them back.**

## 3. The options

| Option | How it works | Verdict |
|---|---|---|
| **A. An agent host per agent** | A small process sits between the node and each agent. It holds the agent's pipes, keeps what the agent says while no node is listening, and lets a node connect to it. | **Proposed.** Works the same on Windows, macOS and Linux and for both runtimes; an agent also survives a node crash. |
| B. Hand the pipes to the new node | The old node passes its open pipes to the new binary (`exec` on Unix, inherited handles on Windows), with its state written to a file. | Rejected. The new node has to restore every in-flight protocol state exactly, a crash still kills everything, and Windows has no `exec`. |
| C. One supervisor per node | A single long-lived process holds every agent's pipes. | Rejected. It has the same update problem one level down, and one fault stops every agent. |
| D. Let the runtime listen on a socket | Codex's app server can listen on a socket; the node would connect to it. | Partial. Claude has no such mode, so it would only cover half of the runtimes. |
| E. A terminal multiplexer (tmux and similar) | Run the agent inside a terminal session that outlives the node. | Rejected. Aspen needs the structured stream, not a terminal screen, and Windows has no equivalent. |

Option A is how container runtimes keep containers running while their daemon restarts: each
container has a small shim that owns its pipes, and the daemon reconnects to the shims when it
comes back.

## 4. The design

### H-1 The agent host

- **What it is:** `aspen host`, a subcommand of the same binary, run once per agent. It starts the
  runtime (Claude or Codex) as its own child, holds its stdin, stdout and stderr, and does nothing
  else. It doesn't understand the protocol beyond the one rule in the next point. That keeps it
  small and lets it stay the same across many releases (the split `process.rs` already makes:
  "schema-ignorant by design").
- **Open requests:** when the agent asks the node something (a permission prompt, an MCP call,
  a Codex approval), the agent waits for an answer. The host keeps every request that has no answer
  yet, so a node that connects later gets them again and can answer them. It needs one matching rule
  per runtime: Claude's `control_request` and `control_response` by `request_id`, and JSON-RPC
  requests and responses by `id`.
- **Output while no node is connected:** the host numbers every line the agent writes and keeps
  them in a journal file, up to a size limit. A node that connects says the last number it has
  handled and gets everything after it. If the journal has rolled past that point, the host says so,
  and the node reads the gap from the transcript on disk, which it does already.
- **Where to reach it:** a loopback TCP port (`127.0.0.1`, chosen by the system), the same on
  every platform. Each host has a random secret that reaches it in its environment, never on its
  command line, and a node must present it before the host says anything. The host writes its port,
  its secret, the agent's name, its pids, its version and its protocol to `<data>/hosts/<agent>.json`
  (mode 0600 on Unix).
- **Outliving the node:** the node starts the host detached, in its own session (`setsid`) on Unix,
  and with `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` and breakaway from any job on Windows. The
  `aspen up -d` path already starts the node itself this way. The supervisors are set up for it too:
  systemd's `KillMode=process` and launchd's `AbandonProcessGroup` are already in Aspen's units.
  Windows' Task Scheduler needs checking (see section 6).
- **A binary that doesn't change under it:** the host runs from its own copy of the binary,
  `<data>/hosts/bin/aspen-<version>`, made when the first host of that version starts. On Windows,
  the updater renames the running `aspen.exe` to a single `.exe.old` slot. A host running from
  `aspen.exe` would block the second update after it. The Codex `aspen mcp` bridge runs from the
  same copy, for the same reason.
- **When it ends:** the host exits when its agent exits. It records the exit code in its file, so
  a node that was away when it happened still learns how the agent ended. Stopping an agent from
  the console tells its host to stop the agent, as **stop** does today.

### H-2 The node connects to its hosts

- **At start:** before it resumes anything, the node reads `<data>/hosts/`, connects to every host
  whose process is alive, and takes those agents back as running. `auto_revive` then resumes only
  the agents that are marked running and have no host.
- **Taking an agent back without restarting it:** the node builds the session the same way, but
  over the host's socket instead of a new process, and it skips Claude's `initialize` handshake,
  because the agent already did it. The node keeps the handshake result in the host (an opaque note
  the node can set and read back), so it doesn't need it again.
- **Answers the agent is still waiting for:** the node replays the open requests, so a permission
  prompt that was waiting when the old node stopped shows up again in the console.
- **New tools for the agent:** a new node may serve new `aspen` tools. For Claude, the node asks
  the agent to reconnect its `aspen` MCP server (`mcp_reconnect`, already in `session.rs`), and the
  agent lists the new tools. For Codex, the `aspen mcp` bridge retries its calls while the node is
  away, then talks to the new node. Skills and plugins refresh the way v0.58.0 already does it: the
  node rewrites the folder and reloads the plugins.
- **What can't change without a restart:** the charter and other start-up arguments still take
  effect the next time the agent starts, which the console already says.

### H-3 What stopping a node means

| What happens to the node | Its agents |
|---|---|
| Update, restart, or a crash | Keep running. The new node connects to their hosts when it starts. |
| `aspen down` | Keep running, and `aspen down` says how many. To stop them too, run `aspen down --stop-agents`. |
| **Stop** on an agent, or **stop all** on a project | That agent stops, as now. |
| The machine restarts | Everything stops. On start, the node resumes them from their transcripts, as now. |

- **While no node is connected,** an agent keeps working until it needs the node: a permission
  prompt, a call to an `aspen` tool, or a message from the bus. Then it waits. Nothing is lost; the
  wait ends when a node connects.
- **The console says so:** `aspen status` and the Mesh page show agents that run without a node
  (for example, "2 agents are running; no node is connected to them"). On the agent's page, the gap
  shows as a line in the transcript ("the node restarted; the agent kept running").

### H-4 Updating without draining

- Once every running agent on a node has a host, an update applies at once: the node restarts on
  the new version and connects to its hosts. The servicing policy gets an option for this, **update
  now, agents keep running**, and it's the default.
- The quiet gate and drain stay for the cases that still need them: an agent without a host (one
  started before this release, or a host too old for the new node), and runtime upgrades
  (a new `claude` binary only reaches an agent when it restarts).
- The mesh's update fleet stops waiting on busy agents for the same reason.

### H-5 When the host itself changes

- A host keeps its version for the life of its agent. The node speaks the current host protocol
  and the one before it, so a host from the previous release keeps working after an update.
- A release that has to change the host in a way the node can't support says so. The console then
  marks those agents **restart to update** (the way it marks newer plugin versions now), and the
  operator decides when.
- The host protocol is versioned from the start, and the host stays small on purpose: holding pipes,
  the journal, open requests, the socket, and the exit code. Everything else belongs in the node.

## 5. What the operator gets

- Updates whenever they come out, on every node, without stopping a workflow.
- Agents that survive a node crash, which today stops every agent on the node.
- This session survives restarts of its own node, so the relaunch script and "don't restart your
  own node" stop being rules.

**The one restart left:** agents running on v0.58.0 or earlier have no host. A node can't move an
agent into a host without restarting it, so each node needs one more restart (or a drain) to get
this release. After that, updates don't stop agents.

## 6. What to prove first

Before the full build, a spike on a rig answers the questions the design depends on:

1. **Waiting:** a Claude agent waits as long as it needs for an `mcp_message` answer and a
   `can_use_tool` answer (test with a 10-minute wait), and the turn goes on after the answer.
2. **MCP reconnect:** `mcp_reconnect` on Aspen's in-process `aspen` server makes Claude list the
   tools again.
3. **Windows:** a host started by a node that the Task Scheduler runs survives the node's exit and
   "End task", and the update rename works with a host running from its own copy (on `anindor`).
4. **Cost:** a host's memory use (target: under 5 MB), with 30 agents on one node.

## 7. Order

| Tranche | Contents |
|---|---|
| 1 | The spike (section 6). H-1, the host: socket, secret, journal, open requests, exit code, its own binary copy; spawn through it for Claude. H-2 for Claude: connect at start, replay, MCP reconnect. Rig tests: kill the node in the middle of a turn, with a prompt open, and in the middle of an `aspen` tool call. |
| 2 | Codex through the host, and the `aspen mcp` bridge's retry. H-3: `aspen down`, status, console lines. |
| 3 | H-4 and H-5: updating without draining, host versions, **restart to update**. Verified on Linux, macOS (the Mac node) and Windows (`anindor`). |

The release that carries tranche 1 is the last one that has to stop agents to install.

## 8. As built (v0.59.0)

- **Both runtimes, one release.** Claude and Codex both run under a host; all three tranches
  shipped together.
- **What the spike found:**
  1. Waiting works. On a rig, a Claude agent called `bus_status` while the node was down; the call
     waited in the host, and the restarted node answered it 22 seconds later. A permission prompt
     open across a restart came back with the same request id and was answered there. A Codex
     agent's tool call waited in the bridge, which now retries for up to 50 minutes (Codex's own
     per-tool limit is raised to an hour for the `aspen` server).
  2. Claude refuses `mcp_reconnect` for an in-process server ("SDK servers should be handled in
     print.ts"). Turning the server off and on runs `initialize` and `tools/list` again, so a node
     of a newer version does that, once the agent is between turns.
  3. Windows: CI runs the host tests on Windows. Whether a host outlives a Task Scheduler stop is
     still to check on a Windows node.
  4. A host uses 2 threads and about 2.5 MB of its own memory (debug build).
- **Found on the way:**
  - The CLI resets `SIGPIPE` to its default so `aspen status | head` exits quietly. In a host, that
    would kill the host (and its agent) on the first write to a closed pipe or socket, so `aspen
    host` ignores `SIGPIPE` and runs on a single-thread runtime.
  - Agents inherited `ASPEN_SUPERVISOR` from their node, so an `aspen up -d` run by an agent thought
    systemd or launchd ran it. Agents no longer get it.
- **What the operator sees:** `aspen down` says which agents keep running; `aspen status` lists
  agents that run without a node and marks hosted ones; the agent row has `hosted`; History shows
  *kept running while the node restarted* and *exited while the node was stopped*. A host the
  node can't reach (alive, but a protocol it doesn't speak) is left running and raises a notice
  instead of a second process on the same transcript. The Mesh page doesn't show hosts yet.
- **Updating:** the quiet gate skips hosted agents, so a node whose agents are all hosted updates as
  soon as the release has soaked. There is no separate policy option.
