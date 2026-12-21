# Proposal 2026-12-H: the project as the root

Status: design, for the operator's review (ledger item w-a529). Nothing here is built yet.

## The decision

Every agent belongs to exactly one project. The project is where you see an agent, start it,
give it work, and come back to after opening anything of its. The agent's own page stays, but
as a view inside its project, not as a separate place.

The operator decided this on 2026-12-20 for three reasons:

- Navigation is incoherent. You open an agent from its project, open a file or a subagent from
  there, and every way back lands on the agent's solo page, not the project.
- An agent on several projects raises questions with no good answer: which project's work it
  takes, which notes it reads, which watchdog thresholds apply. Slate G had to pick an answer for
  each one (see "The project as the root: evidence" in `PROPOSALS-2026-12-G.md`).
- The project page is now the best place to do work.

The open question was how to get there from today's mesh without forcing anything.

## Where the mesh is today

These counts come from `bryons-mesh` on 2026-12-20, across `anindor-wsl`, `anindor`, and
`macbook`:

| Agents | Count | Detail |
|---|---|---|
| On one project | 21 | Every running agent is in this group. |
| On two projects | 2 | `instruments@next` and `orrery-mobile@next`, both on **orrery** and **impression**, both idle for 32 days. |
| On no project | 10 | None running. `sys@BryonWilliams` was last active 5 days ago; the other nine 58 to 111 days ago. Three share one repo (`contextua-app`). |

So the transition is small in practice: two choices and ten agents that need a home only if
they're ever started again. The design still has to handle the general case, because agents keep
arriving from paths other than the console: `aspen spawn`, a session the operator adopts, a
moved or branched session, a node that joins the mesh with its own agents.

## Principles

1. **Never stop or block a running agent** because of where it belongs. Membership affects the
   console and the node's project features, not whether a session runs.
2. **Ask at the moment it matters,** not all at once. The moment is when you start an agent, or
   when you add it to a second project.
3. **Suggest, don't decide.** Where the console can guess (one repo, one project that already
   holds that repo), the guess is the default, one click away, never applied silently.
4. **No new kind of place.** There's no hidden "Unsorted" project. An agent without a project is
   a temporary state the console shows plainly, and resolves when you next start it.

## The model

- **Member** means the agent's name is in the project's layout or bench, as today. Nothing in the
  board format changes.
- **Adding is moving.** Adding an agent that's already on another project moves it. The console
  confirms: "Move @maker from **cyberdeck** to **impression**? It leaves the cyberdeck desk and
  takes work from impression from now on." The node does the remove and the add as one change.
- **Removing leaves no project.** Removing an agent from its project (not benching it) leaves it
  without one. The console says so and offers to move it instead.
- **Archived projects keep their members.** Starting an agent whose project is archived asks
  whether to restore the project or move the agent.
- **Several projects stays readable.** The node keeps handling an agent on two projects, because
  boards replicate and two nodes can add one agent to two projects at once. When that happens, the
  console shows a **choose a project** mark on the agent (below) instead of silently picking one.

## Navigation

The project becomes the address of its members.

- **New routes.** An agent's page is `/project/<id>/agent/<name>`, with its sub-pages under it:
  `…/files`, `…/changes`, `…/view?path=`, `…/workflow/<run>`, and `…/agent/<sub>` for a subagent.
- **Old routes redirect.** `/session/<name>` and `/view/<name>` redirect to the agent's project
  route when it has a project. Every existing link keeps working: notices, push notifications,
  `web+aspen://` links, and bookmarks. The node can keep writing `/session/<name>` in notice links.
- **The header carries the way back.** Every agent page shows `aspen › @aspen-main`, and sub-pages
  show `aspen › @aspen-main › files`. Each part is a link. The "← @name" links on View, Files,
  Changes, and Workflow become this trail.
- **Coming back keeps your place.** The trail's project link carries `?agent=`, so returning from a
  file or a subagent lands on the desk with that agent in focus. (Before, a remount and a race
  with "focus the first pane" both lost it.)
- **"Open as a page" stays** and becomes `/project/<id>/agent/<name>`: the agent full width, still
  inside its project, with the trail back.
- **Start, move, rename, and branch stay in the project.** After any of these, the console goes to
  the new agent inside its project, not to a solo page.
- **The sidebar follows.** Recent and Pinned rows open the agent in its project and show the
  project's name in the row's meta, where they show the node today.

An agent with no project keeps today's `/session/<name>` page, with a banner (below).

## The transition

Nothing runs at upgrade. The console resolves each case when you reach it.

### An agent on no project

- **Its page** shows a banner above the transcript: "@main isn't on a project. To give it work,
  notes, and a desk, add it to one." The banner offers the suggested project (below), **choose a
  project**, and **new project**. Dismissing the banner hides it for that agent.
- **Resuming it** waits for a project: the banner's **add and resume** does both. A new agent's start
  dialog requires a project, filled with the suggestion; starting without one says to choose.
- **The sidebar** lists these agents in a folded **Not on a project** group under Projects, with a
  count. Folded by default, so ten long-idle agents don't crowd it. (The Mesh page keeps its full
  list; a group there is left for later.)
- **A running agent with no project** is never stopped. It works as it does today, without project
  features, and shows the banner.

The suggestion, in order:

1. The project that already holds another agent in the same repo. `main@next` sits beside
   `instruments@next` on **impression**, so a new agent in `next` defaults to impression.
2. A new project named after the repo, which the dialog creates on start. For `contextua-app`, the
   banner on any of its three agents offers "new project **contextua-app** with all three agents in
   this repo".
3. Nothing, if the repo is the home folder or no repo at all. `sys@BryonWilliams` gets no guess;
   you pick a project or make one.

### An agent on two projects

The agent shows a **choose a project** mark on its rows and its page. Starting it, or opening its
page, asks once: "@instruments is on **orrery** and **impression**. Keep it on one:" with a button
for each project and a line under each giving what it holds there (its last work item, its notes
count). The other project drops it from its layout or bench.

Until you choose, the node behaves as it does today (slate G's rules), so nothing breaks while the
question waits.

### Agents that arrive from outside the console

The start API already takes `project`; a start without one arrives with no project and the rules
above apply. A moved agent keeps its place: the node re-addresses its panes. A copy, and a branch
started as a new agent, join the project of the agent they came from. An adopted session has no
agent it came from, so it arrives with no project.

## What the node gets to simplify

Once the two doubles are resolved, each multi-project path can keep reading several projects but
stops needing a policy:

- Taking work: one project's queue, so no order across projects.
- The per-agent take choice: written to one project, so `"mixed"` goes away.
- The watchdog: one project's thresholds.
- Start instructions: one project's notes, one budget.
- Agent tools: the `project` argument becomes optional everywhere, because the answer is always
  the agent's own project. It stays accepted, for reading other projects you can see.

The node doesn't reject a second membership, because a reject can't hold across replicated boards.
The console works out an agent's projects from the boards, which every node has, and asks.

## Tranches

1. **H1: membership.** Add is move, said on the button ("move here", "moves from cyberdeck");
   **move to another project…** in a pane's menu; a start into a project takes the agent off any
   other; a moved agent keeps its project at its new address; a copy and a branch join the
   source's project.
2. **H2: navigation.** Project-scoped agent routes, redirects from `/session` and `/view`, the
   header trail, `?agent=` kept, and start, move, rename, and branch landing in the project. Also
   fixes `scopeForPath`, which misses `/project/…` today, so the board's hotkeys are off on the
   canonical URL.
3. **H3: the transition.** The no-project banner and suggestion, the required project in the start
   dialog, the **Not on a project** group, and the **choose a project** prompt.
4. **H4: the node.** Drop the multi-project policies listed above once no doubles remain. Keep the
   readers tolerant.

H2 is the largest and the one you'd notice most. H1 and H3 are small. H4 waits until doubles are
gone.

## Open questions for the operator

1. **Should a project with one agent feel like a project?** Most of the 21 sit on projects of one
   to four agents. With the project as the root, a one-agent project's desk is one pane. That works,
   but you might want **open as a page** to be the default view for a project of one.
2. **Is the home-folder agent a project?** `sys@BryonWilliams` works in your home folder, not a
   repo. One option is a project you name (for example, "home"); another is leaving such agents
   without a project. The design allows both.
3. **Do the ten long-idle agents need anything now?** The design leaves them alone until you start
   one. If you'd rather sort them once, the **Not on a project** group can offer a one-time
   **sort these** list with the suggestions filled in.
