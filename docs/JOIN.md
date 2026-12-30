# Join your projects to an organization

You have projects on a mesh of your own, and your organization uses Aspen too. A join copies a project
or a library to the organization, and its agents go on there. The original stays in your own mesh,
archived. You can undo a join.

The design and its reasons are in aspen-grove, `docs/JOIN.md`. This page covers how to use it, and
how Core does it.

Code: `aspen-node/src/join.rs` (what is copied, and what is late), `joining.rs` (each machine's part),
`joinrun.rs` (the run), `grove.rs` (the controller's calls), and `ui/src/pages/Join.tsx`.

## 1. Join

Before you start, sign in to the organization on every machine of your own mesh, and update them. A
machine that is off now can come back later. If you no longer have a machine, say so on the page.

1. On **Projects** or **Library**, select **Join an organization**. A project's own menu has it too.
2. Select the projects and libraries, or select all of them, and then select **Check**.
3. Read what comes along: the work items, files, decisions, and memory of each project, which agents
   move, who can see the copy, and any line that looks like a password or a key.
4. Select **Join**. Then select **Approve it**, and approve the join on the organization's own page.
   Compare the fingerprint there with the one that the console shows.

Your node makes a backup of your mesh first, when it has a place for backups. If the backup lacks
something, you decide whether to go on. The projects then join one at a time, libraries first. You can
close the console: the node does the work, and goes on after a restart.

When a project can't join, the run stops there. Try it again, skip it, or stop. What joined stays
joined.

## 2. What comes along

| Comes along | Stays where it is |
|---|---|
| The Brief, goal, decisions, memory, and settings | Conversations |
| Work items, under new ids | Repositories |
| Files, as they are now | The earlier contents of files |
| A library's drafts, notes, and published versions | The people of your own mesh |
| The patterns that a project uses | Requests to and from other projects |

An item shows "was w-1234", and search finds it by that id too.

## 3. After the join

Each machine moves its own agents, within half a minute of when it hears of the join. An agent keeps
its conversation, its folder, and its name, and gets a notice with the new ids of its work items.

**Changes that come late.** A machine that was off can hold changes that the copy lacks. When it's
back, its changes go to the copy, once. If the same thing changed in the copy since, the copy keeps
its own, and the project shows a line where you choose. The machine writes nothing until it holds the
same as the organization's project home, so while the home is off, late changes wait.

**Undo.** On the original, select **Undo the join**. The original comes back from the archive with its
agents, and the organization archives the copy. What was made in the copy stays there. Before you
confirm, the console says how much that is.

## 4. How Core does it

**The entry.** The original's record has a set `joins` with one entry, `out`: `joining`, `joined`, or
`undone`, with the organization, the new id, the person, the node, and the time. It syncs like the
other sets. A machine acts on it only when all of this holds: the entry's writer is the person who
owns the mesh, this machine is in the organization, and the organization's signed role list says that
this person may administer the new project. A machine takes the entry only from the owner's machines,
and never for a project of an organization (`federation::gate_joins`).

**The hold.** With an entry that isn't `undone`, `join::writable` refuses changes to the original:
its record, files, work items, and patterns. What other machines sync is still merged.

**The baseline.** `.aspen/join.json`, a file of the original, keeps what the copy was made from: a
stamp or a revision for each part. Something is late when it differs from that. A late change that
was carried over, or chosen, is a mark in the copy's own `joins` set, so that no machine does it again.
Before a machine writes a late change, it asks the copy's home whether both hold the same
(`joinrun::current`). Against an old copy, a change would look like one that nobody else touched. This shows that both hold
the same, and not that the home has everything: a change on a teammate's machine that is off arrives
later, and the later of two changes to one thing then stands. In an organization with no project home,
the machine that ran the join is asked, and that machine itself asks nobody. When late changes wait for
more than 10 minutes, the project's page says why, on the machine that holds them.

**What becomes visible.** `joins.json` in the node's data folder names each repository that a join
makes visible to the organization, before it becomes visible. An undo hides those again. One that
another joined project uses stays, and is that project's to hide.

**The ids.** A copied item's id is `w-` and 12 characters calculated from the new project and the old
id. Every machine arrives at the same one.

**The home.** The run waits until the organization's project home holds the copy: the same digests, and
the content of each file. A home keeps the files of every project that it holds.

**An archived project.** When the organization archives a project, its role list says so and gives
everyone the role that reads. Such a project has no team, and no machine writes to it. The copy of an
undone join is one.

**The run.** `join-run.json` in the node's data folder. Each project goes through `hold`, `make`,
`known`, `copy`, `list` (a library), `home`, and `record`. Each step can be done again. When the run
is over, the node withdraws the permit, so joining again after an undo needs a new approval.

## 5. The API

For the node's owner only.

| Call | What it does |
|---|---|
| `GET /api/joins` | the organizations, your own mesh and its fingerprint, what can join, what joined, and the run |
| `POST /api/joins/check` `{org, projects, gone?}` | what comes along, and what is in the way |
| `POST /api/joins`, the same body | asks for the permit; the answer has the address to approve it at |
| `POST /api/joins/act` `{what}` | `again`, `skip`, `stop`, or `accept` (a backup that lacks something) |
| `GET /api/boards/{id}/join` | for the original, what changed in the copy since; for the copy, what is left to choose |
| `POST /api/boards/{id}/join` `{key, take}` | takes the original's late change, or keeps the copy's |
| `DELETE /api/boards/{id}/join` | undoes the join of the original `id` |

A node that knows joins lists the group `join`, and answers `join_has`: whether it holds a project, and
the same as the one who asks.
