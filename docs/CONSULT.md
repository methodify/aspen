# Consult: ask a side copy of an agent

An agent can ask another of your agents a question without interrupting it:
why something was done, or what it thinks of a draft. The answer comes from a
side copy, which knows what that agent knows. The agent itself never sees the
conversation, and nothing about it changes.

The code is `crates/aspen-node/src/consult.rs`. The reasons are in the aspen
project's `proposals/2026-12-Q-consult.md`.

## Turn it on

To let an agent consult others, open its setup menu (**⋯**) and turn on
**consult**. It's off at first, because each question uses your plan.

Then ask the agent to do it: "Ask a side copy of `@main@shippy` why it has a
separate worker."

## How a conversation goes

The agent calls the tool `agent_consult`:

| Field | Meaning |
|---|---|
| `agent` | Who to ask: `@name`, `@name@repo`, or `@name@repo@node`. Not needed with `copy` |
| `question` | The question, at most 32 KB |
| `copy` | The id of an open side copy, to go on with it |
| `close` | Close that copy |
| `large_ok` | Go ahead although the agent holds a lot of context |

- **The agent can be working, idle, or stopped.** Only its node has to be on.
- **Each question is a turn.** The copy stays open between them, until the
  asker closes it or 15 minutes pass without a question.
- **An answer may take 5 minutes.** After that, the copy is closed.
- **A node runs 6 copies at most.**

## What it costs

The first question makes the model read the agent's whole context again. Later
questions to the same copy mostly use the cache. When the agent holds more than
100,000 tokens, the first call asks nothing: it says how many tokens it would
read, and the asker calls again with `large_ok`. Every answer says what it used.

## What a copy can do

- **It reads** files in the agent's repository, and the transcripts of the
  sessions in that repository. When a compaction left only a summary, it can
  search the full conversation for what was said.
- **It can't** run commands, write, use MCP servers, or reach the bus.
- **It can't read** outside those two folders, through a symbolic link or
  otherwise, or files that usually hold secrets, such as `.env`, `*.pem`,
  `*.key`, and `.npmrc`. The list is `SECRET` in the code.
- **It isn't saved.** The question and answer are in the asker's transcript,
  and an event in the history of the agent that was asked.

A copy can still repeat anything its agent has seen, including a secret that a
command once printed. So a node answers only for its own owner: another
person's agent is refused (`authz.rs`).

## Not yet

- Codex and agy agents can't be asked. They can ask.
- Another person's agent, with that person's permission and a budget.

## Verified (rig, 2026-12-23)

Two nodes, Claude 2.1.356. An agent on one asked a stopped agent on the other:
three turns with one copy, and a fourth to close it. The agent had been
compacted with an instruction to drop one decision, and the copy found that
decision, word for word, in the transcript. It couldn't read `.env` or write a
file. The transcript's hash was the same before and after. A real agent then
held such a conversation by itself, and challenged an answer.

Not run: Windows, macOS, and an agent with a context over 100,000 tokens.
