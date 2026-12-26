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
| **Decide what can be undone, and note it for me** (the default) | Make the choice, and record it on the project as a decision; ask about what can't be undone |
| **Decide everything except what's on my list** | Make every choice and record it, except for what **Always ask me about** names |

**Always ask me about** is something agents are told. It doesn't stop a tool from running; an
agent's permission mode does that.

## What the lead does

The lead plans the next work before the others run out, checks each stage when its items are done,
and helps whoever is stuck. All of it goes in the work items, so another member can take over. To
change the lead, edit the goal.

A **stage** is an item with parts that isn't itself a part of another item. The card shows how many
of its parts are done. Work that comes later can be an outline (BOARDS.md) until someone details it.

## Whose move it is

The card on the Brief shows one of these. Aspen works it out from the work items and the team, and
never asks a model.

| The card says | It means |
|---|---|
| **Under way** | A member is in a turn, has something running in the background, or takes the next item by itself |
| **Needs @lead** | An item stays where it is until something changes, only outlines are left, or no work is left |
| **Waiting for you** | Everything left waits for something only you can do; what holds up the most comes first |
| **Waiting** | Everything left waits for a date |
| **Paused** | You paused the goal |

What the lead can do comes before what waits for you: an open question never holds up the rest.

## Pause it, or close it

- **pause**: members finish what they have in progress, and take nothing new by themselves. To go
  on, select **resume**.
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
- The lead's node watches the goal, so one node counts it. The measurements are `goal.state`,
  `goal.ended`, and `goal.ran` (MEASUREMENTS.md).
