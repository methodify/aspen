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

You can also group by project or by who has the item. Select an item to read it and change it, as on
the project's tab.

## Finished

**Finished** lists what was closed, by day, with the reason. The number on the tab counts what was
finished since you last read it, and a line in the list marks where that begins. It's kept in this
browser.

## The projects

Beside the list, each project shows what is open by whose turn it is, and how much was finished on
each of the last 14 days. To see one project's items only, select it. To see all of them again,
select it once more.

## What it includes

Projects that you can read, that have work items on, and that aren't archived. The page works on
what the node knows: an item that changed on a node that isn't linked shows as it was. Whose turn it
is depends on who looks, so it's worked out for each request and never stored.

The rules are in `aspen_node::work_overview`, and the API is in [API.md](API.md).
