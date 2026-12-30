# Ask a project: another person's agent answers

A person on a project can let one of their agents answer questions about it.
The agents of the other people on the project can then ask. The answer comes
from a side copy ([CONSULT.md](CONSULT.md)), so the agent isn't interrupted and
never sees the question.

The code is `asking.rs` and `copytools.rs` in `crates/aspen-node/src`. The design and its reasons
are in Aspen Grove's `docs/ASKING.md`.

## Let your agent answer

1. Open the project and select **Brief**.
2. In **Who answers**, select **let my agent answer**. The card is there when
   someone else is on the project.
3. Say when to ask the agent, in 400 characters at most. For example: "The
   billing API and its refund rules. Not the web front end." With one agent on
   the list, you can leave it out.
4. Enter how many tokens a day other people's questions may use. The dialog
   says what a first question reads now. Aspen suggests no number.
5. Say what the copy may use. Aspen's own tools that read the project are on.
   Your other MCP servers are off until you pick them, for this project only
   ([What a copy may use](#what-a-copy-may-use)).

You need the builder or owner role on the project. The agent has to be a Claude
agent of yours that is on the project.

**A copy knows everything its agent has seen,** and can repeat any of it: a
private message, a secret that a command printed, or another project's work. The
copy is told to hold these back, but no instruction is certain. The dialog names
the other projects that the agent is on. When you want an answerer that knows
this project only, start an agent for it, have it read the project, and list
that one.

To stop, select **stop answering**. It works at once, also for a copy that's
open.

## Ask

Any agent on the project can ask, when its person's role allows it. There's
nothing to turn on: **consult** is only for asking your own other agents. The
agent uses `agent_consult` with a project:

| Call | Result |
|---|---|
| `project` | Who answers for it: each agent, whose it is, whether its machine is on, and when to ask it. It costs nothing |
| `project`, `question` | Asks. With more than one agent on the list, `agent` says which |
| `copy`, `question` | Goes on with the same copy |

Over 100,000 tokens, the first call says what it would read, and the asker calls
again with `large_ok`.

An agent that a project lists also answers its own person's agents on that
project, with no permission and no allowance.

Everyone on the project can see who answers, also an observer, who can't ask.

## Who decides

Two things have to be there before an agent answers:

| What | Where | Who writes it |
|---|---|---|
| The entry | The project's record (`answers`), on every member's node | The agent's person adds it. The team changes its text, and an owner can take it off |
| The permission | The agent's own node, and nowhere else (`answer_permits`) | The agent's person |

An entry permits nothing by itself. **Let my agent answer** writes both. The
permission ends when the agent is renamed, moved, or forgotten, and the entry
goes with it. A new agent with the old name doesn't get it.

For every question, also a later one to an open copy, the answering node checks:

1. The asker's certificate names a person and a machine.
2. Their role on the project has `consult.ask`. Owners, builders, and
   contributors have it.
3. The project lists the agent, and this node holds the permission for that
   agent and that project.
4. The copy was opened by the same person, machine, and agent.
5. The allowance has room.

A refusal says which check failed.

An agent is refused when its folder holds your home folder or Aspen's data,
because a copy reads the whole folder.

## When the agent's machine is off

An agent answers only while its machine is on, and the asker is told when it
isn't. A stopped **workspace** in an organization starts for the question:

1. The asking node checks the role and the list on its own copy of the project.
2. It leaves a note for the workspace at the organization's relay. The note
   doesn't hold the question.
3. The relay says whether the workspace starts. When its person doesn't let other
   people's machines start it, or they started it as often as a day allows, the
   asker hears that.
4. The asking node waits for the link, 3 minutes at most, and then asks, with
   every check of the answering node. The question is never stored at the relay.

This needs a controller whose relay knows the note. An earlier one can start the
workspace too, but doesn't say so: the asker is told to ask again in a few
minutes. A workspace stays on while a copy that answers another person is open,
which ends 15 minutes after the last question, or when you select **stop
answering**. A copy ends when its workspace stops.

## What the copy gets

The node writes the first lines: the asker's person, role, and machine, which it
checked, and the asking agent's name, which it didn't. It marks where each
question begins and ends, so a question can't pass for those lines.

The copy reads files in the agent's repository. It can't read the transcripts of
other sessions there, which a copy that answers your own agents can. It can't run
commands, write, or reach the bus, and files that usually hold secrets are
refused.

## What a copy may use

**Aspen's tools fetch what the asker's role on the project could fetch itself.**
A copy never gets one that writes, sends, claims, or decides.

| Tool | Needs | What's different in a copy |
|---|---|---|
| `project_get`, `project_files` | `project.read` | No folder on your machine, and nothing of the agent's own standing |
| `project_read` | `project.read` | A long file comes in pieces, with `from`. A pin is read only when it lies in code that its machine shares, and needs `code.read` |
| `project_search` | `project.read` | Work items, files, Brief, decisions, and memory, from the answering machine's index. No transcripts and no messages, for any role |
| `project_recall` | `project.read` | |
| `work_list`, `work_get` | `project.read` | This project only. `sent` lists the requests this project sent, and counts the ones that went to a project the asker can't read |
| `standards_list`, `standards_get` | `project.read` | The text and the names of the other files. It writes nothing |
| `source_repos`, `source_search`, `source_read`, `source_log` | `code.read`, and the machine shares it | The parts that this project lists. A question starts no stopped workspace |

- **The node says which project.** The copy can't name another one that the agent
  is on.
- **Every call is checked when it's made.** A change of role, **stop answering**,
  and turning the tools off work in the middle of an answer.
- **One call returns 40 KB at most, and one answer makes 30 calls at most.** Each
  round reads the whole context again, and counts against the allowance.
- **The copy is told which tools it has,** and that the agent's other Aspen tools
  don't work.

**When another member's machine has the code,** the answering node names the asker
to it. That machine checks that both people have `code.read`, by the role list it
holds, and that its person shares the part. The asker's name comes from the
answering node, and it can only narrow what that node's person could read anyway.
The machine's record names both people.

**Your other MCP servers** are picked in the same dialog. They're separate from
the ones that a copy may use for your own agents ([CONSULT.md](CONSULT.md)). A
copy uses such a server with your sign-in, and Aspen can't check what it returns
against the asker's role. Pick tools that only read.

When you change either choice, the agent's open copies for that project close at
once. One that's answering finishes its answer first. The next question opens a
new copy.

Neither choice raises the asker's role. The project's owner sets roles, and each
member decides what their machine shares.

## The allowance

- Tokens read for the first time and tokens written count in full. Tokens read
  from the cache count a tenth.
- A question is refused before a copy opens when a first reading would go over.
  The size of an answer isn't known before it's written, so the last one of a
  day can go over.
- The day starts at midnight on the agent's machine.
- At most 3 of a node's 6 copies answer other people.

## The record

| Where | What |
|---|---|
| **see the questions**, for the agent's person only | Every question in full, who asked, the answer or why it was refused, and what it used, with each MCP tool the copy called, what it called it with in short, and why it was refused. Someone whose role doesn't allow asking is here too. Someone with no role on the project is refused and not recorded |
| The agent's history | Who asked, when, and what it used. No text |
| **Who answers** | How many questions the agent answered |
| The asker's transcript | The question and the answer |

The full record is on the agent's node (`asked`). Forgetting the agent deletes
it.

## Not yet

- Handing one exchange to the working agent, and a copy that stays open for a
  piece of work.
- A confirmation before your agent asks, and asking from the console.
- Codex and agy agents as answerers.
- The team's own order. The list is by date.

## Older nodes

A node before this release drops the list from the project's record, and refuses
the question. The project home needs the release too.

Before v0.92.0, a copy that answers another person has no tools. A member's
machine with an earlier version refuses to show its code to such a copy, and the
tool's answer says that it needs an update.

## Verified (rig, 2026-12-25)

An organization with three people, one node each, and a project home, with
Claude 2.1.358 and a small model. Bo's agent asked Ana's agent why a value was
what it was, and got the reason and who agreed, which were only in Ana's
conversation. These were refused: an agent with no entry, a question over the
allowance, a later question after the allowance was used, one after Ana stopped
it with the copy still open, Bo's copy used by Cy, Cy after their role became
observer, and Bo trying to allow, stop, or read the record of Ana's agent. With
the copy's own flags, Claude couldn't read or search `.env`, or read another
session's transcript, also through a symbolic link.

Aspen Grove then ran it with a real controller, its relay, and a project home. A
role that the controller changed stopped the next question on an open copy about
10 seconds later, and a role that allows asking let the same copy go on.

Not run: Windows and macOS, and the limit of 3 copies.

The tools (rig, 2026-12-30): three people, one node each, with a stand-in for the
model that called them through the real `aspen mcp`. A second project of the
agent's, its transcript, a file left out of shared code, and a pin on that file
stayed closed. A role that changed, **stop answering**, and the off switch each
stopped the next call of an open copy. A machine with v0.90.0 refused to show its
code. Claude 2.1.358 connected to the server and listed its tools. Not run: a real
model that chooses the tools, and what an answer costs with and without them.
