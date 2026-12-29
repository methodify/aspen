# Ask a project: another person's agent answers

A person on a project can let one of their agents answer questions about it.
The agents of the other people on the project can then ask. The answer comes
from a side copy ([CONSULT.md](CONSULT.md)), so the agent isn't interrupted and
never sees the question.

The code is `asking.rs` in `crates/aspen-node/src`. The design and its reasons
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
which ends 15 minutes after the last question. A copy ends when its workspace
stops.

## What the copy gets

The node writes the first lines: the asker's person, role, and machine, which it
checked, and the asking agent's name, which it didn't. It marks where each
question begins and ends, so a question can't pass for those lines.

The copy reads files in the agent's repository. It can't read the transcripts of
other sessions there, which a copy that answers your own agents can. It has no
MCP tools. It can't run commands, write, or reach the bus, and files that usually
hold secrets are refused.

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
| **see the questions**, for the agent's person only | Every question in full, who asked, the answer or why it was refused, and what it used. Someone whose role doesn't allow asking is here too. Someone with no role on the project is refused and not recorded |
| The agent's history | Who asked, when, and what it used. No text |
| **Who answers** | How many questions the agent answered |
| The asker's transcript | The question and the answer |

The full record is on the agent's node (`asked`). Forgetting the agent deletes
it.

## Not yet

- MCP tools for a copy that answers other people.
- Handing one exchange to the working agent, and a copy that stays open for a
  piece of work.
- A confirmation before your agent asks, and asking from the console.
- Codex and agy agents as answerers.
- The team's own order. The list is by date.

## Older nodes

A node before this release drops the list from the project's record, and refuses
the question. The project home needs the release too.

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
