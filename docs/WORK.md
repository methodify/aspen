# Work across projects

The **Work** page shows the work of every project you can read in one place. To open it, press `W`
or select **Work** in the rail; on a phone, it's under **More**. A project's own **Work** tab stays
where you manage that project's list.

## Open: whose turn it is

A status says what someone recorded. It doesn't say who has to act: a `blocked` item can be waiting
for you, for another item, or for nothing any more. So the page groups open items by whose turn it
is, and says why under each title.

| Group | Holds |
|---|---|
| **For you** | Items assigned to you, also the ones an agent handed to you and left blocked, and requests from other projects that you can answer |
| **Nobody on it** | Items that stay where they are until something changes |
| **Under way** | Items that a running agent has in progress |
| **Up next** | Items that an agent takes by itself |
| **Waiting** | Items that wait on another item, a date, a person, more detail (an outline), or something the agent wrote down |

An item is under **Nobody on it** when one of these is true:

- Its agent is stopped, or no linked node has it.
- Its agent has it in progress and has been idle for 5 minutes, with nothing running in the
  background.
- It's assigned to an agent that doesn't take work by itself, or to nobody on a project where no
  running agent does.
- It's marked blocked, but the items it waited on are done.
- It was put off until a day that has passed.

Where one step gets the item going, the row has a button for it: start the agent, open it, or set
the item to open.

**When a blocked item's last note names the operator,** the page marks it **the note names you** and
puts it first under **Waiting**. Agents often write what they need there and keep the item as theirs.
The page looks for the word, so read the note before you act on it. Only the mesh's owner sees the mark.

Within a group, the order is priority, then how many open items wait on it, then age. An item with
parts waits until its parts are done, and shows how many are.

You can also group by project or by who has the item. By project, each item sits under what it's
part of. In the other groups, a line under the title says what it's part of. Select an item to read
it and change it, as on the project's tab.

## Finished

**Finished** lists what was closed, by day, with the reason. The number on the tab counts what was
finished since you last read it, and a line in the list marks where that begins. It's kept in this
browser.

## A project's own Work tab

The tab has three views:

- **Tree**: each item under what it's part of, with how many of its parts are done. To fold or unfold
  an item, select its triangle. A list of more than 40 items opens folded. When you filter, the tree
  unfolds what it found and shows in gray what that is part of. Items that aren't part of anything
  come last. The tab opens on this view when any item has a parent, until you choose another.
- **List**: every item on its own, the most urgent first.
- **Timeline**: real time, from when an item was taken to when it was closed.

To find items by title, id, agent, or label, use the filter. A row also says how many open items wait
on the item, how long it has been in progress, and until when it's put off.

## What an item holds

Select an item to see:

- **Part of**: the larger items it belongs to. To go to one, select it.
- When it was taken and on which node, or how long it took, and its labels. To see the items with a
  label, select the label.
- Its text, then its notes, the newest first.
- **Parts**, **Waits on**, **Holds up**, **Came out of** (the item someone was on when they found
  this one), and **Led to**.
- **Choices that rely on it**: what agents decided for now that this item builds on. These show on
  the project's tab.

To change what it's part of, what it waits on, its labels, or when it comes back, select **edit**. To
put a new item under this one, select **add a part**. An item can't be part of itself or of one of
its own parts.

## The projects

Beside the list, each project shows what is open by whose turn it is, and how much was finished on
each of the last 14 days. To see one project's items only, select it. To see all of them again,
select it once more.

## What it includes

Projects that you can read, that have work items on, and that aren't archived. The page works on
what the node knows: an item that changed on a node that isn't linked shows as it was. Whose turn it
is depends on who looks, so it's worked out for each request and never stored.

The rules are in `aspen_node::work_overview`, and the API is in [API.md](API.md).
