# Project goals

A goal says what must be true when a project's work is done. One member leads. Aspen works out whose
move it is, so that long work goes on by itself, and nobody uses turns while they wait.

A goal works through the project's work items, so work must be on for the project.

## Set a goal

1. Open the project's **Brief**, and select **set a goal**.
2. Say what must be true when it's done.
3. Under **How we'll know**, write one line for each thing that can be shown: a test that passes, or
   a page that works.
4. Choose who leads.
5. Choose what the team does when a question comes up, and what always comes to you.

Every member hears of the goal in a message, and again in their instructions when they start.

| When a question comes up | What the team is told |
|---|---|
| **Ask me first** | Set the item to blocked, say what's needed, and go on with other work |
| **Decide what can be undone, and note it for me** (the default) | Make the choice, record it, and go on; ask about what can't be undone |
| **Decide everything except what's on my list** | Make every choice, record it, and go on, except for what **Always ask me about** names |

**Always ask me about** is something agents are told. It doesn't stop a tool from running; an
agent's permission mode does that.

## What the lead does

The lead plans the next work before the others run out, checks each stage when its items are done,
and helps whoever is stuck. All of it goes in the work items, so another member can take over. To
change the lead, edit the goal.

A **stage** is an item with parts that isn't itself a part of another item. The card shows how many
of its parts are done. Work that comes later can be an outline (BOARDS.md) until someone details it.

## When the lead is woken

You don't have to keep the lead going, and the lead doesn't have to watch the others. Aspen writes to
the lead when one of these is true, with every reason in one message:

- **A member is about to run out of work**: they can reach fewer than two more items without help.
- **A stage is finished**, and nobody takes the check of the whole by themselves.
- **Something is stuck**: a member stopped with an item in progress, or an item is blocked on
  something that isn't yours. If the project asks stopped members to go on, that comes first.
- **No work is left to take**, or only outlines.
- **You answered** something that the lead was waiting for.

While other members work and none of these is true, and while everything left waits for you, the lead
gets nothing.

Each wake is a turn that reads the lead's context, so there are limits:

- At least 10 minutes between two wakes, and at most as many a day as the project's settings say.
- After three wakes in a row with no change to the project's work, or three about the same thing,
  Aspen stops and tells you. It goes on when the work changes or you write to the lead.

To see each wake, why it was sent, and what came of it, open **Aspen woke the lead** on the card.

## Decided for you

When a member decides something without you, it's recorded with what else was possible, why, how hard
it is to undo, and which items rely on it. It holds for the team from then on. On the card:

- **keep** makes it one of the project's decisions.
- **change** asks what you want instead. That becomes the decision, and the lead gets an item to
  change what relied on the old one.

## Whose move it is

The card on the Brief shows one of these. Aspen works it out from the work items and the team, and
never asks a model.

| The card says | It means |
|---|---|
| **Under way** | A member is in a turn, has something running in the background, or takes the next item by itself |
| **Needs @lead** | An item stays where it is until something changes, only outlines are left, or no work is left |
| **Waiting for you** | Everything left waits for something only you can do; what holds up the most comes first |
| **Waiting** | Everything left waits for a date |
| **A stage is finished** | You chose to look at each stage first. To let the next one start, select **go on** |
| **@lead says it's met** | The lead says so, with what shows each line |
| **Paused** | You paused the goal |

What the lead can do comes before what waits for you: an open question never holds up the rest. The
card lists what needs you, with how many items each thing holds up. When everything left waits for
you, you get one notice, and another when something new joins the list.

## Pause it, or close it

- **pause**: members finish what they have in progress, and take nothing new by themselves. To go
  on, select **resume**.
- When the lead says that the goal is met, check what shows each line. Then select **close the goal**,
  or **not yet** and say what's missing. If the project lets its lead close the goal, it closes at once
  and you get a notice.
- **close**: say whether the goal is met or ends without being met. The work items stay either way.

## Settings

In **Settings → Projects**, for each project:

- **Who may close the goal**: only the project's operators (the default), or its lead too.
- **Wake the goal's lead at most**: 24 times a day, unless you choose another number.

## For developers

- The project record's `goal` is one field, replaced whole and merged by its stamp, like the
  charter. Changing it takes the capability `project.admin`.
- `project_goal.rs` holds the rules (`whose_move`). `GET /api/boards/{id}/goal` answers with the
  goal, the move, and the stages (API.md).
- `steer.rs` wakes the lead, from the lead's node only. It keeps what it knows in `goals.json` in the
  data folder. `decide` holds the rules, and the test `replay` runs a project's history through them.
- Agents have two tools: `goal_decide` for a choice made without the operator, and `goal_met` for the
  lead.
- A choice is a project decision with `for_now`. `POST /api/boards/{id}/decisions/{did}` answers it
  with `{keep: true}` or `{instead}`.
- The measurements start with `goal.` (MEASUREMENTS.md).
