# Consult: ask a side copy of an agent

An agent can ask another of your agents a question without interrupting it:
why something was done, or what it thinks of a draft. The answer comes from a
side copy, which knows what that agent knows. The agent itself never sees the
conversation, and nothing about it changes.

`sidecopy.rs` in `crates/aspen-node/src` runs a side copy, for any feature.
`consult.rs` is the first to use it. The reasons are in the aspen project's
`proposals/2026-12-Q-consult.md`.

## Turn it on

To let an agent consult others, open its setup menu (**⋯**) and turn on
**consult**. It's off at first, because each question uses your plan. A question
to a project ([ASKING.md](ASKING.md)) doesn't need it.

Then ask the agent to do it: "Ask a side copy of `@main@shippy` why it has a
separate worker."

## How a conversation goes

The agent calls the tool `agent_consult`:

| Field | Meaning |
|---|---|
| `project` | Ask another person's agent, through a project ([ASKING.md](ASKING.md)) |
| `agent` | Who to ask: `@name`, `@name@repo`, or `@name@repo@node`. Not needed with `copy` |
| `question` | The question, at most 32 KB |
| `files` | Text files in the asker's own folder, such as a draft. The copy gets each one in full: 40 files and 256 KB at most |
| `copy` | The id of an open side copy, to go on with it |
| `close` | Close that copy |
| `large_ok` | Go ahead although the agent holds a lot of context. The question is kept, so the asker leaves it out |

- **The agent can be working, idle, or stopped.** Only its node has to be on.
- **Each question is a turn.** The copy stays open between them, until the
  asker closes it or 15 minutes pass without a question.
- **A file that usually holds secrets isn't sent,** and neither is one outside the asker's folder.
- **A node before v0.82.0** takes 32 KB in all, with the files.
- **An answer may take 10 minutes.** After that, the copy is closed.
- **A node runs 6 copies at most.**

## What it costs

The first question makes the model read the agent's whole context again. Later
questions to the same copy mostly use the cache. When the agent holds more than
100,000 tokens, the first call asks nothing: it says how many tokens it would
read, and keeps the question. The asker calls again with only the agent and `large_ok`. Every answer says what it used: the
model, the tokens, and the cost by the runtime's own count.

**Each round of look-ups reads the whole context again,** from the cache. In one
answer from an agent with 675,000 tokens, 15 rounds cost about as much as the
first reading. So the copy is told to answer from memory, to look things up only
when it has to and all at once, and to leave checking the code to the asker.

**A copy runs on the model of the agent's last answer,** and not on the asker's.

Usage counts a side copy on the agent that was asked, because its context is what
costs. The Usage page says how many questions there were ([USAGE.md](USAGE.md)).

## What a copy can do

- **It reads** files in the agent's repository, and the transcripts of the
  sessions in that repository. When a compaction left only a summary, it can
  search the full conversation for what was said.
- **It can't** run commands, write, or reach the bus. The runtime refuses those
  tools, and the copy isn't shown them.
- **It can use Aspen's tools that read the agent's projects:** the ones in
  [ASKING.md](ASKING.md), as the agent has them. Search leaves out transcripts
  and messages, `standards_get` writes nothing, and reading code starts no
  stopped workspace.
- **It can use other MCP tools only when you pick them.** To pick them, open the
  asked agent's **mcp** menu while it runs, and choose what its side copies may
  use: some of a server's tools, or all of them. This helps when an agent's
  work isn't in files, for example when it edits code through an MCP server.
  Pick tools that only read, because nobody is asked before a copy uses one.
- **It can't read** outside those two folders, through a symbolic link or
  otherwise, or files that usually hold secrets, such as `.env`, `*.pem`,
  `*.key`, and `.npmrc`. The list is `SECRET` in the code.
- **It isn't saved.** The question and answer are in the asker's transcript,
  and an event in the history of the agent that was asked.

A copy can still repeat anything its agent has seen, including a secret that a
command once printed. So a node answers its own owner, and another person only
through a project that the agent's person let it answer for
([ASKING.md](ASKING.md)).

Not every server is offered. A plugin's servers and claude.ai connectors can't
be used, because their settings aren't in the agent's own files. Neither can a
server named `ide`, a name that Claude keeps for an editor, or `aspen`. When a server you
picked is no longer set up, the consult is refused and says so.

The copy gets the settings of the servers you picked, and no others, in a file
under `<data>/side/` that only your account can read. They can hold
credentials, so the file goes away with the copy.

## For another feature

`sidecopy::source` looks an agent up and says how much context it holds.
`sidecopy::open` takes a `Spec`: the feature's `purpose`, who may go on with the
copy, the MCP tools it may use, and Aspen's own server for it
(`copytools::server`), if any. Then call `ask` and `close`. The feature
decides who may open a copy, what it's told, and what's kept of the answers.
All features share the limit of 6 copies on a node.

## Not yet

- Codex and agy agents can't be asked. They can ask.

## Verified (rig, 2026-12-23)

Two nodes, Claude 2.1.356. An agent on one asked a stopped agent on the other:
three turns with one copy, and a fourth to close it. The agent had been
compacted with an instruction to drop one decision, and the copy found that
decision, word for word, in the transcript. It couldn't read `.env` or write a
file. The transcript's hash was the same before and after. A real agent then
held such a conversation by itself, and challenged an answer.

With one MCP tool picked, the copy used that tool. A tool of the same server
that wasn't picked was refused when the copy tried it, and never ran.

Not run: Windows, macOS, and an agent with a context over 100,000 tokens.
