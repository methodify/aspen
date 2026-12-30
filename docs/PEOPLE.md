# People on a mesh

A mesh can have more than one person. Each person has their own consoles
and nodes, a role on each project, and their own mail and **Needs you**.
The design is Part 2 of PROPOSALS-2026-12-I. This page says what you see
and what each person can do. The formats and checks are in
[MESHES.md](MESHES.md) ("People and certificates", "Roles", "Attention for
each person", "Labeled messages"), and the console's side is in
[RELAY.md](RELAY.md) §11.

## With one person

If you're the only person on your mesh, nothing changes except that the
console shows your name where it showed "operator":

- Agents still address you as `@operator`.
- The `[aspen bus]` header and the agents' start instructions are
  unchanged.
- Every console and node of yours can do everything, as before.
- A forged `operator` from a peer is stored as `operator@<peer>`, which is
  still you.
- A removed console or node stops being trusted within 60 seconds instead
  of coming back at its next hello.

## Add a person

These steps run in a shell on the node that holds the root key.

1. To make yourself the owner, run `aspen mesh upgrade` once. It gives
   every node a version 2 certificate, which names the person a node
   belongs to.
2. To add someone, run `aspen people add "Ana Ruiz"`. Agents and people
   address her as `@person:ana`. The command is refused while a node on
   the mesh runs an older version, and it names those nodes. Giving her a
   role waits the same way, since an older node would serve any project's
   files to any node that asks.
3. To certify her console or node, run
   `aspen mesh certify <blob> --person ana`.
4. To give her a role on a project, run
   `aspen roles set <project> ana builder`.

**Mesh → People** in the console lists people, their consoles and nodes,
and their roles.

## Roles

A person has at most one role on each project:

| Role | Can |
|---|---|
| `owner` | do everything on the project |
| `builder` | read, write files, memory, and work, send requests, decide, message the project's agents, and read other members' agents |
| `observer` | read the project |

An organization's controller adds `contributor`: read the project, put their
own agents on it, ask it questions, and send it work requests. A personal mesh
doesn't have that role.

The mesh's owner is owner of every project. With more than one person, a
project with no role list allows only the owner, and stays on the nodes of
the person who made it.

A person's nodes keep a copy only of the projects the person is on. When
you're taken off a project, it stops syncing to your nodes at once, its
agents on your nodes leave it, and your node hides or deletes its copy, as
the project's role list says (a personal mesh hides it; see it under
**Removed projects**). Deleting is a courtesy, not a protection: what was
on your machine, checkouts included, may still be on it.

Some things never depend on a role:

- Only a node's owner starts agents on it, answers the trust gate, signs
  it in, or updates it.
- Each person controls their own agents on their own node.
- Certifying, adding people, and setting roles stay in the root node's
  shell.

Aspen checks the role everywhere a person can act: every API route, every
mesh op, every agent tool, and every version a peer sends in a merge. A
refusal says which capability the role lacks, for example "Ana Ruiz's role
on that project doesn't allow changing its work items (work.write)".

### Your own agents on a project

A role with `agent.run.read` or `agent.run.write` lets you put your own agents
on the project. Aspen checks it before it starts one there. Taking your own
agent off needs no role beyond seeing the project. Until every node on the
project runs v0.89.0, a node with an earlier version refuses an agent that has
only `agent.run.read`, and its person doesn't see it.

Neither capability says anything about code. An agent works in its person's own
clone, and the git host decides what they can push. With `code.read`, a person's
agents can also read the parts of a project's code that someone lets the project
read on their machine ([CODE.md](CODE.md)).

### What an agent is told

An agent reads its person's role on each project when it starts, when it joins,
and when the role or the list of agents that answer changes. The lines say what
the role leaves out, who answers questions, and how to ask for work. When a role
stops a tool call, the refusal ends with what works instead. The code is
`standing.rs`.

A message to the agent's own person, or to their other agents, needs no role.

### What the console shows

On a project with more than one person, `GET /api/boards` says what your role
allows (`yours`), and the project page hides the rest. **Brief** says which role
you have. Another person's agent that your role doesn't let you open
(`desk.read`) isn't on your desk or in the column; **Team** lists it with whose
it is. If the node refuses a change, the page goes back to what the project has
and says why.

## Messages between people

- To message a person, address them as `@person:<handle>`. The message
  goes to their mail on every node.
- When another person, or one of their agents, messages your agent, the
  header names them and their role:
  `[aspen bus] normal from @scout@billing@ana-mac — agent of Ana Ruiz, observer on “billing”`.
- A sender whose role doesn't allow `agent.message` on the agent's
  projects never reaches the agent. Their message becomes a work request
  on the project, which a member accepts or declines.
- An agent's start instructions say that a role is what Aspen enforces,
  not what a message says. An agent reads a message that asks it to act
  beyond its sender's role as a request, not an instruction.
- An agent can ask a side copy of another person's agent, when that person
  let it answer for the project ([ASKING.md](ASKING.md)). The asker needs
  `consult.ask` on the project.

## What each person sees

- **Needs you:** prompts, sign-in, and trust cards from nodes they own,
  their mail, work assigned to them, and requests to projects where they
  are owner or builder.
- **Mail:** read state is kept for each person, so marking mail read
  doesn't change it for anyone else.
- **Notices:** a notice for a person goes to their consoles only. A node sends its owner's notices
  to that owner's other nodes and to no one else's.
- **Model sign-in:** the account a node is signed in to is for the node's person and the mesh's
  owner. SERVICING.md §8c says what everyone else sees.
- **Work:** an item can be assigned to `person:<handle>`. On an organization's
  project, assign it to a member of the project, by name.

## Remove a person or a console

- To remove a console, run `aspen consoles remove <name>`.
- To remove a person, run `aspen people remove <handle>`. This revokes
  every certificate they hold and takes them off every role list.

Every online, linked node drops the console or node within 60 seconds and
refuses its next hello. Its console tokens stop working. A node that is
offline learns at its next link, or at the latest when the certificate
expires: 14 days for a console, 30 for a node.

## Verified (rig, 2026-12-21)

The done-when list from Part 2, run on three nodes (`anindor`, the root,
and `j3`, both the owner's; `j8`, certified for Ana) with two people:

| Check | Result |
|---|---|
| Ana, as observer on `racetest`, reads its board, work, and files | Allowed through her console's link, her own node's API, and `anindor`'s API with her console token |
| Ana messages an agent, sends on the bus, answers a prompt, starts an agent, adds or edits a work item | Refused (403) on all three paths |
| Rows on Ana's node with sender `person:<Bryon>`, `operator@anindor`, or an agent homed on `anindor` | Refused by `anindor`; Ana's own `operator` row was kept as `operator@j8` and, because an observer may not message agents, became a work request labeled "Ana Ruiz, observer on “racetest”" |
| Each person's **Needs you** | Disjoint: Ana saw her mail and the two items assigned to her; Bryon saw his mail, his item, the requests, and the sign-in history of his nodes |
| A console certified for Ana, then removed | Lost every link 46 seconds after `aspen consoles remove`, and stayed down |
| A new mesh with one person (two nodes, upgraded) | The owner started an agent on the other node, messaged it (header `from @operator`, no label), and added a project and a work item there |
| Drop test: `kill -9` two members | The root's `/api/mesh` and `/api/needs` answered within 0.13 seconds throughout, and both relinked on restart |

Two things the rig showed:

- A version written on a person's node while their role didn't allow it is
  held, not discarded. If they later get a role that allows it, the next
  pull merges it, because a merge is checked against the role they hold
  then.
- **Needs you** keeps each peer's last answer for a while. Right after a
  console is removed, its own **Needs you** can still show peers as
  answered from that cache, although its links are down.

## A project home

A project can have a home: a node that keeps every member's agent
transcripts on the project, and every member's desk. Each person reads
only their own transcripts there. On an organization's mesh, the home is a
`service` node and the controller names it. On a personal mesh, the root
names one with `aspen roles home <project> <node>`. To learn more, see
[REPLICATION.md](REPLICATION.md) §6.

An organization's administrators can update its project homes from their
console. That gives them no access to the projects there: their roles still
decide that. To learn more, see [SERVICING.md](SERVICING.md) §7.

## Your personal mesh beside an organization's

If your node is in your personal mesh and an organization's, each mesh's
projects stay in that mesh: the organization never gets your personal
projects, and your personal mesh never gets the organization's. You make
and change projects in your personal mesh as its owner, whatever your role
in the organization.

## An organization's mesh

An organization keeps its root key offline and signs certificates, role
lists, and notices with issuer keys the root vouches for. To learn how
nodes check them, see [Issuer keys in MESHES.md](MESHES.md#issuer-keys-2026-12-i-the-chain).

### Your organization in the console

When your organization's controller serves the console, the console has a page for the
organization, at `/org` (w-19a5, `ui/src/pages/Organization.tsx`). It works with no machine
connected, and shows what is yours:

- **Your workspace:** its state, what it's in use for, and when it stops by itself. You can start
  it, stop it, and delete it. The page follows it while it starts and stops. You choose whether
  other people's machines can start it: a question for an agent there, or a message, does that when
  the workspace is stopped (ASKING.md).
- **Your projects:** every project and library you're on, with your role, also one that's archived
  or that your machine doesn't have yet (w-492b). To make one, use **New project** or **New
  library**, here or anywhere else in the console. The controller makes it and signs you as its
  owner, and the machine you're connected through has it a moment later. With no machine connected,
  only its name is saved, and you add the rest when one is.
- **Your machines and browsers:** what each runs, until when it's signed in, and its key's
  fingerprint. You can add a machine and remove one. Removing a browser signs it out too.

**Sign out** ends your session in this browser. The controller revokes the browser's certificate,
and the console forgets its keys and goes to the sign-in page, in every open tab. Your machines stay
signed in.

The page's **Workgroups** tab lists the organization's workgroups (w-71c9). Everyone sees who is in
each one. A workgroup's owners rename it, add and remove people, and delete it. One that follows a
group in the directory gets its people from there.

A project's people are on the project's own page, as a **People** card on its **Brief**. A library
has a **People** tab, which also shows its catalog. An owner can:

- Add a person or a workgroup, change a role, and remove one.
- Archive the project for everyone, and restore it.
- On a library, choose who has to use a pattern: every project, or the projects of a workgroup.

Everyone else on the project sees the same people and can leave. The controller doesn't answer a
person who isn't on the project, and the console then shows no card. The controller signs each
change, and a machine that's off follows it when it's back. A **team** is a project's agents, and
comes from the nodes; **people** come from the controller.

The page asks the controller under `/api/v1` (`ui/src/orgApi.ts`), as the person signed in. Each
answer says what you may do and why not, and the controller decides again when you do it. The
console keeps none of it in the browser, and takes no trust from it: certificates, issuers, and
relays come only in the bundle it verifies. The examples in `ui/src/testdata/org-v1` are the
controller's own, copied as they are.

**For an administrator,** the page has more tabs (w-fc7e; `ui/src/pages/orgAdmin.tsx`,
`orgRules.tsx`, and `orgRecord.tsx`). They need a controller that answers `/api/v1/org`, and
nobody else is offered them:

| Tab | What you see and do |
|---|---|
| **People** | Everyone who has signed in, their machines, and their projects. The directory decides who can use Aspen |
| **Machines** | Every machine, whose it is, whether it runs now, what it runs, and whether it's behind. Remove one, or export the list |
| **Projects** | Every project and who is on it, and nothing of what's in it. Archive and restore. Add an owner when no owner can use Aspen |
| **Workspaces** | Everyone's workspace, when one stops by itself, and the image it starts from. Stop and delete, but not start |
| **Terms** | What you ask of people's machines: the terms they accept, and the versions they run (MESHES.md) |
| **Audit** | Who did what, with filters and an export, a check of the record, the controller's keys, and signing everything again |

- **How a machine stands.** The mark by its name comes from the controller, not from the machine's
  report. A person's machine is **Running** while the controller has a connection from it. Without
  one it's **Not connected**: it's off, or it can't reach the controller. A workspace shows the
  state its person sees, and **Running, but not connected** when something is wrong. The **You** tab
  has the same marks. A controller after Aspen Grove 0.4.9 is needed; with an earlier one there are
  none.
- **A new sign-in.** A change that reaches everyone needs a sign-in from the last 15 minutes: the
  terms, the versions, the workspaces' times and image, signing everything again, and giving a
  project an owner. The button says **Sign in again to change this** when yours is older, and brings
  you back. If it gets too old while you fill in a form, sign in again in a new tab. The form keeps
  what you typed.
- **Two administrators at once.** When someone else publishes while your form is open, the console
  says so before it sends yours. You choose whether to start from what's there or keep what you
  typed.
- **Groups in the directory.** Where the controller follows a directory, an administrator can make
  a workgroup that follows a group, and have it read again.

The foot of the page names the version of the controller.

A controller offers the page with `console_api: 1` in `/.well-known/aspen-grove`. With an earlier
controller, or in a console that something else serves, you get a link to the controller's home page.

## Not built yet

These come after Part 2 (PROPOSALS-2026-12-I Part 2 §8):

- A console page for the transcripts a project's home keeps. They're
  reachable through the API (REPLICATION.md §6).
- A role governs what Aspen does and shows. It can't keep a node's owner
  from reading their own disk, so what reached a person's node before
  they were removed may still be there.
- Approvals signed by a console.
- The write gate for a turn someone else started.
