# Proposal S: agy (Antigravity CLI) over ACP

**Status:** accepted 2026-12-19. The operator decided the open questions in the console (see
[Decisions](#decisions)). Built in tranches S0 to S6.

**Background.** The deep dive `research/2026-12-19-acp-deep-dive.md` in the aspen project's
files has the full ACP v1 method list, the mapping to Aspen, agy's version history and open bugs,
and what to copy from acpx. This proposal is the build plan; it cites the deep dive as "DD §n".

## The one-paragraph version

agy speaks the Agent Client Protocol (ACP) v1: newline-delimited JSON-RPC over stdio, sessions,
prompts as requests whose response ends the turn, permissions and questions as requests from the
agent. Aspen gets a general ACP adapter, `aspen-acp`, with a strict core that speaks only stable
v1 and decides everything from what the agent advertises, and an agy **flavor** that owns agy's
strings, environment and version. Claude and Codex stay on their own adapters (the operator,
2026-12-19: "they work well, no need to change them"). Aspen keeps its own journal of every ACP
message, so transcripts, rehydration and replication work as they do for the other runtimes, and
it can adopt agy sessions started outside Aspen.

## What agy 1.6.1 advertises

Probed on anindor, 2026-12-19 (`initialize`, protocol version 1):

- `loadSession`; `sessionCapabilities`: `resume`, `close`, `load`, `list`,
  `additionalDirectories`, `fork`.
- `promptCapabilities`: image, audio, embedded context. `mcpCapabilities.http`.
- `_meta.antigravity`: `systemPrompt.append`, `autoReview`, `turnUsage`, `tier`.
- `authMethods`: Google sign-in, Gemini API key, Agent Platform.
- Every capability key is sent twice, camelCase and snake_case. The parser reads camelCase and
  ignores the copies.

## Decisions

| # | Question | Decision |
|---|---|---|
| 1 | Version floor | **1.6.1.** Below it the node doesn't offer agy and says "Run `agy update`". |
| 2 | Profile | **The operator's own agy profile** on each node. No per-agent `GEMINI_HOME`. |
| 3 | Modes | **All four, with an honest hint.** `ask`, `plan`, `edits`, `auto` map to agy modes; the hint says agy enforces them and doesn't block file access outside the repo. |
| 4 | Transcript | **Aspen's journal, plus adoption** of agy sessions started outside Aspen. |
| 5 | Scope | **agy only**, on a general core. Other ACP agents later, as flavors. |
| 6 | Claude over ACP | **No.** Claude and Codex stay direct. |
| 7 | Bus tools | **`aspen mcp` over stdio**, as for Codex. |
| 8 | Eager MCP | **Yes**: `aspen` is named in `eagerMcpServers`, so the model sees the bus tools directly. |
| 9 | Plans | **As a todo card**, drawn like Claude's TodoWrite. |
| 10 | Fork | **Whole-session fork** (`session/fork`). Fork at a message waits for ACP cursors. |
| 11 | Usage limits | **Poll `agy usage --json`** so agy agents pause and continue like the others (slate F). |
| 12 | ACP v2 | **v1 now.** A v2-shaped reply is refused with a message; v2 comes when agy ships it. |
| 13 | Schema crate | **Test-only.** Hand-written types; `agent-client-protocol-schema` as a dev-dependency checks every recorded message. |

## Tranches

### S0. A shared JSON-RPC client

- Factor the line-delimited JSON-RPC client out of `aspen-codex/src/rpc.rs` into `aspen-core`
  (or a small `aspen-rpc` crate): request correlation, requests from the agent, notifications,
  `$/cancel_request` both ways.
- Request ids become strings with a generation prefix (`"g7-42"`), so a node that attaches to a
  running agent never reuses an id the last node still waits on (DD §2.4, gap 3).
- Codex moves onto it. **Check:** the Codex tests and a Codex agent on the rig, start to revive.

### S1. The ACP core

New crate `aspen-acp` (DD §6.1):

- `wire.rs`: serde types for the v1 messages Aspen sends and reads. `session/update` is parsed
  by its `sessionUpdate` tag, with unknown variants kept as raw JSON.
- `caps.rs`: the `initialize` result and session responses become `HarnessCapabilities`.
- `session.rs`: `SessionHandle` for new, resume, load, close and fork; a turn is the pending
  `session/prompt`; cancel answers every open permission with `cancelled` first; config options
  for model, mode and effort.
- `normalize.rs`: ACP messages become `SessionEvent`s. Pure, used live and when rehydrating.
- `journal.rs` and `store.rs`: every message in and out, with turn markers and Aspen's own
  message ids, in segmented NDJSON beside the node's other session data. `SessionStore` reads it
  for history, `rehydrate_after`, usage and replication.
- Revive without a host: `session/resume`, else `session/load` with the replay dropped; re-send
  MCP servers, extra folders and the system prompt; re-apply mode and options. With neither
  method, revive is refused with the reason, never an empty session.
- **Tests:** a replay harness with a fake agent that plays recorded traffic (DD §6.4), plus
  acpx-style conformance cases against a scripted mock: handshake, new, single and multi turn,
  cancel in flight and idle, invalid params, unknown session, permission allow and deny, load,
  resume, close.

### S2. The agy flavor

- `Harness::Agy` (`agy` or `antigravity`). Registered when `agy` resolves (`ASPEN_AGY_BIN`
  overrides) and `agy --version` is 1.6.1 or later; the node's runtime list says why otherwise.
- Spawn `agy acp` through `quiet_command`, one per agent (not `--process-per-session`). Clear
  `GEMINI_API_KEY`, `GOOGLE_*`, `AGY_ACP_*` and `BROWSER`; set
  `AGY_CLI_DISABLE_AUTO_UPDATE=true` and the `ASPEN_*` identity variables.
- The charter goes in `_meta.antigravity.systemPrompt.append`. `aspen mcp` is passed as a stdio
  MCP server named `aspen` and listed in `eagerMcpServers`.
- Modes: `ask` → `default`, `edits` → `accept-edits`, `plan` → `plan`, `auto` → `auto`,
  `guarded` → `auto` with `autoReview` shown. The mode hint for agy says: agy enforces this
  mode, and it doesn't block file access outside the repo.
- Permissions: ACP options map to Aspen's decisions; the option's own name is shown, since it
  states the real scope. A request whose tool call id starts with `interaction_` is a
  **question**, never answered by policy. Form elicitation is a question too. The gate card says
  a deny can't carry a reason.
- Steering: a second `session/prompt` while one runs (agy supports it).
- Fork: `session/fork`, whole session.
- Plans: `plan` updates render as a todo card.
- Tool kinds: agy's MCP and subagent tool titles map to Aspen's `Mcp` and `Agent` kinds, and the
  `aspen` server's own tools are recognized for the by-name auto-allow in all their title forms.
- Sign-in: a "sign in required" error becomes a notice telling the operator to run `agy` once on
  that node and sign in. Remote sign-in is a later proposal.
- Hidden: `/compact` (agy issue #2369).
- **Fixtures:** recorded on anindor with agy 1.6.1, scrubbed of tokens, paths and account
  fields: handshake, new, turns, tool allow and deny, allow always, both question forms, cancel
  mid-turn and while a permission waits, steer, resume, load, fork, mode, model and effort
  changes, usage, sign-in required.

### S3. Agents that outlive the node

- The agent host learns JSON-RPC withdrawal: `$/cancel_request` from the runtime withdraws that
  request, so a new node doesn't re-ask a prompt agy gave up on (DD §2.4, gap 1).
- The host note keeps the ACP session id, the `initialize` result, the mode and options, the open
  prompt ids and the cwd. `attach` rebuilds the session from it with no handshake, and a response
  to a remembered prompt id ends that turn (gaps 2 and 4).
- Stopping an agy agent ends its whole process tree (agy leaks children, #2661).
- **Check:** drop the node mid-turn in replay and on the rig; revive across `aspen restart` with
  and without the host.

### S4. Adoption

- `session/list` on each node with agy lists agy sessions by folder. The Library shows the ones
  Aspen didn't start, beside the folder's other sessions, marked agy.
- **Pick up** loads one with `session/load`, writes the replay into a new journal, and starts an
  Aspen agent on it. A session open in another agy process gets the existing live-elsewhere
  choice (fork or resume anyway).

### S5. Usage limits

- While agy agents run, the node runs `agy usage --json` every few minutes (and once after a
  turn fails). A window at its limit becomes the same `UsageLimit` event Claude and Codex send,
  so agy agents pause, notify, and continue at the reset as slate F does.

### S6. The console

- **agy** in the runtime pickers wherever Claude and Codex are, with its version; greyed with
  the reason when a node's agy is missing or older than 1.6.1.
- Features agy doesn't have (MCP management, hooks, plugin folders, rewind, fork at a message,
  deny with a reason) are hidden or greyed by capability, as for Codex.
- Templates and the start dialog take agy; the mode hint shows the agy wording.
- `docs/HARNESSES.md` gains an agy section.

## As built (2026-12-19)

- **S0.** The JSON-RPC client is `aspen_core::jsonrpc`; Codex runs on it. Ids stay numeric: a
  client that attaches to a running agent starts its ids at the current time in milliseconds,
  which keeps them clear of the last node's. The agent host treats `$/cancel_request` as a
  withdrawal.
- **S1.** The ACP core is `aspen-acp` (`caps`, `flavor`, `normalize`, `journal`, `store`,
  `session`, `native`, `usage`). The journal is one NDJSON file per session under
  `<data dir>/acp/agy/`. Tests: unit tests over three fixtures recorded with agy 1.6.1; every
  fixture message decodes as v1 with `agent-client-protocol-schema` (a dev-dependency, with only
  `unstable_session_fork`); and a replay test runs `AcpSession` against a mock agent (the test
  binary itself) playing a fixture. The full acpx-style case list is not written; the replay
  harness is where it goes.
- **S2.** agy asks questions by form elicitation (`elicitation/create`) as well as by
  `interaction_` permission requests; both become question cards. In `default` mode agy wrote a
  file without asking and asked before shell commands that change something; it ran read-only
  commands such as `git log` without asking. In `auto` (Guarded) it reran a command with
  `BypassSandbox` after a sandbox error, without asking. ACP doesn't echo a prompt, so the
  session acks it to the node on agy's next message (that clears **sending…**). Tool cards show
  agy's `CommandLine`, `Path` and its own `toolSummary`.
- **S3.** The live-elsewhere check is skipped for agy: the node's own journal writes made it
  refuse revive. Stopping an agent ends the host, agy and the `aspen mcp` child together (seen
  on the rig); no other children were seen.
- **S4.** Built on the repo's session list, not a separate Library entry:
  `SessionStore::enumerate_outside` returns agy's own list (`session/list`, run on its own thread
  and cached for a minute per folder), and only that list calls it, so scans and search never
  start agy. **resume…** starts an agent with the session's id; the start path loads it and
  journals the replay. **move a name here** is hidden for these rows. A preview says to resume
  first, since Aspen holds no copy yet. Picking up a session that another agy process has open
  does not get the live-elsewhere choice.
- **S5.** No timer: the check runs after each turn, with one answer shared by every agy agent
  on the node for two minutes. The group is the one whose model list names the session's model.
  Not seen with a real limit.
- **S6.** One `RuntimeOptions` component for every picker. Other nodes' runtimes aren't known
  to the console, so their choices stay open.
- **Migration** (`aspen migrate` export) refuses agy sessions.

## Not in this proposal

- ACP for Claude or Codex.
- Per-agent agy profiles, and remote sign-in.
- ACP v2, fork at a message, and MCP over ACP.
- Flavors for other ACP agents.
