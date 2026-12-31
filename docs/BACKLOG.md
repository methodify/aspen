# Backlog

Feature requests and design candidates, tagged and dated. Each entry names
the ask as the operator put it, the swath it belongs to, and where its
design lives once one exists. Shipped items are summarized here with the
tag they carried and detailed in the decisions log, DESIGN.md §14b.

Tags: `console` (the web UI), `protocol` (mesh/bus/wire), `sessions`
(a harness process and its store), `servicing`, `docs`.

## Open

| id | tag | ask | notes |
|---|---|---|---|
| H-2 | sessions | **Shared per-node app-server for Codex.** One `codex app-server` hosting every Codex thread on the node instead of one process per session; same adapter, fewer idle processes. Needs a liveness/revive model that does not equate a session with a process. | PROPOSALS-HARNESSES.md §6.1 |
| H-3 | sessions + protocol | **Codex memory convergence.** Codex memory is global (`$CODEX_HOME/memories_*.sqlite`), not per project; decide whether and how it takes part in memory sync (MEMORY.md), or is declared out of scope. | HARNESSES.md §6 |
| H-4 | sessions + console | **Codex plugins and skills in the library.** `$CODEX_HOME/plugins` and skills roots as library scopes beside Claude's marketplaces; activation per mesh / node / repo / session like PLUGINS.md. | PLUGINS.md |
| H-5 | sessions + console | **`turn/steer` as a first-class control.** Today a mid-turn message steers by default; expose "queue for next turn" vs "steer now" in the composer, for both harnesses where they can. | CODEX_RUNTIME_REFERENCE.md §4 |
| H-6 | sessions + console | **Third-party MCP elicitations.** Codex forwards a server's own form/url elicitations; Aspen declines them today. Surface as a prompt kind (`elicitation`) with a generic form card. | HARNESSES.md §1 (`PromptKind`) |
| H-8 | sessions + console | **Codex activity ledger.** `collabAgentToolCall` / `subAgentActivity` items show as tool cards; fold them into the activity ledger (ACTIVITY.md) with counts and a drawer, and read the agent threads' rollouts. | HARNESSES.md §6 |
| N-1 | servicing | **A supervisor for the daemon.** The `aspen up -d` parent stays as a watchdog: ping, and on silence take a thread dump and restart; peers show a deaf node as such. Parked 2026-09-09: two hangs were bugs, now fixed; revisit if it recurs. A node that *crashes* on Windows is started again (w-560a, AUTOSTART.md §3); one that hangs isn't. | SERVICING.md "Diagnosing a hang" |
| B-6 | console | **A project's spend on its page.** The Usage page groups by project (w-ada2); show the same figures on the project's own header. | USAGE.md |
| X-6 | console + protocol | **Chunked bundle transfer through the relay.** Download and upload an `.aspen-repo` from a console on the relay in small sealed pieces (resumable), so a phone on cellular can export or import; today a relay console works with paths on the node. | BUNDLES.md §5 |
| I-1 | node + console | **Transcript images by reference.** Inline base64 images are about half a long session's history bytes; serve them as `{media_type, ref}` with a `GET …/image` endpoint (through the tunnel as blob URLs), so a page carries text and images load as they scroll into view. | API.md transcript |
| I-2 | node + console | **Tool inputs and results on demand.** The session that hit the relay cap (@impl@plank, 2026-10-04) was 79.6 MB: 69 MB tool inputs and results over ~20,000 Bash calls, 0.3 MB images. Send each tool call's input and result trimmed (a few hundred bytes) with a ref, and fetch the full text when a card is opened, so a page holds many more turns. | API.md transcript |
| N-3 | sessions + servicing | **Scheduled sessions.** A template plus a cron: "every morning, run triage in repo X on node Y." | PLUGINS.md §templates |
| N-4 | console + sessions | **Budgets.** Usage is measured; nothing acts on it. A ceiling per repo or mesh with a notice at 80% and a stop at 100%. | USAGE.md |
| N-5 | protocol + console | **A second operator.** Everything on the bus says "operator"; with a colleague on the mesh: identity, per-person names, and a watch / spawn permission split (console-as-peer certs carry most of it). | RELAY.md §11, MESHES.md |
| D-5 | console + protocol | **Consoles as first-class + QR onboarding.** Named consoles on disk, `aspen consoles`, revoke; a QR on the Mesh panel encoding the connect deep link and a one-time enrol token. | PROPOSALS-2026-09-D.md §5 |
| D-6 | console | **Non-extractable console identity.** WebCrypto `CryptoKey`s (Ed25519/X25519) instead of raw bytes in localStorage; migrate on first run. | PROPOSALS-2026-09-D.md §3 |
| D-7 | servicing | **Relay-hosted console.** The hosted bundle served by the Cloudflare worker as its `/`. | PROPOSALS-2026-09-D.md §3 |
| D-8 | protocol + console | **Viewer-grade share links.** Observe-only console certs as the first cut of N-5. | PROPOSALS-2026-09-D.md §5 |
| D-9 | servicing | **API compatibility contract.** Minimum-version policy and a CI check against the previous minor. | CONSOLE_APP.md §3 |
| G-7 | console + sessions | **Adopt the harness's own plugins into the library.** A plugin Claude reports from its own tree, offered as "manage this in Aspen". | PROPOSALS-2026-09-E.md §3 |
| G-8 | sessions | **Hot reload of a content update** where the harness re-reads plugin dirs (`reload_plugins`), without a restart. | PROPOSALS-2026-09-E.md §3 |
| P-2 | servicing | Release signing (minisign) before `auto` policy is recommended in public. | SERVICING.md §14 |

## Next: project memory and durable workflow pause (2026-11-11)

| ID | Area | What | Proposal |
|---|---|---|---|
| W-1 | workflows | **Pause and resume a workflow durably** (with unfinished agents' state kept). Waits on the harness: Claude Code's pause is terminal-only, and a stop restarts unfinished agents. | PROPOSALS-2026-11-A §A-12 |
| H-6 | servicing | **Check agent hosts on Windows under Task Scheduler**: a host outlives the node's stop and "End task" (it starts with breakaway from the task's job when the job allows it). CI covers the host protocol on Windows; this needs a real node. | PROPOSALS-2026-12-A §6 |

## Queued

- `node` On a Mac, **Mesh → Machines** showed more free space for the disk than for the database on it.
  Both rows show what is free now, without what macOS could clear (w-5505). SERVICING.md §8b.

## Shipped — 2026-12-30: backups on an Azure project home, and how large each database is (v0.95.2)

- `node` **Back up a project home** (w-70a8). If a home's data folder is on a network share, as on
  Azure, each backup failed with "copying the database: database is locked", and so did opening a
  backup to bring something back. The database's copy is made beside the live databases now, in
  `ASPEN_DB_DIR`. BACKUP.md.
- `node` `console` **Mesh → Machines** shows how large each machine's database is, and says when its disk
  has too little room for the copy that a backup makes (w-fb35). SERVICING.md §8b.

## Shipped — 2026-12-30: a node says when it can't save, and an organization's console that stays where it's answered (v0.95.1)

- **Work for a person on an organization's project** (w-8022, by aspen-mac). You can assign an item to
  a member of the project by name, and the item is in their **Needs you** on each of their machines.
  Before, Aspen refused a person there, and an item for `operator` could be in nobody's list.
  MESHES.md.
- **Requests and notes on an organization's project** (w-8b53, by aspen-mac). Requests from other
  projects go to its owners and builders only, whichever mesh your machine has first. When an agent's
  note names the operator there, it's in that agent's own person's list. When you group the **Work**
  page by person, all of yours is under **You**.
- **A node says when it can't save** (w-e560). If a machine's disk is full, read-only, or failing, so
  that Aspen can't write to its data folder, **Needs you** says so on each of your consoles, with the
  machine's name and what to do, and you get a notice. **Mesh → Machines** shows **can't save**. A
  notice that the machine can't store reaches your devices anyway. SERVICING.md.
- `console` **An organization's console stays on a machine that answers it** (w-df3f). If your machine
  has your own mesh first, it refuses that console, and the console could go there anyway and show
  nothing but errors. It takes another machine now. If you open **Join an organization** there, it says
  that joins start in Aspen on your own machine. RELAY.md §11.
- `console` **A dialog says when a new version of the console is ready** (w-eb8b), with **Reload now**
  and **Later**. It waits until nobody types and no other dialog is open. After **Later**, the reload
  button stays as before.

## Shipped — 2026-12-30: join your projects to an organization, and layouts that survive a restart (v0.95.0)

- **An organization's member can put their own agents on its project** (w-eb1b, by aspen-mac). If your
  machine's primary mesh is your own, the other members' machines refused the agents that you added to
  an organization's project, although your role allows it. They take them now. Agents that you added
  before the update reach the others when your machine starts on the new version. Also, if your role
  doesn't let you change an organization's Brief, your own console says so. Before, it took the change,
  and nobody else got it.
- **A project's own mesh decides whose a machine is** (w-6bd0, by aspen-mac). A project outside your
  machine's primary mesh, for example an organization's, lost its layout when Aspen restarted. It keeps
  it now, and your other machines get it too. When an organization is a machine's primary mesh, the
  machine takes changes to your own projects from your other machines again. Until all your machines are
  updated, the layout of an organization's project may not sync between them. MESHES.md.
- **Join your projects to an organization** (w-ec14, JOIN.md). Select projects and libraries of your
  own mesh, or all of them. They are copied to the organization one at a time, and their agents go on
  there. The originals stay in your own mesh, archived, and each join can be undone. A machine that was
  off brings its changes along when it's back. This needs a Grove release that knows joins.
- `node` An organization's project home keeps the files of every project that it holds. Before, it
  fetched a file only when somebody opened it, so a file could be missing while its author's machine
  was off.
- `node` `console` A project that its organization archived shows as archived, and its agents aren't its
  team any more.
- `node` A machine that is in your own mesh and an organization gets the organization's issuer
  statements from other members too, not only from the controller (w-2853). It also stops logging
  "ignoring an issuer statement that doesn't verify" about a healthy member.
- `node` `console` When you add or change a skill or a plugin while an agent runs, the agent's `/` menu
  shows it (w-da12). Before, the menu kept the list from the session's start, also after **reload
  plugins & skills**.
- `console` An organization's audit record says in words that a library became a collection, or stopped
  being one (w-c6b9). v0.94.0 shows the event's bare name.
- `node` When the organization's machine hasn't received a version that the catalog lists, its **Library**
  page says so (w-c6b9). In v0.94.0 it says that the machine can't be reached.

## Shipped — 2026-12-30: speak into the message box, a console that goes to your machine, and an organization's collections (v0.94.0)

- **Speak into the message box** (w-e454). Hold a key (**Right Ctrl**, or **Right Option** on a Mac)
  or press the microphone, and speak. The words go into the message at the cursor; nothing is sent.
  They appear as you speak, or when you finish: a setting, so that both can be tried.
- A machine of yours does it, with no service in between: `cohere-transcribe-2.0-nano`, in Rust, on
  the GPU when there is one and on the processor when there isn't. Off until you turn it on in
  **Settings → Speech to text**, which downloads the model. SPEECH.md.
- Each release has one more program, `aspen-speech`, for each platform.
- **From the organization's machine to yours** (w-5371). When your workspace starts or your laptop
  comes on, the console goes there by itself, with the page and what you wrote left as they are. It
  offers to when you're in the middle of something. RELAY.md §11 has the rules. Checked with a
  controller, a project home, and a workspace.
- **To make an organization's project or library** from a console on your own machine, the link goes
  to the organization's console. Its controller no longer has a page for it.
- **Everyone reads what an organization publishes (w-c6b9).** An administrator marks a library as a collection, and then everyone in the organization reads the patterns it published: on the **Library** page, in the list a project starts from, and in a project's Brief. Drafts, notes, sources, and the library's work stay with the people on it. Only a collection's patterns can be required of projects. It needs a Grove version that signs the mark. LIBRARIES.md.
- **A newer version, also where the library isn't.** On a machine that doesn't hold the library, a project's Brief says that a newer version of a collection's pattern is listed, shows what it changes, and can take it. LIBRARIES.md.

## Shipped — 2026-12-30: progress notes, and no more stale notices (v0.93.0)

- `node` When you change what a side copy may use, or stop the answering, that agent's open copies for
  the project close at once (w-1dea). Before, they kept their place among the 3 that answer other
  people for up to 15 minutes, and a new question could be refused.
- `node` A side copy is no longer shown the tools it can't use, such as `Write` and `Bash` (w-bfdb).
  Calls to them were already refused, but the copy read their definitions again in every round:
  about 20 KB.
- `console` The description of the organization's entry no longer promises pages that Aspen Grove 0.4.9
  removed. Where the console has no view of the organization, it says that it opens the controller's
  home page.
- `console` In an organization, the list of machines and browsers shows how each one stands: running,
  starting, stopped, or not connected and when it was last seen (w-16f3). It needs the release of
  Aspen Grove after 0.4.9. PEOPLE.md.
- `console` A console attached through a relay no longer stops working after its tab was hidden for a
  few minutes, or the computer slept (w-18ea). The browser slowed the console's keepalive, the
  machine closed the link, and the console went on saying `up · error` until you reloaded it. Now it
  keeps the link, and links again at once when it lost it. Where no machine answers, the head says so
  in place of "connecting…". RELAY.md §8.
- `node` An agent that was idle for days no longer gets every notice that Aspen wrote in the meantime
  (w-3e5b). Requests that were answered, items that went to someone else, and teammates who joined and
  left again are left out. Requests that still wait come as one list, and a late notice says when it
  was written. Messages from you and from agents arrive as before. BOARDS.md §12.
- `node` `console` An agent's short progress notes show as a dim line in the chat and console views,
  and they're still there after you reload (w-10d9). Claude Code saves these notes as thinking, so
  they sat behind a collapsed **thinking** with blank space and a lone "…" under it, and a reload left
  them out. Longer thinking stays collapsed, and the replies view leaves both out.

## Shipped — 2026-12-29: a side copy reads the project (v0.92.0)

- `node` `console` **A side copy reads the project** (w-fe06): a copy that answers another person's
  question can use Aspen's own tools to read the project's work items, files, Brief, memory,
  standards, and shared code. It gets what the asker's role allows, checked for every call, and
  nothing that writes. **Let my agent answer** says so, turns it off, and picks which of your other
  MCP servers a copy may use for that project. **See the questions** lists each tool the copy called.
  Copies that answer your own agents get the same tools. A machine that shares code needs this
  release to show it to a copy. ASKING.md.
- `node` A copy is told that its agent's other Aspen tools don't work, so it no longer spends an answer
  trying them.
- `node` An agent on more than one project says which one asks, with `from`, when it sends a
  `work_request`. Before, the request named the agent's first project.
- `console` The organization page no longer links to the controller's own pages: Aspen Grove's next
  release removes them.
- `console` After you make your first project in an organization's console, the workspace card offers
  **Start** at once. In v0.91.0 it can take up to 45 seconds, or a reload.

## Shipped — 2026-12-29: the node says what changed (v0.91.0)

- `console` `node` **The node says what changed** (w-8c98): the console asked the node for everything
  every few seconds, and the node asked every other node. Now the console keeps one connection open,
  the node names what changed, and the console asks for that. On two test nodes, a console that shows
  a project made 13 calls in a quiet minute instead of 122, and most changes show within a second.
  Nodes tell each other the same way. When a node or a linked machine has an earlier version, the
  console asks as often as before for what that one holds. API.md.
- `console` When the console runs in several tabs through a relay, a page that opened while its tab
  took over the connection could miss an agent's live events. It asks for them again.
- `console` After you make a project in an organization's console, the count beside **Projects**
  follows.

## Shipped — 2026-12-29: projects open at once, and an organization run from the console (v0.90.0)

- `node` **Projects open at once again** (w-f369): since v0.89.0, the list of projects took longer
  with every project you share, up to 15 seconds and more with 15 of them, and a project's page waited
  for it. The list no longer reads every project again for each permission. The console also shows a
  project it already knows at once, and brings it up to date when the list arrives.
- `console` **Make projects and sign out in an organization's console** (w-492b): **New project** and
  **New library** make one at the organization's controller, without leaving the console. The
  organization page lists your projects and libraries with your role, also with no machine connected,
  and has **Sign out**. When you start an agent while a machine is connected, the form chooses that
  machine and not your workspace. PEOPLE.md.
- `console` **The organization, for its administrators** (w-fc7e): in a console that an organization's
  controller serves, the organization page has tabs for people, machines, projects, workspaces,
  terms, and the audit record. An administrator publishes terms, asks for versions, sets when a
  workspace stops and which image it starts from, and gives a project without an owner a new one. A
  change that reaches everyone asks for a new sign-in. This needs a controller that answers for the
  organization. A workgroup can follow a group in the directory. The page names the controller's
  version. PEOPLE.md.
- `sessions` When an organization doesn't let its machines show code, the refusal says its name. In
  v0.89.0 it says its id.
- `node` **Git is asked only for what's shown** (w-175d): the node checks a repository's branch and
  changes only while a console shows an agent in it, and not in a folder that isn't a repository. A
  slow check, or a busy machine, makes the next one later: 2 minutes while the processors are at 80%
  or more, and 5 minutes at most. A check no longer locks the repository's index, so it can't make
  another git command fail. Before you move an agent, the warning about uncommitted changes comes
  from a check made then.

## Shipped — 2026-12-29: people on a project, its code, and every agent in one list (v0.89.0)

- `sessions` `protocol` `console` **A project's code** (w-c36d: w-e00e, w-c4c0): a project's **Brief**
  has a **Code** card that lists the parts of its code, wherever each is kept. Someone who has a part
  on their machine can let the project read it there, folder by folder, and leave files out. The
  agents of the other people then search and read it with the `source_` tools, without a copy. It's off
  until the machine's person allows it, they see who read what, and an organization can turn it off
  (term `code_reads`). Reading needs the new capability `code.read`. Every machine that takes part
  needs this version. CODE.md.
- `sessions` `console` **Two people on a project** (w-6204, first part): a contributor can put
  their own agents on a project, and every node sees them. Before, the agent showed only on the
  contributor's own node. An agent can ask a project without the **consult** switch. An agent is
  told its person's role on the project, who answers questions, and what works instead when a role
  stops it. A contributor's agent can send a work request to the project it's on. PEOPLE.md,
  ASKING.md.
- `sessions` `protocol` **A question starts a stopped workspace** (w-6204): when an agent that answers
  for a project is in a stopped workspace, asking it starts the workspace and waits up to 3 minutes.
  The asker is told when its person doesn't allow that, or when the day's limit is reached. The
  organization page's workspace card turns it off. This needs a controller that answers the note. ASKING.md, RELAY.md.
- `console` When no other person's machine that holds a project can be reached, and no project home,
  its **Brief** says whose they are and how old your copy is.
- `console` On a project with more than one person, the page shows what your role allows. A change
  that the node refuses goes back at once, with the reason.
- `console` `/login` opens the sign-in dialog for the agent's machine, and Claude's "Not logged
  in" reply has a **Sign in** button. `/logout` says how to sign the machine out.
- `protocol` From someone whose role only allows requests, a node takes a new work item only when
  it's a request that waits for an answer.
- `console` **A project's people, a library's catalog, and workgroups** (w-71c9): in a console that
  an organization's controller serves, a project's Brief shows its people and their roles, a library
  has a **People** tab with its catalog, and the organization page has a **Workgroups** tab. Owners
  change them there. PEOPLE.md, "Your organization in the console".
- `console` The organization page shows a card that has no rows yet: while it waits for the
  controller, and when the controller can't answer. In v0.88.1 such a card was hidden.
- `console` `sessions` **Every agent, and what it runs with** (w-52f1): Mesh has an **Agents** tab
  with every agent's runtime and version, the model it's set to, the model its last reply named,
  its effort, and its permission mode. You can filter by each of them and sort, and the address
  keeps both. Pick agents to set their model, effort, or mode together, on any node. A stopped
  agent takes a model or an effort for its next start. After you update, an agent whose model was
  picked before shows **default**, because Aspen didn't keep the pick: if it still answers with
  that model, it's marked as different.
- `sessions` A model you pick for an agent is kept when the agent starts again. Before, the agent
  went back to its runtime's default at each start, such as after an update.

## Shipped — 2026-12-29: files from another machine, and what the console may run (v0.88.1)

- `console` A PDF opens as a PDF, whatever type its machine reports (w-56c9). Before, a changed node
  could send HTML under a `.pdf` name, and its script ran in the console. **raw ↗** opens only PDFs
  and pictures as themselves, and every other file as text.
- `console` The console's page has a content policy (`ui/policy.ts`, w-e41c): script runs only from
  the console's own files, never from inside a page, a document, or a message. The build carries it,
  so every place that serves the console has it. It doesn't limit which machines the console connects
  to, because you choose those.
- `servicing` Another site can't show a node's console in a frame.

## Shipped — 2026-12-29: your organization in the console (v0.88.1)

- `console` In an organization's console, a change you make goes to the controller only as the person
  this console acts for (w-19a5). If someone else signs in from another tab, the page starts over
  as them, and nothing you asked for is done in their name. The console also asks who is signed in once,
  not before every call.
- `console` Your organization has a page in the console (w-19a5, PEOPLE.md): your workspace, which
  you can start, stop, and delete, and your machines and browsers, which you can add and remove. It
  needs a controller that serves the console and has the console's API. With an earlier one, you
  get the link to its pages, as before.
- `servicing` A workspace that was deleted, and started again within the time its files are kept,
  starts on the first try. Its node asks at start whether it was removed, and enrolls again. Before,
  the controller refused it, stopped it after 5 minutes, and only the next start worked.

## Shipped — 2026-12-28: waiting notices and your message, in one turn (v0.88.0)

- `sessions` When notices wait for an agent, they now go in the same message as yours, before your
  words (w-8fa6). Before, Aspen sent them first as a message of their own. An idle agent could take a
  turn on them, and see your message only after that turn. A new agent did this with "The operator put
  you on the project" and your opening message. The same goes for queued messages, starter prompts,
  attachments, and Aspen's own work and goal messages.
- `sessions` A slash command goes alone, and the notices wait for the next message.
- `sessions` A session's title comes from your first words, not from a notice that came with them.

## Shipped — 2026-12-28: a linked folder's settings (v0.88.0)

- `console` A linked folder in a project's **Files** has **settings…**: its display name, its size
  limit, and whether a delete on the mesh deletes the folder's copy too. Before, you chose these
  once, when you linked it. If you turn deletes on while some already wait, you choose whether to
  delete those files or go on deciding on each one. A row says when deletes reach the folder
  (BOARDS.md §14, w-3988).
- `sessions` A file that can't be deleted from a synced folder, for example because it is open in
  Office, no longer comes back into the project. Aspen tries the delete again at the next check.

## Shipped — 2026-12-28: for organizations (v0.88.0)

- `console` The rail has a link to your organization's own pages, at its controller (w-2f66). In a
  console that the controller serves, it opens in the same tab. In a node's console, it opens in a new
  one. It's in **More** on a phone, and in the palette.
- `console` `sessions` An organization's project home shows no sign-in on **Mesh**, **Machines**, and
  refuses to start one (w-3e41). It runs no agents.
- `servicing` A machine in an organization no longer warns every 10 minutes that it has no https
  certificate (w-2271). It says once that the organization gives none, and `aspen tls status` says
  the same.

## Shipped — 2026-12-28: the workspace image, published with each release (v0.88.0)

- `servicing` `scripts/workspace-image` builds the workspace image of a release and publishes it, from
  a maintainer's machine (RELEASING.md, w-a50e). It holds the release's own program.
- `servicing` In an image built from `docker/workspace/Dockerfile`, `aspen --version` can name its
  commit: pass `ASPEN_BUILD_COMMIT`. It said `unknown`. `CLAUDE_CODE` chooses the version of Claude
  Code, or leaves it out.

## Shipped — 2026-12-27: how work items fit together, and work given from another machine (v0.87.3)

- `console` A project's **Work** tab has a tree: each item under what it's part of, with how many of
  its parts are done. The Work page nests items by project, and says elsewhere what an item is part
  of. An item's details link its parts, what it waits on, what it holds up, what it came out of and
  led to, and the choices that rely on it, and show its notes with who and when. You can set what an
  item is part of and until when it's put off, add a part, and filter a project's items. The stages
  on a goal's card open in Work (WORK.md, w-cd91).
- `sessions` Agents can set an item's parent with `work_update`. An item is never part of itself.

- `sessions` An agent now takes an item that was given to it from another machine. Such an item
  carries the agent's full address (`name@repo@node`), and the agent's own node looked only for the
  short one, so an idle agent stayed idle beside work it could start. The same match now decides what
  an agent has in progress, what its `work_list` shows as its own, and when a workspace wakes.
- `sessions` When you write to a goal's lead while work goes on, Aspen no longer wakes the lead again
  about something it already heard. A message from Aspen no longer counts as a word from you.

## Shipped — 2026-12-26: the keyboard stays down on a phone (v0.87.2)

- `console` When you open an agent's tab on a phone or a tablet, the console no longer puts the
  cursor in the message box, so the keyboard stays down until you tap the box. This covers the
  Desk and an agent's own page. With a mouse or a trackpad, the box still takes the cursor.

## Shipped — 2026-12-26: PowerShell commands count as background work (v0.87.1)

- **Commands that run in PowerShell in the background are counted.** On Windows, Claude can run a
  command with its PowerShell tool instead of Bash. Such an agent looked idle with nothing running,
  and an update could have started it again in the middle of its command.

## Shipped — 2026-12-26: project goals (v0.87.0)

- **A project can have a goal** (w-02d8, GOALS.md): what must be true when the work is done, who
  leads, and how the team decides without you. The Brief shows whose move it is, worked out from the
  work items and the team without asking a model. Pausing the goal stops members from taking new work.
- Two settings for each project: who may close the goal, and how often a day its lead is woken.
- **The goal's lead is woken when the project needs them** (w-d641): a member about to run out of work,
  a stage to check, something stuck, nothing left to take, or your answer. Nobody is woken while
  everything waits for you. The card shows each wake and what came of it.
- **Decided for you, and needs you** (w-42a6): members record a choice made without you, and you keep
  or change it. The card lists what only you can do, by how much it holds up.
- The lead can say that the goal is met, with what shows it.
- Eleven measurements that start with `goal.`.

## Shipped — 2026-12-26: headings wait for their parts, and outlines (v0.86.2)

- **A heading isn't given out before its parts are done** (w-be63). An agent that takes work by itself
  was given an item such as "Stage 1" while its parts were open, and then the next one. Now a heading
  is ready once every part is done. Its assignee gets it then, to check the whole and close it, or to
  add what's missing.
- **Outlines** (w-be63): an item with the label `outline` is planned and not detailed enough to start.
  No agent is given it until the label comes off or it has parts.
- Two measurements, `work.given` and `work.stopped`: how much work agents take by themselves, and
  whether asking a stopped agent to go on helps.

## Shipped — 2026-12-26: files that git ignores show (v0.86.1)

- **Files that git ignores show in the file views** (w-6d2c), marked **not in git**. They were behind
  **hidden**, with the dotfiles, so a project whose output isn't in git looked as if it had none, and the
  output folder looked empty. **go to file** finds them too, after the files in git, without build output.
  On a phone, a long file name in a project's **Files** wraps instead of being cut off.

## Shipped — 2026-12-25: ask another person's agent about a project (v0.86.0)

- **An organization's machines in the console** (w-d221). **Settings**, **Members and relays** told you
  to certify a new machine with a root key that no machine of an organization has. It now says to
  run `aspen login` there and enter its code, or opens **Add a machine**. It offers **evacuate…** and
  **remove…** only on your own machines. In **Settings**, **Backup**, the project home's line says that
  an administrator sets up its backups. It said that the home belongs to someone else.
- **Two backups made in the same minute** (w-4d27) show their seconds in the lists. After you go back,
  the dialog points to **Undo**. It named the backup made before by its minute only.
- **Ask another person's agent about a project** (w-aad6, ASKING.md). On a project's **Brief**, a
  person lets their agent answer the other people's agents, with an allowance of tokens a day. The
  others ask with `agent_consult` and a `project`. A side copy answers, so the agent isn't
  interrupted. The agent's person sees every question and answer in full.

## Shipped — 2026-12-25: backups, playing audio and video, and forgetting an agent (v0.85.0)

- **Backups** (w-90f1, w-d008, w-e993, proposal 2026-12-T, BACKUP.md). Every machine backs up its own
  part each night, encrypted with a recovery key that only you hold. **Settings**, **Backup** sets it
  up and shows how it went. They go to a folder, another of your machines, S3, or Azure (w-9d15).
  `aspen restore` brings back a whole machine, also with new keys after a
  theft. **Open a backup** fills in what's missing, or takes a project back to how it was, on every
  machine, and you can undo that. An administrator does the same for an organization's project home.
- **A relay closes a connection that a newer one replaces.** It took the older one off its list and
  left it open.
- **Audio and video files play in the console** (w-ed42): in the file viewer, a project's files, and
  its members' repositories (`ui/src/mediaPlayer.tsx`). With a direct connection they stream. Through
  a relay, and for a project's own files, **Play** fetches the file first and says how large it is. A
  format the browser can't play says so.
- A project's **Files** tab counts its files. It showed their size in bytes.
- **Forget an agent** (w-0c31, `forget.rs`, API.md). When you're finished with an agent, stop it and
  choose **forget this agent…** in its ⋯ menu. The dialog lists what goes: its place on projects, its
  unfinished work items, and messages waiting for it. Its conversation, its files, and its past in
  History stay.
- **A moved agent leaves only its address** (w-0c31, MIGRATION.md §4). The old name stayed in the lists
  as a stopped agent, other machines couldn't tell that it had moved, and the old repo's sessions
  showed the moved agent as running there. The old address now leads to the new one, for messages and
  for links in the console. A message sent to an old address used to be accepted and never arrive.
  After a move to another repo on the same machine, the agent's History, waiting messages, effort, and
  permission to ask other agents go with it. Agents that moved under an earlier version are tidied when the
  machine starts on this one.

## Shipped — 2026-12-25: settings in one place, and fixes for long transcripts and Windows (v0.84.0)

- **Settings** (w-ac3b, proposal 2026-12-U). A page at the foot of the rail (key `,`) holds the
  settings that were spread over the bell, the Mesh page's Setup tab, menus, and the Work tab: this
  device, you, each machine, agent defaults, members and relays, the organization, projects, and
  repositories. It has a search box, which also knows the settings' old names, and the palette
  opens a setting by name. You can change another of your machines from here, and copy settings from
  one machine to others. Settings that had no control before have one, including the hours for
  updates, how long copies are kept, the webhook, and measurements. Mesh has no Setup tab: its
  version list with **Update** is in Mesh → Machines, and old links still land. A project's and a
  repository's ⋯ menus have one **Settings…** row.
- **Long transcripts** (w-a737). Aspen reads a transcript without loading it whole. A 501 MB one
  had used up a node's memory.
- **Windows: a node that crashes starts again** (w-560a, AUTOSTART.md §3).
- **A relay address that leads to the node itself** (w-3968) is left alone, not dialed again and
  again.
- **Saving a setting** (w-ef94) keeps the other fields in its section.

## Shipped — 2026-12-24: machine notices, downloads from a phone, and a tidier Mesh setup (v0.83.0)

- **Notices for a machine (w-b577).** On **Mesh**, **Machines**, you post a note for every agent on a machine. Each agent sees it once, the next time it takes a turn for any reason; a note never starts a turn. An agent that hasn't seen it when it expires, or when you retract it, never gets it. SERVICING.md §8f.
- **Download any file (w-50e8).** Wherever a file is open there is a **download** button, also when the file is too large to show. Through a relay the console fetches it in pieces and shows its progress, so a big file no longer runs into the relay's size and time limits. On an iPhone or iPad, a second tap opens the share sheet, which has Save to Files. API.md.
- **Nodes, in columns (w-18ae).** On **Mesh**, **Setup**, each node's name, version, state, and actions keep their places on every row, on a phone too. The less common actions are in the row's ⋯ menu, with the switch for starting at sign-in.
- **More says why it's marked (w-b1f3).** On a phone, **More** shows how many questions your libraries have for you, and the row in its menu says so. A new console version gets a quiet dot in place of a red one.
- **Consoles left out of update checks (w-bb03).** **Check for updates**, and an update policy for all nodes, ask nodes only.

## Shipped — 2026-12-24: pick which agents a librarian may ask (v0.82.1)

- **You pick the agents (w-c10d).** **Ask the projects** and the harvest dialog list each project's Claude agents, and you tick the ones that did the work. For a team, nothing is ticked until you choose. The library keeps your choice, and **Learns from** shows it. The librarian is told to ask only those, and to ask you when you picked none. LIBRARIES.md.

## Shipped — 2026-12-24: the agents that built it read a librarian's drafts, and side copies that say what they cost (v0.82.0)

- **The agents that built it read the drafts (w-c10d).** When you allow side copies, the librarian has an agent of each source project read its drafts before you review them. It decides what to ask, and what to change. To ask for it yourself, open the library's **⋯** menu, and then select **Ask the projects**. The dialog first shows how much context each running agent holds. LIBRARIES.md.
- **What a side copy cost (w-1daa).** An answer names the model, how often the copy read its context, and the runtime's cost. Usage counts it on the agent that was asked. A copy now looks things up only when the answer needs it, and all at once, because each round reads the whole context again. An answer may take 10 minutes. CONSULT.md, USAGE.md.
- **Files with a question (w-9907).** `agent_consult` takes text files from the asker's own folder, 256 KB in all, so an agent doesn't have to shorten a draft to ask about it. A question that waits for a yes to its cost is kept. CONSULT.md.
- **Who checks a pattern again (w-ca18).** When a decision touches a pattern after it was written, the chip says **librarian to check**, and the pattern lists the decisions. LIBRARIES.md.

## Shipped — 2026-12-24: an order for a library's patterns, notes you can see waiting, and bypass permissions for a running agent (v0.81.0)

- **An order for a library's patterns (w-1d98).** Some patterns build on others, so the librarian can put them in the order to write and read them in. The Library page sorts by that order or by name, and remembers your choice. LIBRARIES.md.
- **Notes that wait for an agent (w-eb04).** Some notes go with the next message an agent gets and start no turn, such as "I accepted the draft". The conversation now shows them above the message box until they go. The librarian also hears when you take an acceptance back, delete a draft, put one back in the list, or publish one.
- **Bypass permissions for a running agent (w-42f6).** From its mode menu, you can switch any idle Claude agent to bypass permissions. It starts again with its conversation. The dialog that starts a librarian has a box for it, off by default. Claude refuses this mode when it runs as root. LIBRARIES.md.
- **A project home asks about new versions, and nothing else (w-b917).** The work item for a pattern's new version is there while every member's machine is off. Members' nodes check it against their own copy of the catalog, and take nothing else that the home wrote itself. LIBRARIES.md.
- **A console without a machine of its own (w-685b)** opens on the organization's machine, and not on another person's.

## Shipped — 2026-12-24: patterns an organization requires, and consoles that stop when the person changes (v0.80.0)

- **A console checks who is signed in (w-2cf2).** In an organization's console, a page went on acting for one person after another signed in at the controller. It now checks when you come back to the page and every 5 minutes. When someone else is signed in, it starts over as them, and when nobody is, it goes to the sign-in page.
- **Patterns an organization requires (w-f028).** An organization can require a pattern of all its projects or of some. A project's Brief shows each one and whether the project uses it, and an owner can say why it doesn't. The library lists the projects that don't use a required pattern, and an organization's administrators see their names too. LIBRARIES.md.
- **Publishing from a steward's console (w-6d9d).** When you publish or withdraw a pattern in an organization's console, the console asks the controller to sign it into the catalog, as you. LIBRARIES.md.
- **A notice when the catalog refuses a pattern (w-8681),** with the reason. NOTIFICATIONS.md.
- **Console tabs that agree (w-044c).** Tabs of one browser share one link, and a tab could name one node while it showed another's data. Every tab now shows the node the link goes to, and when you attach to another node in one tab, they all go there. RELAY.md.

## Shipped — 2026-12-24: work across projects, and an organization's signed catalog of patterns (v0.79.0)

- **Work across projects (w-807a).** A **Work** page (`W`) lists every open item you can see by whose turn it is: for you, nobody on it, under way, up next, or waiting, with the reason under each title. **Finished** shows what was closed by day, and what is new since you looked. Each project shows its shape beside the list. WORK.md.
- **An organization's signed catalog (w-261f).** A node gives agents only the pattern versions that the catalog lists. LIBRARIES.md.
- **Patterns on a project that exists already (w-e044),** from its Brief. LIBRARIES.md.

## Shipped — 2026-12-24: joining an organization's library, and requests on a phone (v0.78.1)

- **Joining an organization's library or project later (w-39cb).** Someone added to a library after it was made saw an ordinary project, because their node's new record hid the settings made before. Now what a person set wins, and records that v0.78.0 made repair themselves. An organization's project starts with work items and memory on. **New project** and **New library** open the organization's own page, where it makes them. MESHES.md, LIBRARIES.md.
- **Refusals in an organization** say that roles change in its controller, not with `aspen roles set`. A person's own node refuses a change to a project that their role doesn't allow, because no other node takes it.
- **Requests between projects on a phone.** The title has the whole width under the id and sender, instead of a column one letter wide.

## Shipped — 2026-12-24: libraries of patterns, and projects that start from them; measurements and Mesh → Health; an organization's terms and lowest versions; members that stop are asked to go on (v0.78.0)

- **The newest published agy (w-60f3, 2026-12-23).** The runtime table on Mesh → Machines knew only the newest agy on your own machines, so **update** was always there. The node now reads the version from the manifest that agy's installer uses, and offers an update only when a machine is behind. If that address stops answering before a node has read it, **update** is always there again. SERVICING.md §8d.
- **A machine's report to its organization (w-749b, designed with aspen-grove, 2026-12-23).** A node that joined with `aspen login` tells the controller which versions of Aspen and the runtimes it has, and how its updates ended. It names no person, agent, or repo. `aspen login` says so before you approve the machine, and **Mesh → Setup**, under **members & add a node**, shows the last report exactly as sent. MESHES.md.
- **Formats for an organization's terms and its lowest versions (w-0ce4, 2026-12-23).** `aspen_wire::fleet` holds the two signed documents, the issuer use `fleet`, and the sentences people read, so a controller can build on them.
- **An organization's terms (w-2916, designed with aspen-grove, 2026-12-23).** `aspen login` shows what an organization asks of a machine, and asks you before the machine joins. When the terms change, **Now** and **Mesh → Setup** say what changes, and you accept with `aspen terms accept <org>` in a shell on the machine, never in a console. `aspen terms` shows what you accepted. MESHES.md.
- **Acting on an organization's lowest versions (w-0a1d, designed with aspen-grove, 2026-12-23).** When an organization asks for a newer Aspen or runtime, **Now** shows it with **Update**. If you accepted `updates: managed`, the machine updates by itself: in your update window at a quiet moment, or within minutes when the organization marks it urgent. It installs exactly the Aspen version named, never an earlier one, and a notice tells you afterward. SERVICING.md.
- **An update that fails early says so (w-479b, 2026-12-23).** When the updater couldn't read the release, it left no record: the console showed nothing, or how an older update ended. Every failure is now recorded. An organization's card shows the update that waits or runs, and why the last one failed; before, it said "updates when the node is quiet" until you reloaded the page.
- **One node for each data folder (w-b019, 2026-12-23).** A second `aspen up` on the folder of a running node took its agents, and failed only when the port was in use. With another port, it ran beside the first one, on the same store. It now says that a node already runs there, and ends before it touches anything. SERVICING.md.
- **Measurements, kept on the node (w-4cba, 2026-12-23).** A node counts and times how Aspen behaves: its answers, its links and what they carry, calls to other nodes, Aspen's tools and their refusals, message delivery, updates, and agents that come back after a restart. Nothing leaves the machine, and no name, path, or address is recorded. To turn it off, run `aspen config measure off`. MEASUREMENTS.md.
- **Mesh → Health (w-c1e9, 2026-12-23).** What changed on each of your machines, the slowest answers, calls, and tools, what went through a relay, and what failed. It compares this week with last week, or before and after an update, and starts no notices. A node also stops repeating a call to a machine whose version doesn't have it: since v0.68 it didn't recognize that machine's answer. MEASUREMENTS.md.
- **`aspen report` and Send feedback (w-d281, 2026-12-23).** A report of how Aspen behaved, to read and attach to an issue on GitHub. It names no machine, person, agent, or project, and nothing sends it. Write it with `aspen report`, or open it from **Mesh → Health**, the command palette, or **More** on a phone. MEASUREMENTS.md.
- **Page times and used features (w-fbc2, 2026-12-23).** The console times how long its pages and calls take, and counts actions that end in an error. It sends these to the node it's linked to, which checks each name against the list and keeps no path. The node counts which features people and agents use. **Mesh → Health** shows both, and they stay on the machine. MEASUREMENTS.md.
- **Administrators update an organization's own machines (w-19a1, designed with aspen-grove, 2026-12-23).** A controller can mark a console's certificate as an administrator's. On a project home, or another machine that belongs to the organization, that console can read the versions, check for updates, update Aspen and the runtimes, and cancel. It gets nothing else, and nothing on a person's machine or in a workspace. The mark ends with the certificate, after 24 hours at most, or when the controller revokes it. MESHES.md, SERVICING.md §7.
- **A machine that's refused backs off (w-119c, 2026-12-23).** A machine whose certificate had expired, and which the root didn't know, asked each peer for a new one every second and filled their logs. Every refused link now waits like an unreachable address: 5 seconds, then longer, up to a minute for an address you set, or 10 minutes for one Aspen found. A peer logs a refusal once an hour. When you certify the machine again, it takes the new certificate without a restart and links within seconds. MESHES.md.
- **An agent can consult another agent (w-2cbe, 2026-12-23).** With `agent_consult`, an agent holds a conversation with a read-only side copy of one of your other agents, on any linked machine. The copy knows what that agent knows, and can look up what a compaction left out. The agent itself never sees it, and can be stopped. You can let an agent's copies use some of its MCP tools, in its **mcp** menu. It's off until you turn on **consult** in the asking agent's setup menu, because each first question rereads the other agent's context on your plan. Claude agents only, for now. CONSULT.md.
- **+ starts a project or an agent (w-f1f2, 2026-12-23).** The **+** beside the mesh's name opens a menu with **New project** and **New agent**; on a phone they're under **More**, and both are in the command palette. A new project asks for its name, what you're building, and its first agent, and opens with that agent on its desk. If the agent doesn't start, you can try again without making a second project. A saved team, a dynamic project, and an import are one link away. A blank project starts with one pane; you split it on the desk.
- **The format for standards (w-8e8a, designed with aspen-grove, 2026-12-23).** How a technical pattern and its files are written down, so that a new project can start from them: a folder that's also a valid Agent Skill, with a hash that covers every file. `aspen_wire::standard` reads one, or says everything that's wrong with it. Libraries come next. STANDARDS.md.
- **Libraries, in the node (w-da84, designed with aspen-grove, 2026-12-23).** A library is a project that holds standards: drafts, versions that never change once published, and withdrawals. Another project records which version it uses, keeps its own copy of the files, and answers `taken`, `later`, or `differs` when a new one comes. It all syncs, and a draft goes only to those who publish and its author. There's no page for it yet: the API and folder import work. LIBRARIES.md.
- **Agents use standards, and hear of new versions (w-82e4, 2026-12-23).** An agent's start instructions name the standards its project uses, and `standards_get` gives one with its files. A new version is one work item on each project that uses the standard, with the publisher's note and what changed, and no advice. It closes with an answer: taken, later, or differs. An agent can answer later or differs, and asks a person to take a version. Checked on the rig with two nodes, an agent, and the console. Not run: a project home. See LIBRARIES.md.
- **A library's agents read the projects it harvests (w-4b83, 2026-12-23).** You add projects to a library as its sources. An agent on the library then reads their decisions, files, work, memory, and transcripts, and lists, searches, and reads their repositories on every machine of yours, without a way to write there. Each answer names the commit. What Git ignores and files that usually hold secrets are left out. A repository on a machine that's off, or on another person's, is named with the reason. Checked on the rig with an agent, two machines of one person, and one of another. API and tools only: the Library page comes next. See LIBRARIES.md.
- **A library's list is records, with tools for its agent (w-6182, 2026-12-23).** An agent on a library lists, opens, and saves drafts, and copies files from a source with where they came from kept, so you can review what it changed. It keeps questions for you, your decisions, and faults it saw. A decision marks the standards it touches for another look. Only a person accepts and publishes. What you do in the list reaches the agent as a message. API and tools only. See LIBRARIES.md.
- **A library has a librarian, and you harvest projects (w-29c6, 2026-12-23).** A harvest names projects and what to look for. Aspen starts the library's one lasting agent, on the node you choose, or goes on in its conversation, and starts it again when it's stopped. The guide it follows comes from a tool, so an old librarian follows the newest one. Side copies are a choice for each harvest. Checked on the rig from another node. API only. See LIBRARIES.md.
- **The Library page (w-a537, 2026-12-23).** **Library** in the main menu lists your libraries. One opens on its librarian's conversation beside its patterns: the questions that wait for you, drafts to review with what changed from the source or the published version, publishing with one note that says who gets it, the projects it learns from, and the projects that use it. Harvest and New library are dialogs. What you accept or don't want no longer costs the librarian a turn. Checked on the rig with two nodes, on a desktop and at phone width. Not run: an organization's library. See LIBRARIES.md.
- **Start a project from a library, placeholders, and test builds (w-a95d, 2026-12-23).** The New project dialog offers patterns from your libraries, and names the ones that go with what you picked. The first agent reads them and asks what they leave to the project. Each library has a map from real values to placeholders, kept only on the librarian's node: it's applied to each file that's copied in, and a draft that still has a value isn't saved. **Build a test project** starts an agent on a published pattern, and its report goes to the librarian. Checked on the rig with agents: one started from a library, read its pattern, and asked its questions. Not run: a test build to its end, because its commands waited for permission. See LIBRARIES.md.
- **Members that stop are asked to go on (w-2152, w-80f3, 2026-12-23).** Off unless you turn it on in a project's Work tab. When a member stops with an item in progress and nothing would wake it, Aspen asks it once to go on or to say on the item what it's waiting for; if it stops again, you get a notice. A member that holds an item in progress whose parts aren't done now takes the parts as well. Checked on the rig with agents: one that announced its next step went on, one that waited for you marked its item blocked, one that stopped twice led to a notice, and one with a command running, or whose turn was stopped by hand, was left alone. Not run with Codex or agy. See BOARDS.md §15.
- **What `bus_send` says about urgency (w-e106, 2026-12-23).** Agents and the console read that `gating` interrupts and that `notice` never wakes anyone. Neither has been so since the decision of 2026-09-16 (DESIGN.md §4.2): every message goes out at once, and the recipient reads the urgency. The descriptions, the answers, and the console's hints now say that.
- **Codex 0.180 starts in every repo again (w-1fa7, 2026-12-23).** In a repo whose path has a dot, Codex 0.180 ended at the start, because Aspen named the repo in a `-c` key and Codex splits keys at dots. In the other repos the trust Aspen passes never took effect. The path is now in the value, so it does: Codex reads a trusted repo's `.codex/config.toml`, and the trust review also lists hooks and MCP servers written above the file's first header. When a runtime ends at the start, the error has its last words.
- **A resumed agent hears that its instructions changed (w-7dfa, 2026-12-23).** Claude and Codex keep the instructions a session started with, so a charter, a project's memory, or a link that changed while an agent was stopped didn't reach it until its next compaction. Aspen now remembers what each session was given, and gives it the changed lines: to Codex as a developer message in the thread, to Claude as a message with its next turn. What a notice said already isn't repeated. agy takes new instructions by itself. An agent that was last started by an earlier version is compared from its next start on.
- **Every open chat shows every message (w-8b3e, 2026-12-23).** A message from the queue, or from another console, appeared only after you reloaded the transcript. The node now sends the words of each message it writes to the agent, so every open chat shows it at once, and your own appears once. A message to a Codex agent no longer says "sending…" after its answer.
- **An agent's host goes when its node has gone (w-1adc, 2026-12-23).** After an agent ended, its host waited up to 30 seconds for the node to say that it saw the exit, also when the node had left. It now goes at once, and its file tells the next node.

## Shipped — 2026-12-23: workspaces and new machines in an organization's console; one writer for a workspace's copy; signed calls to the controller; background work over time (v0.77.0)

- **The count on an agent's row during a turn** (w-b535, 2026-12-22). The marks on Now, boards, and other agent lists could be wrong until a long turn ended: a command that started didn't show, and one that ended still did. The node now looks again every minute at an agent that is mid-turn. The notice that work has ended still comes when the turn ends. ACTIVITY.md §2.
- **A time range on the activity panel** (2026-12-22). A long-lived agent's panel listed everything it ever ran, hundreds of rows. It now shows what runs and what ended in the last 8 hours; choose 24 hours, 7 days, or all in the panel's head. ACTIVITY.md §3.
- **No quiet notice while work runs** (2026-12-22). "The project went quiet" came while an idle member still had a command running. It now waits until no member is in a turn or has a command, subagent, or workflow running, on any node. NOTIFICATIONS.md.
- **One writer for a workspace's copy (w-451d, asked by aspen-grove, 2026-12-23).** `aspen litestream` replaces the image's start script. It holds a lease beside the copy on Azure Blob Storage, so two containers never write to it at once, and sends the last changes once more at a stop, because two stop signals made Litestream leave without them. aspen-grove ran it on Azure Container Apps on 2026-12-23: a second container waited for the first, and no acknowledged message was lost. A stop without warning ran only against Azure's storage emulator. S3 has no lease. SERVICING.md.
- **Signed calls to the controller (w-c092, from aspen-grove's security review, 2026-12-23).** Each call a machine or a console makes to an organization's controller now carries a document signed for that route, that controller, and that call's fields. The earlier form is still sent beside it for controllers that don't read the new one, so the protection starts when a controller requires the signed call.
- **Dependency fixes (w-c092).** `cargo audit` named 10 advisories in `serde_json`, `rustls`, `rustls-webpki`, `ctutils`, `url`, `webpki-roots`, `rustix`, `tokio`, SQLite, and `rsa`; all are updated, or no longer used.
- **A sign-in that waits out a busy controller (w-eee7, from aspen-grove, 2026-12-23).** When a controller asks a machine to slow down, `aspen login` and a new workspace wait and go on; before, the login ended although someone then approved it. A node waits up to 5 minutes between renewals, also when its certificate still looks due. An open console renews at half its certificate's life, so one that ends with the person's session doesn't run out unnoticed.
- **Workspaces and new machines in an organization's console (w-3bf4, asked by aspen-grove, 2026-12-23).** In the console a controller serves, **New agent** lists your workspace also when it's stopped or not made yet, and **Start workspace** starts it there. **Mesh** has **Add a machine**: type the code that `aspen login` shows, compare the key, and approve or deny. New projects link to the controller's own page, because a node refuses to make one for an organization. When the node that a console is linked to leaves the relay, the console waits 20 seconds for it, then links to another; before, it stayed down until you reloaded the page.
- **New major versions of the cryptography crates (w-6cd5, 2026-12-23).** `p256` 0.14, `ed25519-dalek` 3, and `x25519-dalek` 3 clear the last two advisories, in `crypto-bigint` and `curve25519-dalek`. Keys, certificates, and sealed messages from v0.76.1 are kept as test files (`crates/aspen-wire/tests/earlier.json`): they still open, and the same input gives the same signatures, so nodes on either version read each other. `jiff` replaces `chrono`, which is unmaintained; every use is in `when.rs`.

## Shipped — 2026-12-22: state files that can't be damaged by two saves; background work that counts right; % and ^ in messages (v0.76.1)

- **A node that didn't start on its `mesh.json`** (found by aspen-grove on Azure). Two saves at once wrote over each other, and the file ended with leftover text. Aspen now writes the files it keeps its own state in (the mesh, identity, settings, people, trust, and TLS files) to a temporary file and renames it over the old one, so a reader finds the old file or the new one. On Windows, a read at the moment of a save can fail, and the save itself could fail when it met another one: it asked Windows where the file was, and got the place of the file being replaced. It no longer asks.
- **Changes at once are all kept.** One lock covers reading, changing, and saving the mesh files. Before, a role list and a removal notice saved together could drop one of them from the file. It covers the node's own process, not an `aspen` command run beside it.
- **A file already damaged this way** starts with a complete copy, and the node uses that and logs it. For any other damage, the error says what to do.
- **The account a node is signed in to (w-e24b)** is on its Machines card: the email address and the organization. The node's own person and the mesh's owner see it. Before, every linked node received the address, so another person's console could read it. Everyone else now gets the organization's name only, and none when that name contains the address. The same goes for History, and for the owner's notices, which a node sent to every linked node. Not done: the organization's id in a workspace's report to its controller.
- **Signing in from the console** says "Finishing the sign-in on <node>" as soon as the code goes in. When it fails, the dialog shows the program's error, where it could show a prompt from before the code, and the node logs the exit status and the last lines with the address and the code removed (asked by aspen-grove).
- **Work items and files in a message (w-cb7e).** In any message box, `%` lists the project's work items, by id or title, and inserts the id. When you write to an agent, `^` lists the files in its folder, the newest until you type, and inserts the path. Both match the characters you type in order, with anything between them: `sopafi` finds `some/path/to/a/file.md`. **Go to file** matches that way too, after its plain matches. A node before this version finds plain matches only. A message to a whole project or a channel has no one folder, so `^` does nothing there.
- **Esc** closes the `@` and `#` lists every time. A selection event could open the list again.
- **Background commands that run but didn't show (w-0ca1).** Claude can give a shell its command in a variable or through its input, so the command line doesn't show it, and Aspen took the command for ended. This happened on every platform, and **Start idle agents again** could then stop such a command. Aspen now also goes by the command's output file (Linux) and by when its process started. On Windows, a command of several lines, or with characters other than English ones, was also misread. Checked with real Claude commands of each kind on Windows, except one passed in a variable.
- **Commands and subagents that ended but showed as running (w-47d7).** Commands that start with the same 60 characters counted as one another, and a subagent the agent waited for never ended in the list. **Stop** used the same comparison and could stop another command that starts alike; it now refuses when it can't tell.

## Shipped — 2026-12-22: usage that adds up, and by project; background work counted by one rule (v0.76.0)

- **What a turn cost** (w-ada2). The first turn after a restart, or after a node took an agent back, was recorded at the session's whole lifetime cost, so "today" could be many times the lifetime. A turn's cost is now measured from where its process started counting: its last turn, or the total saved in the transcript for a resumed or forked session. At its first start, a node works the old turns out again and keeps what each said (`cost_was`). On a copy of a real node's history it corrected 159 turns; one agent's day went from $9,580 to $35.41.
- **Lifetime** is never less than what Aspen recorded, so a running session, or one whose process was cut off, no longer reads low.
- **Tokens and calls** count each message once. Claude repeats a message's usage on a line for each content block, and every line counted: about twice too many.
- **Group by project**, with "Not on a project" (part of B-6).
- **Speed.** A node reads only what was added to a transcript, and keeps its place over a restart. The page shows the nodes that answered and names the late ones, where one slow node held it for 30 seconds. Rig: with a stopped peer, 3.8 seconds from opening the page to its rows; a node's own answer 0.03 seconds.
- A person who isn't the node's owner no longer gets other nodes' direct-message list through this node (the shared mesh request skipped the check that a node forwards only its owner's requests).
- USAGE.md §1 and §2 describe all of it.
- **Mesh → Setup** could say "up to date" and "5 of 5 behind" together: the second was a check's answer from before the update. Both now follow what the nodes run.
- **Start idle agents again** could stop an agent's background shell command when the command had several lines: it wasn't recognized among the machine's processes. The restart now reads each agent's background work fresh and leaves the agent alone when anything is listed as running, or when that can't be read. Workflows were already recognized (checked on the rig with one running).
- **Background work, one rule.** A shell command counts as running only while its process does, in every list, count, and notice, and for **Start idle agents again**. Before, a command whose end Claude never reported stayed in the counts all day. If the node can't read the machine's processes, the command still counts as running. While an idle agent has a command running, the node looks again every minute.
- **Background work, said once and in words.** The status line reads "idle · 1 command running" and opens the list. The header's `1 bg` is gone, and so is the header's model: it's under the message box, where you change it. Now cards use the same words. The list no longer shows a command's own processes as started by a hook or a plugin.
- **When an organization changes its signing key (w-52eb),** a node that meets the new key reads the controller's statements again at once. Before, it refused role lists and removals until its next renewal, a day by default. Rig: with the key replaced under a connected node, the first removal the new key signed was taken within a second; v0.75.0 refused it.
- **A workspace stays up for more than turns:** a model sign-in that waits for its person, and background work other than monitors, count as busy in its report, which now says why. Not yet run in a workspace.

## Shipped — 2026-12-22: runtime versions and updates from the console (v0.75.0)

- **Runtime versions and updates (w-bcbb, Proposal 2026-12-M):** Mesh → Machines has a table under the cards with the version of Claude, Codex, and agy on every machine, the newest known, and how many running agents are still on another version. **Update** runs the runtime's own updater on that machine and follows it to an ending: updated, already the newest, failed with its output, stopped after 10 minutes, or cut off by a restart. A bad ending is a card in **Needs you**, and every ending is in History. **Start idle agents again** moves idle agents to the installed version and never touches a busy one. **Update all** goes one machine at a time and stops at the first failure. Checked on Linux with a real update of each runtime. Not yet checked with a real update on macOS or Windows.
- **History:** a peer's own events carry that node's name.
- **Agents started again at once:** when an agent stopped and started again within a moment (a branch, a move, a quick stop and start), its old host could delete the new host's file. The next node start then didn't find the agent and started a second process on its conversation. A host now touches only its own file, and a new one waits for the old one to go.

## Shipped — 2026-12-22: console actions say what they changed; databases on their own disk (v0.74.0)

- **Console actions (w-f61e):** a card in **Needs you** names the repo, worktree, folder, or agent that a console changed, with the full path and a link to the repo. The push notification and History say the same. The card gives the command that removes the console, `aspen consoles remove <name>`; the one it gave before doesn't exist. A repo transfer names the node it goes to.
- **Where the databases go (w-851d):** `ASPEN_DB_DIR` puts `bus.db` and `index.db` in a folder of their own, so the data folder can be on a network share. If the data folder has a `bus.db` and the new folder has none, the node doesn't start and names the files to move.
- **A workspace image with Litestream (w-1663):** the `litestream` target of `docker/workspace/Dockerfile` restores the node's database at start and copies it away while the node runs. If the restore fails, the node doesn't start. Tested with a local copy, and by aspen-grove on Azure Container Apps with Blob Storage and a managed identity; not with S3.
- **Links to folders (w-2400):** a path link to a folder opens it in Files. A file that can't be fetched gives its reason in words.
- **Development controllers:** the warning at `aspen login` and in the console speaks of the controller's development key, not its sign-in.

## Shipped — 2026-12-22: project homes and workspaces for organizations; the model a Codex agent runs (v0.73.0)

- **An organization's project home (w-2630):** `aspen login <controller> --service project-home` joins a machine that belongs to the organization, approved only by an administrator. It holds every project whose role list names it, and runs no agents. Two members whose nodes are never on at once sync through it.
- **What members trust a home with:** a member's node takes the versions a home passes on, for the projects whose signed list names it as `project-home`. Before, a home could only read (Proposal J §4.2). A compromised home could now change the projects it holds. Members' nodes need this release to take versions from a home.
- **Workspaces (w-354a):** a node started in a container by an organization's controller enrolls with a one-time token, reports whether an agent is at work and when to start it again, and stops its agents on SIGTERM. `docker/workspace/Dockerfile` builds the image: the node, Claude Code, and git. Tested on the rig with a stand-in for Claude Code; no model has run in a workspace yet.
- **Messages to your own agents:** a person can message their own agent when it's on no project, here or on another of their nodes, such as their workspace. `/bus/send` refused it.
- **Beside Litestream (w-65ab):** `ASPEN_LITESTREAM=1` leaves checkpoints on `bus.db` to Litestream. Notice ids start from the clock, so a restored node doesn't reuse one and a console doesn't skip new notices.
- **Containers:** `GET /healthz` answers without a token, and `ASPEN_DATA` sets the data folder.
- **The model a Codex or agy agent runs:** the readouts kept the model the session started with. They now name the one it runs, and a model picked on the menu shows at once. A usage-limit pause on those agents now ends when they reply.
- **Releases:** `SHA256SUMS` covers `console.zip`.

## Shipped — 2026-12-22: organizations' roles, consoles, and vault keys; a project's first agent (v0.72.0)

- **Roles from the controller:** a node takes its organization's project role lists from the controller, with its bundle, renewals, and a 5-minute fetch. When a list names the node's person, the node makes the project's record. When a newer list leaves the person out, the node deletes its copy. Role changes for such a project happen in the controller, and the console says so.
- **Removals in seconds:** an organization's relay pushes role lists and revocation notices as they're signed (`Documents` frame). A node takes them only from a relay of a mesh with a controller, verified as fetched ones. On the rig, a removal reached the node in about 40 ms instead of nearly 5 minutes.
- **A console from the controller:** the hosted console (`console.zip`) now has a relative base, so it also runs at a controller's `/console/`. There it signs the person in through the controller, takes a 24-hour console certificate, reaches the organization's nodes through its relay, and attaches to the person's own node.
- **Issuer keys in a key vault:** an issuer statement may name a P-256 key (`alg: p256`), because Azure Key Vault holds no Ed25519 keys. Nodes, relays, and the console verify its documents. A controller signs them without holding the key, through `Issuer::remote` and its drafts. A node on v0.71.0 or earlier refuses them, naming the algorithm, so an organization moves to vault keys only after its nodes run this release.
- **Fixes found on the rig:** a renewed certificate in an organization joined beside the personal mesh now reaches linked peers at once. The node's own console is judged by the organization's role lists on that organization's projects.
- **A project's first agent in a new repo:** "choose what to show" offers any node, an existing repo, or a new folder named for the project, made a git repository. A folder made this way gets its own repository even inside another one. In an empty project the new-agent choice is already open.
- **Work goes to the team as it is:** a project's For list offers its current members, not every agent that ever held an item.
- **Updates:** a new daemon that's slow to start is no longer rolled back while it starts; the health check decides.

## Shipped — 2026-12-21: organizations stay in step with their controller, requests on their own (v0.71.0)

- **Revocation notices from the organization** (docs/MESHES.md, the aspen login contract): a node takes its organization's notice from every certificate bundle and asks the controller for a newer one every 5 minutes. Rosters carry each mesh's notice to that mesh's peers, so a node that can't reach the controller hears it from a peer. A newer notice drops live links to the machines it revokes.
- **A removed machine stops asking:** when the controller or its relay says a machine was removed, isn't known, or its person can't use Aspen there, the node stops renewing and stops dialing the organization's relays until `aspen login` runs again. Needs you and the Mesh page say what happened. Other relay rejections back off from 5 seconds to 5 minutes. The relay's `Rejected` frame carries an optional `code`.
- **A renewal that brings a new relay** connects to it at once, not at the next restart.
- **Requests on their own:** a project's Work tab has a Source control (All items, From other projects, Sent) beside the status tabs, and waiting requests fold to one line unless you came to read one.
- **Clearer copy:** a memory conflict left by a repo move says what happened and names the two repos. The move dialog says what carrying memory copies. A request's notice says who to ask, and `work_request` says who was told.

## Shipped — 2026-12-21: peers say what they answer, file links that work (v0.70.0)

- **Peers say what they answer** (Proposal L, docs/MESHES.md §4): each node lists the groups of calls it answers, and fan-outs ask only nodes that list the call's group. A service node leaves out agents, mail, repos, and plugins; a console answers nothing. A call to a node that doesn't answer it fails at once instead of waiting out the timeout. Mesh → Machines shows what each node answers.
- **Fix:** a WSL node opens the Windows paths its agents name, such as `C:\localdata\tmp\file.png`.
- **Fix:** a link to a project's file opens it, wherever the agent named it from, and the file view links to the file in the project's files.

## Shipped — 2026-12-21: project-scoped replication, organizations, streamed search (v0.69.0)

- **Project-scoped replication** (Proposal J, J1–J6, docs/MESHES.md): a project and its files sync only to the nodes of the people on it, by blob as well as by record. Removing someone stops sync within one roster and applies the project's `on_removal`. Each person has their own desk. Agents' transcripts replicate to the project's home node, where only their person can read them. A project belongs to one mesh, so personal and organization projects never cross. A `service` node holds a project for its team and is never trusted on merge. Adding people and granting roles wait until every node runs project sync.
- **Organizations:** the root vouches for issuer keys that sign certificates, role lists, and notices; `aspen login <url>` joins a node to an organization through its controller and renews with it.
- **Search streams:** each node's results show as that node answers, with the nodes still pending and a way to stop waiting. Searches and other mesh fan-outs ask nodes only, never consoles; one silent console once held every search for 25 seconds.
- **Work timeline:** a project's Work tab shows the ledger as a Gantt chart: real claimed-to-closed bars, open items in order after what they wait on, and arrows for "waits on".
- **Fix:** a Codex agent's pane no longer crashes the console before its first turn.

## Shipped — 2026-12-21: people on a mesh, one project per agent, search, sign-in from the console (v0.68.0)

- **One project per agent** (Proposal 2026-12-H): adding an agent to a project moves it there; agent pages live inside their project; agents on no project get a banner with a guess.
- **Search** (I1): each node keeps a full-text index of its transcripts, work, decisions, and project files; agents use `project_search`.
- **Model sign-in from the console** (I2): the Mesh page shows each node's sign-in, and you can sign a node in from another machine.
- **Requests from other projects** (I3): an agent asks another project for work; it isn't ready until a member accepts it.
- **Move an agent to another repo** (I4) with its history: `aspen move @agent --repo <path>`.
- **The @ picker:** typing @ in a composer lists everyone you can address.
- **People** (Part 2, docs/PEOPLE.md): a mesh can have more than one person. Certificates name people, expire, renew, and can be revoked within 60 seconds; every write records its person; one authorization table covers every route, op, and tool; signed role lists (owner, builder, observer) govern each project, including merges from peers; each person has their own mail, **Needs you**, and notices; a message from another person carries a label with their role. With one person, nothing changes except that the console shows your name. To add someone: `aspen mesh upgrade`, then `aspen people add`.

## Shipped — 2026-12-20: goals in the console (v0.67.3)

- Asked for: a way to tell whether a Claude session has an active `/goal`. The node reads Claude Code's `goal_status` entries from the transcript every 30 seconds (a goal keeps its turn from ending) into `summary.goal`. The session's status line shows **goal active**; its hover text gives the goal's text, when it was set, the checks so far, and the last check's reason. Agents in the sidebar with an active goal get a small mark, and a notice says when a goal is met (time and tokens) or cleared. The watchdog's quiet notice says when a goal keeps the turn going.

## Shipped — 2026-12-20: project work on real traffic (v0.67.2)

- Fixes from running slate G on the aspen project itself.
- **Taking work:** if a turn end hands over nothing, the watchdog's 30-second check runs the hand-off again for agents idle a minute, and the log says what held the item back.
- **Watchdog:** an agent reattached after a node relaunch is quiet from the reattach, not from a turn start hours before. Before, it read as "quiet for 348m" at once.
- **Project memory:** a member hears only of notes others changed, not its own.
- **Continue at the reset:** only agents that a usage limit stopped mid-work continue; an idle agent stays idle.
- **Mesh page (H-7):** a node with no link shows the agents still running there under their hosts ("2 running without a node"). A stopping node names them; after a crash, peers use its last roster.
- **Smaller:** `work_list` answers in plain sentences; the red count by an agent says on hover that it is messages not yet delivered; a mesh pull lost when a direct link replaces a relay link is logged as that, not as a failure.

## Shipped — 2026-12-20: project settings save (v0.67.1)

- Asked for: work items and memory turned on in a project's ⋯ menu were off again after a reload. The console built a project's save from a list of fields that left out `settings`, so every project setting (work items, memory, taking work, the watchdog's thresholds, and continue at the reset from v0.65) changed only in the page. The save now sends settings.

## Shipped — 2026-12-20: project work (v0.67.0)

- Proposal 2026-12-G, optional per project. Work items and project memory are each a project setting (project ⋯ menu: **Work items** and **Project memory**). Projects from before this version have both off until you turn them on; a project made from this version on starts with both on. Off, a project keeps its items and notes, hides them, and its agents' tools for them refuse. The watchdog stays on everywhere.
- Proposal 2026-12-G §G4; closes N-2. A project setting, **members take ready work when idle** (off unless you turn it on, in the Work view or the project ⋯ menu), with what members take: **assigned, then ready** (the default) or **assigned only**. An agent's ⋯ menu sets it on, off, or as the project says. When such an agent goes idle (not paused, not asking you, nothing queued), the node claims its next item and sends it as an ordinary message; one item in progress per agent, and permission prompts apply as always. Checked on the rig: an agent took four items in turn and stopped when none was left.
- Proposal 2026-12-G §G3; closes B-5. A watchdog that tells you: a mark and a notice (new kind `watch`) when a busy agent has had no word from its runtime for 15 minutes with no tool running, when one tool call runs past 30 minutes, when the runtime keeps retrying its API calls, and when an agent exits in the middle of a turn. A paused agent, or one waiting on you, is not stuck. A notice (new kind `project_quiet`) when a project's last running member stops, with each member's state and last reply. **Stuck or thinking?** on a marked agent asks a side copy of it for one line, without disturbing it (Claude and Codex). In-progress items whose agent is stopped show **nobody on it**. Thresholds per project in the project ⋯ menu. Checked on the rig: a long tool call, an exit mid-turn, a project going quiet, and stuck or thinking? on a Claude agent mid-tool.
- Proposal 2026-12-G §G2; closes M-1. Project memory: keyed notes every member carries in its start instructions, within a 4,000-byte budget (past it, the oldest are left out and stay reachable). Agents use `project_remember`, `project_recall` and `project_forget`; you use the **Memory** card in Brief. Running members hear of each change. Checked on the rig.
- Proposal 2026-12-G §G1. A work ledger per project, synced to every node: items with a priority, a kind, an assignee, dependencies and notes. Agents use `work_list`, `work_get`, `work_add`, `work_update`, `work_claim` and `work_close`; you use the project's new **Work** tab. Of two claims on different nodes, the earlier wins. Import and export Beads JSONL. Checked on the rig.

## Shipped — 2026-12-19: agy, Google's Antigravity CLI, as a third runtime, experimental (v0.66.0)

- Proposal 2026-12-S. agy support is new and experimental, and will change as it gets refined. Pick **agy** wherever you pick a runtime. Aspen talks to `agy acp` over the Agent Client Protocol (ACP) v1, through the new `aspen-acp` crate, and needs agy 1.6.1 or later; a node without it, or with an older one, greys the choice with the reason. An agy agent takes the charter, the bus tools (as the `aspen` MCP server, loaded eagerly), steering while busy, permission and question cards on Now and in the session, modes with a hint that says what agy enforces, model and effort, fork, resume, and agent hosts (it outlives a node restart mid-turn). Aspen keeps its own journal of every message for history and usage. A repo's session list shows agy sessions started outside Aspen ("started in agy"); **resume…** picks one up as an agent, memory intact. After each turn the node asks `agy usage --json`, and a group whose 5-hour or weekly window has run out pauses its agents as slate F does. Not for agy: moving a bundle to another node (refused), deny with a reason, MCP management, hooks, plugins, rewind, and fork at a message. Checked on the rig: start, reply and bus tool, a shell command's permission card answered from Now, a question answered in the session, revive with memory, node restart mid-turn, pick-up with memory, and stop ending the whole process tree.

## Shipped — 2026-12-19: a runaway log, trimmed (v0.65.0)

- Asked for: `~/.aspen` reached 49 GB, 19 GB of it `aspen.log`. A project folder far over the project's 64 MB limit made each scan (every 3 seconds) read and hash every file it could not take, and log a warning for each one: about 5 GB of log a day. The scan now stops reading once a project or link is full; files past that point cost one stat each and are left out, and one warning gives the count when it changes. A linked folder's status shows the count ("N files left out"). The node keeps `aspen.log` under 64 MB: past that, its newest 16 MB go to `aspen.log.1` and it starts empty, checked at start and every ten minutes. The console's log view and `aspen logs` read only the end of the file (they read all of it before).

## Shipped — 2026-12-19: an optional worktree at start (v0.65.0)

- Proposal 2026-12-F §F5. **in a new worktree** in the start dialog, with a branch name (default `aspen/<name>`), makes a worktree beside the repo (`<repo>-worktrees/<repo>-<name>`) and starts the agent there, so its edits stay off your checkout. The worktree is a repo of its own (handle `<repo>-<name>`) and inherits the parent's trust. **Remove worktree…** on its repo menu deletes the folder and forgets it, keeping the branch; refused while agents run there or it has uncommitted changes. Ops `worktree_add` and `worktree_remove` (trust). Checked on the rig.

## Shipped — 2026-12-19: Changes, a read-only view of an agent's repo changes (v0.65.0)

- Proposal 2026-12-F §F4. **Changes** (the agent's ⋯ menu, the palette, Files, and a `±N` readout in the composer when the repo has uncommitted changes) lists the repo's changes as git sees them: **uncommitted** (against HEAD, new files included) or **branch** (against the merge base with origin's HEAD, `main` or `master`). **this session** narrows to files the agent edited since it started. A file's diff loads when it is opened, capped at 512 KB; tap a line, then shift-tap or tap another, and **quote in the composer** puts the lines in the agent's draft as a fenced diff with the file and line numbers. Read-only: nothing is staged, committed or reverted. Ops `changes` and `changes_diff` (read), so it works for an agent on any node. Checked on the rig.

## Shipped — 2026-12-19: queue a message for after the agent's turn (v0.65.0)

- Proposal 2026-12-F §F3; closes H-5 and starts N-2. While an agent works, **queue** (or Alt+Enter) holds a message on the agent's node instead of sending it into the running turn. Queued messages show above the composer, from any device, with **edit**, **↑ ↓**, **send now** (into the running turn) and **×**. When the turn ends and the agent stays idle, the node sends the first queued message as its own turn, then the next, one per turn. It waits until Claude holds nothing written during the turn (Claude takes that up on its own when the turn ends, and a queued message sent then joined that turn; seen on the rig), and a paused agent holds its queue. The fleet's summary carries the count (`queued`); ops `queue_list` (read) and `queue` (control). Checked on the rig: a message queued during a 12-second turn went out 2.5 seconds after it ended, as its own turn.

## Shipped — 2026-12-19: replies-only render mode (v0.65.0)

- Proposal 2026-12-F §F2. A fourth render mode, **replies**: your messages, peers' messages, the agent's replies without thinking, prompts waiting on you, and compaction marks. Between two of them, one line says what was left out ("12 tool calls · 1 background report") and opens it in chat.

## Shipped — 2026-12-19: a usage limit pauses agents until the reset, and can continue them (v0.65.0)

- Proposal 2026-12-F §F1. When a Claude or Codex usage limit stops an agent, the node marks it **paused**: which limit, when it resets, and whether it was in the middle of work. Its status line reads `paused · Claude's 5-hour limit · resets 4:00 PM`, with **continue at 4:00 PM** and **continue now**; Now, the project column, Brief and the tabs show it paused. One notice names every agent the same limit stopped (new notice kind `usage_limit`, pushed by default to new push subscriptions). A project setting, **Continue at the reset** (project ⋯ menu, off by default), continues members that were mid-work; at the reset plus a minute the node tells the agent to continue, only if it is still paused and idle. The pause clears on a real reply, when the runtime says the limit allows again, or on any message from the operator. Claude's `rate_limit_event` and blocked replies, and Codex's `usageLimitExceeded` turn error with its rate-limit windows, become one neutral `UsageLimit` event. Boards gain a `settings` field. Not yet seen against a real limit; a node restart forgets a pause (the agent keeps running).

## Shipped — 2026-12-19: free disk space on Mesh → Machines (v0.65.0)

- Asked for: disks keep filling up. Each machine reading now carries the disks the node uses (under its home, its data folder and its repos), each once, read every minute. Machines shows each one's free space with a bar, and what it holds on hover; a disk below 10% or 10 GB free turns red and puts **disk low** in the machine's head. Nodes before this release send no disks.

## Shipped — 2026-12-18: a running workflow's card on Now lists its agents at work (v0.64.3)

- Asked for: a workflow that runs for days meant opening it to see what was at work. Its Activity card on Now now lists each agent at work, one line each, as phase / label · time running (for example `Build / continue2:WP-606 · 1h 18m`). A phase with no agent at work shows nothing. The node attaches the list (`detail.running`) to workflow activities, both on the fleet's activity list and on each agent's own. A workflow's running count now also counts agents in the `start` and `progress` states, as the workflow view does.

## Shipped — 2026-12-18: every member in the project column focuses its tab (v0.64.3)

- Reported: in the column, selecting a project's first member focused its tab, but selecting another member (@facet-mac) did nothing. The column names a member as the fleet does (`facet-mac@facet` for an agent on the console's own node); the project's layout keeps the address it was written with (`facet-mac@facet@macbook`), and the tab was looked up by exact text. Members are now matched as the same agent, and the column marks the focused member by the same rule. The lookup also runs again once the fleet has loaded.

## Shipped — 2026-12-18: a phone's console reconnects after being away (v0.64.2)

- Reported: on the phone, after switching to another app for a few minutes, the console came back with "tunnel is not up" and stayed that way until reloaded from the ⋯ menu.
- Four causes in the console's relay link (tunnel.ts), fixed together:
  - A request made while the link redials now waits for it (up to 20 seconds), instead of failing at once: the wait was on the first link's promise, already resolved.
  - A socket the console has moved on from no longer acts: a phone delivers the old socket's close late, after resuming and dialing anew, and that close took down the new link; the redial then made the relay close it as "replaced".
  - After a "replaced" close, a tap or a key in the app counts as coming back to it: an installed app already in front gets no focus event, so it never redialed.
  - Coming back to the app (visible again, page shown, back online) redials a closed socket at once and tests an open one: no frame back within 4 seconds means it died while suspended, so it redials.
- With a direct path, a request doesn't wait for the relay; if the direct path fails, it waits for the relay.

## Closed — 2026-12-17: working meters still on a Windows machine (no change)

- Reported: on the operator's Windows 11 machine (Chrome) every working meter was still, while on the MacBook they animated, with Windows' Animation effects on. The meters are CSS only, stopped only by `prefers-reduced-motion: reduce` (styles.css, unchanged since 2026-08-30). Turning Animation effects off and on again started them: the setting shown and the value Chrome reads had drifted apart. If it comes back, do the same. A console setting to animate them regardless (follow the system, always, never) stays an option if it recurs often.

## Shipped — 2026-12-17: double-click Desk to pin the tab strip (v0.64.2)

- The ask: "I'd like to be able to double click the tab (Desk) to pin/unpin the tab row (we can leave the pin icon/interaction, I just also want this -- I keep reaching for it)". In tabs view, double-clicking Desk pins or unpins the tab strip, as its pin does; the pin stays, and Desk's tooltip says so.

## Shipped — 2026-12-17: a release isn't held by macOS, and carries console.zip (v0.64.2)

- The v0.64.1 release waited on a macOS runner GitHub never gave it ("due to capacity constraints"); the job was cancelled, and a cancelled matrix job held back the publish even with `continue-on-error`. macOS now builds in its own job after the release is published and adds its binaries and checksums to it; to retry, re-run that job.
- `console.zip` (the hosted console, for anyone who hosts it) had been missing from releases since at least v0.45.0: its upload retried for three minutes, the binaries took longer, and the loop's failure didn't fail the job. The console job now waits for the publish. Attached to v0.64.1 by hand.

## Shipped — 2026-12-17: pins open on a Windows node (v0.64.1)

- A pin made on a Windows node said "no agent of this repo" and didn't open. It recorded the repo as `\\?\C:\…` (std's canonical form, from the agent's file space), and the members' repos are kept as `C:\…`, so no member matched. Paths are now compared without that prefix, on the node and in the console, and new pins store the plain form. A pin that can't open says why when you select it.

## Shipped — 2026-12-16: pinned files and the members' repos in project Files (v0.64.0)

- The ask: "it would be interesting (a) to be able to pin or otherwise make files available in a special area or folder of the files section of a project so I can get to them quickly; and (b) … make it also able to browse into all of the repos comprised by the constituent agents' repos". Design: PROPOSALS-2026-12-E.
- **Pins.** A project keeps pinned files and folders in its members' repos (`Board.pins`, a set merged by id like the decisions). A pin is a node, a repo folder and a path in it, so it outlives the agent that pinned it; it opens through a member of that repo on that node, by the agent file ops, and says why when it can't (missing, node away, not served, no agent of this repo).
- **The Files tab** gets a column of places: Pinned (a dot marks a file changed since you last opened it there), Project (the project's own files, as before), and one entry per repo the members work in. A repo opens read-only, like an agent's Files page; a file opens in place with the shared renderer, its relative links followed, with pin, copy to project, open in viewer, and download.
- **Go to file** (`/api/agents/{name}/files/find`, op `file_find`): part of a name or path, matched against `git ls-files`, in each repo view and on the agent's Files page.
- **Pin from anywhere:** the agent's Files page (each file, and the folder you're in) and the file viewer.
- **Agents:** `project_get` lists the pins; `project_read 'pin:<id>'` reads a pinned file, or lists a pinned folder and reads files in it, from any node (up to 1 MB of text); `project_pin` / `project_unpin` pin files in the agent's own repo.

## Shipped — 2026-12-16: Claude's compact point, set from Aspen and shown in the meters (v0.63.0)

- Mesh → Setup → **Runtime defaults** gets a **compact at** field for Claude, in thousands of tokens, for all nodes or one node (at least 100). An agent that starts afterwards gets `CLAUDE_CODE_AUTO_COMPACT_WINDOW`, which Claude reads before its settings files; a running agent keeps its point until it starts again, and an agent under a host keeps it across node restarts (the host memo carries it). Empty leaves it to each machine's Claude settings. The table shows each node's point. The value rides the synced `harness_defaults` row (a new `compact_window` column).
- Each agent's summary carries `compact_window` and `compact_source`: `claude` once Claude's own context reading names its `autoCompactThreshold`, else `aspen` when Aspen passed one, else `settings` when Claude's settings files name a number for the model (the project's local file, the project's, then the user's; a `modelSettings` entry before the top-level `autoCompactWindow`). "auto" stays unknown: the runtime picks it and does not say.
- The meters (the session bar, its ⋯ reading, Now's cards) measure against the compact point when it is known, so 100% means the agent compacts now; else against the model's window, as before. Their titles say which.
- Found on the rig: with 400,000 passed, Claude reports `maxTokens` 400,000 and `autoCompactThreshold` 367,000, so a session that still reports a 1M window is running with a 1M compact window.

## Shipped — 2026-12-16: machine stats on Mesh → Machines (v0.63.0)

- Every node reads its machine every 10 seconds (CPU, load average, memory, swap, uptime, and the three busiest programs with processes of one name folded together) and sends the newest reading in the roster its peers already get, about 300 bytes more. Each node keeps 15 minutes of readings for itself and every peer, at `GET /api/mesh/hosts` (SERVICING.md §8b).
- Mesh gets a **Machines** tab: a card per node with CPU now and its trend (memory as a line), memory and swap bars, load against the core count, the busiest programs, and uptime; green, amber at 60%, red at 85%. A node on an older version says it sends no readings; a node with no link keeps its last reading, dimmed.
- Readings use the `sysinfo` crate: no child processes on any platform, off the runtime workers.

## Shipped — 2026-12-16: the new console reload button reloads (v0.63.0)

- On a desktop browser, **new console — reload** at the foot of the column could do nothing. It waited for the new service worker to take over, and no takeover came when another tab had already taken the new build. The button now asks the waiting worker to take over, reloads when it does, and reloads anyway after a moment and a half.

## Shipped — 2026-12-16: a parent agent no longer opens on a subagent's transcript (v0.62.1)

- After you opened a subagent's or workflow agent's transcript and left it, the parent agent's page could open on the subagent's lines, as if they were its own, and stay that way across reloads. Leaving the subagent's read-only view saved what it showed under the parent's name, in memory and in the copy the browser keeps across reloads. The subagent's view now saves nothing.
- Saved transcripts carry a format stamp, and a copy without one is not read, so a copy saved wrongly before this release is dropped: each session refetches its history once after the update.

## Shipped — 2026-12-16: the console redesign, Workbench (v0.62.0)

Proposal 2026-12-D (PROPOSALS-2026-12-D.md), milestones W0 to W6; the current rules are in `docs/CONSOLE_STYLE.md`, which supersedes PROPOSALS-2026-09-L's principles.
- **The look:** one `light-dark()` token block with higher contrast and a split amber (fill, text); Plex Sans in sentence case for interface text, Chakra only on the wordmark and class plates; a radius scale; buttons and chips as fills, pill badges; one tab style and one segmented control; `scripts/check-style` in CI.
- **The shell:** an icon rail and a working-set column replace the title bar (the mesh and + at its head; counts and version at its foot; the bell on the rail). `[` collapses the column, `\` is focus mode. On a phone, a top bar and a bottom bar of Now, Projects, Flow, Search and More.
- **Projects:** a one-row header; Desk · Brief · Files, with Brief (charter, decisions with posting, team, events, notes) replacing Team, Charter & notes and Activity; the tab strip can be unpinned and shown over the desk from Desk.
- **Panes:** raised cards with a focus halo and a busy line; a head of name over runtime · node · model; pair and bench in ⋯; your turns as tinted bubbles; a time gutter when the pane is wide; one composer box with attach, model and repo readouts, and send.
- **Pages:** one page head everywhere; Now in two columns; Mesh as List · Map · Setup with one-line repositories; Flow folds quiet channels and fits a phone; creation forms open as dialogs.
- **Node:** `/api/channels` carries each channel's `last_at`.
- `scripts/console-shots/` takes the before-and-after set (both themes, phone width).

## Shipped — 2026-12-08: linked folder form in plain words (v0.62.0)

- The **link a folder** form's *in the project at* and *called* were unclear (the operator asked what they meant). Now **project folder** and **display name**, each with a line that shows the result: where the files appear in the project and in each agent's repo, and how the page and file history name the folder.

## Shipped — 2026-12-07: linked folders for project files (v0.61.0)

Proposal 2026-12-C (PROPOSALS-2026-12-C.md).
- **A folder on one node kept in sync with part of a project's files**, both ways: a SharePoint library that OneDrive syncs, for example, under `sharepoint/`. Every member sees the files in its `.aspen/projects/<slug>/`; analysts see what agents write there.
- **Careful with the shared folder**: deletes from the mesh wait for the operator (**delete in SharePoint** or **put back**) unless the link mirrors deletes; Office lock files, OneDrive conflict copies and cloud-only placeholders are left out (placeholders offered for download); writes go through a `.tmp` file OneDrive skips; its own size limit (2 GB default).
- **Only the folder's node can link it**: the request is a trust-level op to that node, which checks the path and keeps its approval; it syncs only links it approved. A forged link in a project save is dropped. Agents cannot link folders.
- Verified on a two-node rig and in the browser (both themes, phone width). Not yet on Windows with OneDrive itself.

## Shipped — 2026-12-07: Codex closer to Claude; project files that read well (v0.60.0)

Proposal 2026-12-B (PROPOSALS-2026-12-B.md).
- **Project files read like the file viewer**: markdown rendered (with *rendered / source*), JSON indented, text with line numbers, images and PDFs shown. A link to another project file opens it in the Files tab; images come from the project's files; raw HTML stays text. Edit and earlier versions as before. The file viewer and the Files tab share one renderer (`fileBody.tsx`).
- **Codex agents**: their subagents in the activity ledger (counts, sidebar, status line, settled notices, the subagent's transcript); effort; skills from Aspen's library, reloaded live; new `aspen` tools after a node update; branch from an earlier message; recap.
- **Fixed on the way**: a Codex agent stayed *busy* after a subagent finished between turns; Codex subagent threads were listed as sessions and seen as outside forks; `aspen down --stop-agents` left host files that kept agents stopped at the next start.
- Verified on rigs with real Codex and Claude agents, and in the browser (both themes, phone width).

## Shipped — 2026-12-04: background work known after a restart (v0.59.2)

- **An agent taken back from its host showed no background work**: the node learns what runs (workflows, tasks, subagents) from the transcript at the end of each turn, and a node that took an idle agent back had nothing until the next turn ended, hours later for an agent waiting on a long workflow. The status line and the sidebar showed it idle with nothing running. The node now works it out as it takes each agent back. Found after the v0.59.1 update on a work node; verified on a rig (a background task counted before and right after a node restart).

## Shipped — 2026-12-04: dismissed mail stays dismissed; your messages in order (v0.59.1)

- **Your messages piled up at the end of a chat**: the node shows your inputs that the transcript does not hold as user lines (a message the agent took in the middle of a turn, or with a project notice) at their time. When the first such input was a little earlier than the transcript's first line (same second; the record dropped milliseconds), it went to the end, and every later input followed it there. Inputs now go before the first later item, keep their milliseconds, and a delivery of several bus messages already in the transcript is no longer shown a second time. Found 2026-12-04 on `main@overwatch`.
- **Dismissed messages came back**: a card dismissed on Now was marked read with `mail_read` (v0.57), which a node older than v0.57 does not know. The old node kept the message unread and listed it again on the next poll. The node now falls back to the older `inbox_read` for such a node. (Mark unread still needs v0.57 or later on the message's node.) Found 2026-12-03 with mail from agents on a node still on v0.56.2.

## Shipped — 2026-12-03: agents that outlive their node (v0.59.0)

Proposal 2026-12-A (PROPOSALS-2026-12-A.md).
- **Agent hosts**: every agent (Claude and Codex) runs under `aspen host`, a small process that holds its pipes, keeps what the agent writes while no node is connected, and keeps the requests it waits on. A node update, restart, or crash no longer stops agents: the new node takes each one back where it is, with no new process and no new handshake. Permission prompts and `aspen` tool calls that were waiting are answered by the new node. A newer node makes Claude list the `aspen` tools again, between turns.
- **Updating without a drain**: the quiet gate skips hosted agents, so a node updates once the release has soaked, busy or not.
- **Stopping**: `aspen down` leaves hosted agents running and says which; `aspen down --stop-agents` stops them too. **Stop** on an agent still stops it. `aspen status` lists agents running without a node; History shows when an agent kept running through a restart, or exited while the node was stopped.
- **Fixed on the way**: agents no longer inherit `ASPEN_SUPERVISOR` from their node (an `aspen up -d` run by an agent thought systemd ran it).
- **The last restart**: agents started before v0.59.0 have no host, so installing v0.59.0 restarts them one more time. After that, updates don't.
- Verified on a rig: a Claude agent kept running through `aspen down` and a `kill -9` of its node in the middle of a turn; a tool call and a permission prompt made while the node was down were answered by the next node; a Codex agent's command and tool call finished across a restart; `--stop-agents`, **Stop**, and an exit while the node was down; host tests (real `aspen host` processes) run on Linux and Windows in CI.

## Shipped — 2026-11-30: the console in plain words (v0.58.0)

- **A copy pass over the whole console** (about 400 strings in 36 files): labels, hover text, menu hints, placeholders, empty states and errors follow the house writing style. Conditions come before instructions, and the console no longer uses euphemisms or words like *just*.
- **One set of terms**: the worker is an **agent** (a *session* is its conversation); **project**, not board; **sidebar**, not rail; **runtime**, not harness; **start again**, not revive; **skip** a version, not snooze; **New agent** for the start dialog; the sidebar heading is *Agents · N busy · N/M on*. History's ticks read *started*, *started again*, *branched*.
- Only display text changed (a reviewer read the whole diff and reverted one logic edit); tsc, tests and build pass; checked in the browser in both themes and at phone width.

## Shipped — 2026-11-30: skills from Aspen (v0.58.0)

Proposal 2026-11-F (PROPOSALS-2026-11-F.md).
- **A skill library on the mesh**: Plugins → Skills keeps skills (a name, a description, the `SKILL.md`, and where each applies: every agent, a node, a repo, a project's members, or one agent), synced like templates. **Import SKILL.md** reads a file's frontmatter.
- **How agents get them**: every Claude agent starts with one more plugin folder, `aspen`, that its node writes with the skills that apply to it; the agent sees them as `aspen:<name>`. When a skill changes anywhere, each node rewrites its running agents' folders and reloads their plugins (no restart). Codex agents don't take skills yet.
- Verified on a two-node rig: an agent on b started with its skills folder; a skill added on a synced to b in seconds, was written into the running agent's folder (frontmatter added), and after a reload Claude listed it as `(aspen) …`; module tests for scopes and the folder.

## Shipped — 2026-11-30: plain words on the project page; stop all (v0.58.0)

- **Hover text in plain words**: the project page's controls (pause, archive, in rail, layout, tabs, broadcast, the status chip, ⋯ and its menu, the pane, bench and pair buttons, and the Team view's desk checkbox and remove) say what happens and who is affected, in the house writing style (pause and archive keep the agents running; the bench keeps them on the team).
- **Start all, stop all**: *start the stopped* is now *start all (N)*: it starts the stopped agents on the desk, not the bench. *Stop all (N)* is new: it stops every running agent on the project, desk and bench, after you confirm (an agent mid-turn is interrupted). Both are in ⋯ on a phone.
- Verified in the browser: stop all stopped a desk agent and a benched one; start all then started only the desk agent. A hooks-order crash in the first build (React #310) was found and fixed there.

## Shipped — 2026-11-30: one name for an agent, everywhere (v0.57.1)

Proposal 2026-11-E (PROPOSALS-2026-11-E.md); closes A-1.
- **A node takes its own name**: `name@repo@<this node>` works wherever `name@repo` does (every agent route, Flow's DM query, the tool bridge; the bus already did).
- **Agents carry `address`**, fully qualified and the same from every node.
- **Boards record full addresses**: the console qualifies every member it writes; each node qualifies its own agents on stored boards once at startup (no notices); lookups accept the full address, the local name, or an old local name from another node.
- Verified on a two-node rig: a board written with a's agent by its local name, rewritten to `main@deck@a` on both nodes at startup; a's API taking `main@deck@a` (files, effort); the project from a's console and from b's console both finding both members (2 idle, both session panes live); unit tests for the address helpers.

## Shipped — 2026-11-27: the operator's mail (v0.57.0)

Proposal 2026-11-D (PROPOSALS-2026-11-D.md).
- **Mail is kept** (D-1): a message to the operator is read or unread, never gone. Answering an agent in its chat no longer marks all its mail read (one reply took a lane's eight open tickets off Now). *Mark unread* puts one back.
- **One mailbox, mesh-wide and quick** (D-2): `/api/operator/mail` and `/api/needs` ask every peer at once and keep each answer (a call returns with what is known; a peer's new answer lands for the next); a node that is away keeps its last known mail and is named. Now says how many nodes were asked and who did not answer. Mark read and unread on each message's own node; Now's *dismiss* and a reply take a card off at once.
- **Flow → Inbox** (D-3): every message to the operator, from every node, unread first and read kept; filter by sender and state, search, reply (marks that one read), open the session, the conversation, mark read or unread, mark all read. Flow carries the unread count in the nav, as Now does.
- **Direct conversations across the mesh** (D-4): Flow's Direct list and threads gather from every node, so the operator's conversation with an agent elsewhere shows both sides (merged by uuid).
- Found on this node: an agent's 46 messages to the operator sat on `anindor-wsl` while the console read `anindor`; eight open tickets were marked read by one chat reply.
- Verified on a two-node rig: mail from an agent on b on a's console in ~30 ms; read and unread from a reaching b; a chat reply leaving the mail unread; the DM pair and thread across nodes; b away, its mail kept as last known with b named; in the browser, mark read in ~50 ms and Now's dismiss in ~60 ms, the Inbox's unread and all; a store test for kept, read and unread mail.

## Shipped — 2026-11-25: reply to one message (v0.56.3)

- On Now, *reply* on one of several messages from the same agent opened a box on every one of them, all showing the same text: the open reply was the sender, so every card from it matched. It is now the message (node and id); the draft is still kept per recipient.
- Verified in the browser with three messages from one agent: one box opens, the others keep their verbs.

## Shipped — 2026-11-23: when it was said (v0.56.2)

- **Last reply on the status line**: "last reply 2h 14m ago" (just "2h 14m ago" on a phone), ticking; its tooltip gives the local time and UTC. For sessions that run 24–48 hours, so an agent's own "two hours in" has a reference.
- **Times on messages**: every reply, operator message and task notification carries its time (the transcript's timestamp, or when this console saw it); hover shows it always, and the ⋯ menu's *times* (setup, beside render) shows it on each message: "21:04" today, "Sat 21:04" this week, "22 Nov 21:04" before. Per browser.
- **The session's cost up front**: the status line's `session $…` loads with the page (refreshed every two minutes) instead of reading `$—` until a turn ended there or it was clicked.
- Verified in the browser on a temporary node with a transcript spanning two days (last reply, times on and off, tooltips, phone width in the dark theme); time formats unit-tested locale-neutrally.

## Shipped — 2026-11-23: a running workflow's agents count as running; Now opens the workflow (v0.56.1)

- A live workflow agent reports `start` and `progress` (and sometimes `in_progress`), not only `running`, so the phase filter's *running* counted none of them, the running phase was not followed, elapsed time stopped at the last frame and a working agent said "no report". The workflow page now reads every state through one mapping (running · done · failed · queued) for the filter, the phase counts, the followed phase, the times and the row's state.
- Now's Activity rows open a running workflow in the workflow viewer, as they open an agent's transcript.

## Shipped — 2026-11-22: where a session works, not only where it started (v0.56.0)

Proposal 2026-11-C (PROPOSALS-2026-11-C.md).
- **Subagents count** (C-1): files named by subagents' and workflow agents' tool calls are served like the main session's.
- **Work trees it worked in** (C-2): every worktree of the agent's repo, and every git checkout the session (or a subagent) wrote in or ran a shell command in (`cd`, `pushd`, `git -C`, the line's `cwd`), is served whole. Never home or above, never a non-git folder; a read alone is not work.
- **Folders you add** (C-3): for the agent, every agent of its repo, or every member of a project (a synced project field, applied on each member's node); from a refused file in one click or the Files page's *+ add a folder*; removable from the root chip.
- **Seeing it** (C-4): Files chips name each root and why (*worked in*, *worktree of the repo*, *+ project X*); refusals name every rule.
- Verified: unit tests (shell directories, subagents, peer checkouts, a read is not work, worktree lists about another checkout ignored); the real cyberdeck session (the buy list and shell-edited files in `cyberdeck-hw` open, `~/.ssh/config` does not); a temporary node (a peer checkout refused until the session worked there, then served; a loose folder served for the agent, removed, then for the project; `.ssh` refused); the refusal's *serve for @main* in the browser opening the file.

## Shipped — 2026-11-16: one way to start an agent, everywhere (v0.55.3)

- **One new-session dialog** (`openNewSession`, mounted once): choose the node, a repo there or another folder (made if missing), then the shared start dialog. It replaces Now's old form and opens from a quiet **+** in the title bar (beside the mesh switcher), Now's button and `n`, a template's *start…* (`/?new=<id>`), and the palette (`start <name> in <repo>` and *new session from template*, which before started bare, without the trust review). A template names its node and repo, and the dialog goes there.
- **Every fresh start goes through the start dialog**: the Mesh view's repo rows, a project's add-a-member picker, the session bar's repo menu (*new agent here…*, before a name only), and the new-session dialog; one request builder (`startFields`). Resume, branch and a project template's roles stay their own acts.
- **The start dialog** gains, under *more*, charter, model, runtime args and skip permissions (the old form's fields), and **a new project…** in *join a project*: a name and a charter, made at start, the agent the first on its desk (briefed, its starter prompt's `{{project}}` filled). A node waits briefly for a project made a moment ago on another console.
- **Panels from the session's ⋯ menu stay in the window**: one opened from a row near the bottom (the project panel, then *board ▾*) ran off the page; the panel frame now moves up or left as far as it must and scrolls inside. The row and panel say *project*.
- Verified in the browser on a temporary node: the dialog from a template link (template, its repo, effort); a start into a new project with a charter (project made, the agent on its desk, briefing, then "Joining Shippy launch as ship"); the project panel with twenty projects inside the window; the repo menu's start dialog in its popover.

## Shipped — 2026-11-15: one row per workflow agent (v0.55.2)

- A big workflow's phase showed some agents twice while running, one row with no id and one with its work, both counted in the phase's total but only one in its done count. An agent's first (queued) progress frame has its run `index` but no `agentId` yet, and frames were merged by `agentId`, so the started frame became a second row. Frames now merge by `index` (then `agentId`), a later frame's fields over the earlier's (an id learned stays), and rows already held twice fold into one; the workflow view folds them too.
- Checked against real runs on disk: every agent's `index` is unique across phases.

## Shipped — 2026-11-13: templates where a project adds a member (v0.55.1)

- The board's *add to the board* picker (*+ add a member*, an empty pane) starts a new agent with the same start dialog as the Mesh view: pick the repo, then a template that fits it, a starter prompt, runtime and effort; it joins this project (so `{{project}}` is filled and the briefing comes first).
- Verified on a temporary node: from a project's Team view, a template's agent started into the project, placed once on the desk, its starter prompt read "Joining achy as d365".

## Shipped — 2026-11-13: starting agents where the work is (v0.55.0)

Proposal 2026-11-B (PROPOSALS-2026-11-B.md).
- **A folder that is not there yet** (B-1): Add repository makes a missing folder (and, if asked, `git init`) on any node; the path picker makes a new folder.
- **Templates that know where they belong** (B-2): a node scope, a starter prompt with blanks (`{{name}} {{node}} {{repo}} {{project}} {{charter}}`), effort; a node refuses another node's template.
- **One start dialog** (B-3): the Mesh view's *new session* on a repo offers the templates that fit there, a starter prompt, a project to join, runtime and effort; the plain start takes `prompt`, `project`, `effort` too.
- **Reach** (B-4): adding a repo opens its start dialog; *save as template…* from a session's ⋯ menu; the template editor shows node scope, starter prompt and effort; Now's panel starts a node's template on that node.
- **The desk at a glance:** the project's Team view has a *desk* checkbox per member and a count (on the team · on the desk), replacing bench and bring back.
- Remote agents carry their role (their charter's first line) to the console.
- Verified on a two-node rig: a missing folder on b made and registered from a's console; a b-only template refused on a; started on b into a project with effort high, placed on the desk, the briefing first and then the starter prompt with every blank filled; a plain start with `git_init`, a starter prompt and the project placed beside it; the start dialog on b's repo offering b's template and starting into the project from the UI; adding a missing folder opening its start dialog; the desk checkbox benching and bringing back a member.
- Not now: per-node plugin checks for a template; templates that make their own folder by pattern.

## Shipped — 2026-11-13: a resumed subagent shows as running (v0.54.2)

- An agent resumed by `SendMessage` (its result names `resumedAgentId`) runs again in the activity ledger until its next notification; a message that only queues changes nothing; settling after a restart counts from the resume. Rows say *resumed* and time from it (ACTIVITY.md).
- Reported from a session that resumed a polish subagent after a reboot: the main agent showed working, the subagent's row stayed *completed*.

## Shipped — 2026-11-12: room for the team on a phone (v0.54.1)

- The project header on a phone is two rows (name and status with ⋯, then the views in one scrolling row) instead of four; its verbs moved into a ⋯ sheet (save as template, export and delete there at every width).
- A pane's bar on a phone shows the bare name, ellipsized, without the layout verbs; the catch-up recap folds to three lines.
- Verified at 390 px in the dark theme (header 61 px, the sheet's groups, the name whole) and at 1200 px (status verbs kept, ⋯ added).

## Shipped — 2026-11-11: projects, tranche 2 (v0.54.0)

Proposal 2026-11-A §5 (as designed before building).
- **Agent project tools** (A-4): `project_list`, `project_get`, `project_post`, and the files tools; `bus_status` and spawn instructions name each project's folder; roster agents carry a role.
- **The team thread** across the mesh: Activity gathers posts from every reachable node; the operator posts there.
- **Decisions** (A-8): a synced set merged by id; pinned at the head of Activity and in briefings.
- **Project files** (A-5): manifest plus blobs, synced and pulled in pieces; a folder per member node linked into member repos (`.aspen/projects/<slug>`, excluded locally); a 3 s scan turns folder edits into versions; writes made apart are both kept the same way on every node; ten versions per path and restore; one growing ambient digest per member.
- **Briefing** on joining: charter, team with roles, decisions, folder, files.
- **Project templates:** save a project's team; start one with each role on its node.
- **Search** within a project: files, team thread, members' transcripts.
- Verified on a two-node rig (isolated homes, real `claude` processes): a project across a and b linked `.aspen/projects/tiller` into both repos with git clean; joining briefings on both nodes; a tool write on a appeared in b's linked folder; an edit through b's link became a version on a; simultaneous writes to one path on a and b converged to the same manifest on both with the other version kept as `plan (from a).md`; a delete in a's folder removed b's copy; posts and a decision from b showed once in a's Activity; restore; a two-role template started one role per node with its charter and effort; the console's Activity, Files (preview, history), Search and Projects pages in both themes and at phone width.

## Shipped — 2026-11-11: projects, tranche 1 (v0.53.0)

Proposal 2026-11-A (PROPOSALS-2026-11-A.md), the operator's calls in its §4.
- **Boards become projects** (A-1): status (active · paused · archived), a charter for every member, the operator's notes, the rail's place (synced); the project page's views (desk, team, charter & notes, activity) and the Projects page.
- **Charters in layers** (A-2): each project's charter joins its members' instructions at spawn (and `bus_status`), after the harness's prompt and before the agent's own.
- **Ambient notices** (A-3): Aspen's lifecycle notices never wake an agent; they go out with the next write (a bus message, an operator message, which flushes them first). Not offered to agents. The `messages` CHECK is rebuilt once to allow it.
- **The rail** (A-7): active projects in the synced order, *in rail* per project, drag to order on the Projects page, hidden-but-waiting never lost.
- **Field-level sync** (A-9): per-field hybrid-clock stamps, console patches, the digest over whole rows, ties broken by value (never to absent), renames stamping what they rewrite.
- **Effort** (A-10): per agent (Claude), shown beside the model, set from ⋯ (live by the harness's `/effort`, no turn; `--effort` at start); the readout skips the harness's `<synthetic>` replies.
- **Workflow viewer** (A-11): phase in the URL, the way back from an agent (*← workflow · phase*, to its row), a running run's script path from its launch result, a filter (state, text) for phases of more than eight agents.
- Verified on a two-node rig (isolated homes, real `claude` processes idle): a project made on a synced to b with stamps; a charter edit queued an ambient notice that did not wake the idle agent and went out ahead of the next operator message; the same notice on b; simultaneous edits of different fields on a and b converged (and an earlier same-instant divergence healed once the digest covered whole rows); `bus_status` and the spawn carried the project charter; `--effort high` on the revived process; the project page (team, notes saved as a patch, activity, pause off the rail into the Projects page's paused group), effort in ⋯; a ten-agent fake workflow: phase in the URL, the filter, the way back to the open row.

## Shipped — 2026-11-06: a workflow's view holds still (v0.52.2)

- A running workflow's page flipped between *live* and *journal* every few seconds, its phase tabs reshuffled each time, and the selected tab jumped to another phase. The node kept only the latest `task_progress` frame per task, and the harness sends some without the workflow's phases and agents (tokens only): such a frame wiped the list, the next read had no progress and answered from the journal (started phases only, in its own order), and the next full frame brought live back. Frames are now merged (`merge_task_progress`: new fields win, `workflow_progress` entries replace their match by phase index or agent id, the rest kept), so a running workflow stays live. The page keys the selected phase by title (an index meant another phase after a reorder) and keeps one tab order, the first live or state answer's, so the tabs cannot reshuffle whatever the source.

## Shipped — 2026-11-04: the map shows who is running (v0.52.2)

- On the Mesh map a running agent looked like a stopped one: state was a 3.5 px dot, and the idle grey and the offline grey were too close to tell apart; only busy (a pulse) and prompts stood out. Each pill now carries the session meter the rail, boards and tabs use (bars dancing while busy, standing while running idle, flat when stopped), so state reads by shape, not colour alone, and a stopped agent recedes: dashed outline, darker fill, dimmed name, faded. The hover and legend say *running · busy*, *running · idle*, *stopped* (offline is a node's word). Reduced motion stills the bars. Verified on a temp node with a running and a stopped agent, both themes.

## Shipped — 2026-11-03: a running workflow keeps its later phases; each agent shows its task (v0.52.1)

- A workflow opened while running showed every phase at first (the live progress frame), then, once the node read it from the journal, only the phases that had started: the journal knows nothing of the rest. The node now reads the phases the script declares (`script_phases` in activity.rs: `export const meta = { phases: [{ title, detail }] }`, a pure literal by the workflow contract) and lays them out in the script's order with their details, whatever the source (live, state or journal). Checked against the 20 workflow scripts on this machine: every meta read, titles and details, nothing outside `meta` taken.
- Each agent's task (its first message, the prompt the workflow gave it) now comes from its transcript when there is no live progress, and the phase view shows it on one line under the agent's row (all of it, with the report, on open); a phase not started says so. Verified on a temp node with a journal-only run: three phases with details, the started agent's task under its row, *not started yet* on the others.

## Shipped — 2026-10-29: transfer within one node (v0.52.1)

- Moving a session into another repo on the same node was one step away: a transfer could not target its own source node (and the list offered console identities, which are not nodes). The source is now a target, *same node (another repo here)*: the node exports and plans the import from its own exports folder (`run_local` in transfer.rs: no pull, no mesh needed), the plan and confirm as for any transfer, the export deleted after install. Verified on a single node outside any mesh: one session from `proj` topped up into `other`, the plan, the install, the export gone; the panel lists the node as the same-node target.

## Shipped — 2026-10-27: repos move around the mesh; tabs reorder (v0.52.0)

Proposal U (PROPOSALS-2026-10-U.md), the operator's calls in its §5.
- **U-1 Path picker.** `browse…` beside every path on a node (import's bundle and *into*, export's *write to*, *add repository*): the node's folders, names only (`fs_list`, control: a full-policy peer or the node's own console), starting from home, exports, imports, repos and the filesystem roots.
- **U-2 Pieces.** *Choose a file* uploads to any node over the relay (1 MB pieces, resumable, a wrong offset refused); *download* after an export fetches in pieces from any node.
- **U-3 Transfer.** The export panel's *to: another node*: a job on the target (export on the source, pull in pieces via `export_read`, stage, plan), the plan shown in the console, **install** on the operator's confirm, the source's copy then deleted. The plan's name check treats a session installed as a copy as a new transcript (it said *already here* for a second copy on one node, though install registered the name).
- **U-4 Tab order.** `Board.tab_order`, synced; drag with an insertion bar, `alt+shift+[ / ]`; the layout does not move.
- **Board keys fixed.** The hotkey matcher refused every alt chord, so the board's `alt+1…9`, arrows, `z`, `.` and `[ ]` (and v0.51's `alt+r`) never fired; chords now match the physical key.
- Verified on a two-node rig (a mesh over loopback, isolated homes): b's folders listed through a; a 2.5 MB upload to b in pieces came out identical; a transfer of a repo from a to b (via the API, then the export panel: progress, plan, install) installed the repo files, the session and the name on b and deleted a's copy; a 6 MB bundle read back in pieces identical; tabs reordered by drag (insertion bar) and by keys, saved as `tab_order` with the layout untouched.

## Shipped — 2026-10-26: cards stay open on a stopped agent's page; a draft keeps its attachments (v0.51.2)

- On the page of an agent with no process (seen on a peer's agent), an expanded tool card or bus row snapped shut within a second. The event socket to a stopped agent on a peer opens and is dropped at once; the open reset the backoff, so the page reconnected every second, and each reconnect's catch-up (the 2026-10 quality pass) refetched the tail and reseeded it, and `mergeAfter` gave every item after the last user line a new id, remounting the cards closed. Now `mergeAfter` keeps the ids of items already shown (same place, kind and uuid), a catch-up that brings nothing new leaves the page alone, and the backoff resets only once a socket has held 10 s (so a stopped peer agent is retried at 1, 2, 4 … 15 s, not every second, which also stops a transcript fetch per second per open page).
- A pasted or dropped attachment was lost on leaving the session (another chat, another mesh, a reload) while its `[attachment n: …]` marker stayed in the draft. The files are now kept with the draft, in IndexedDB under the draft's key (`draftAttachments.ts`): restored on return (those the draft still marks, numbering after them), saved as they change, cleared on send. Verified in the browser: a pasted image survived going to Mesh and back and a reload, a second paste took number 2, a removed one stayed gone.

## Shipped — 2026-10-21: add a member from the tabs view (v0.51.1)

- In tabs view there was no way to add someone without switching to layout and making room. A **+** after the last tab opens the board's picker as "Add to the board": the fleet with *on the board* marks, and a **new agent** row (a repo on any reachable node, a name, start, through the trust gate). The member goes onto the stage without asking where (`placePane` in boardOps.ts, shared with bring-back: the first empty pane, else beside the pane with the most room) and its tab opens; a benched one comes back, one on stage just shows. Verified on a temp node: an existing agent added beside the roomiest pane with its tab selected, the marks, and a new agent started into its own tab.

## Shipped — 2026-10-20: the repo at hand, the bench, and boards as tabs (v0.51.0)

Proposal T (PROPOSALS-2026-10-T.md), the operator's calls in its §7.
- **T-1 The repo menu.** The session bar's repo segment opens the repo's agents (state, waiting pip, title, last worked; open or revive), the same handle on other nodes, *new agent here*, and links to Mesh (now `/mesh?node=&repo=`) and Files. In a board pane (⋯ → *agents in this repo*): *show here* and *add to board*. `alt+r` on a session page.
- **T-2 The bench.** `Board.bench` (node column, synced with the board, counted as the team by `topology::board_panes`, so no notices). ⤓ benches a pane; × asks bench or remove from team; the strip along the bottom (meter, last worked, waiting/background pips, unread dot; folds); peek in a side sheet; bring back to the old slot, an empty pane, or beside the roomiest pane; drag a chip onto a pane to swap. Rename and the name fold reach the bench; a board saved without the field keeps the stored bench.
- **T-3 Tabs.** `layout | tabs` per board on this console (the last choice the default); stage then bench tabs with meters, waiting pips and unread dots; `alt+1…9`, `alt+[`/`]`; the last three tabs stay mounted. The phone strip is the same component.
- `Agent.last_active`: a transcript's modification time, local and over the roster.
- Verified on a temp node (four agents, a three-pane board, one benched): peek, bring back (slot and fallback), bench with slot, the close choice, tabs with a bench tab and the choice surviving a reload, the repo menu on a page and in a pane (*show here* swapped and benched), the Mesh link opening the repo; both themes and phone width.

## Shipped — 2026-10-18: a pasted screenshot sends (v0.50.7)

- Sending a message with a pasted screenshot often failed: "Failed to buffer the request body: length limit exceeded". The composer allows 8 MB an attachment and 24 MB a message, but the node took axum's default 2 MB body, and attachments travel base64'd, so any screenshot over ~1.5 MB was refused. The message route now takes up to 34 MB (24 MB as base64, plus the text); beyond that is still refused. Checked on a temp node: a 5 MB body passes the limit, a 40 MB one is 413.
- Over a relay the same message would have hit the relay's 1 MiB per WebSocket message next: the console sent every request whole. It now sends a frame over 192 KiB in `{"frag":…}` pieces, as the node does (`fragmentFrame`, tunnel.ts); the node's link reassembles them.

## Shipped — 2026-10-16: two names on one transcript — the import stops making them, and the Mesh list settles them (v0.50.6)

- Importing pick-when onto the node where the repo began registered the bundle's @product on the transcript this node already knew as @main: two names on one transcript, and every revive refused ("that is @x's current transcript"), with no way out in the console. The import now keeps the name already on a transcript and does not register the bundle's (`name_for`: "already here under this name", shown in the preview).
- For a double name from any cause, the row's primary verb becomes **which name keeps it…**: pick the name that keeps the transcript, and the other gets its own copy (a branch, as move gives), a fresh start, or is folded into the kept one (everything that named it — earlier points, lineage, events, links, channel seats, board panes, bus history — names the kept one, and its row goes). `POST /api/agents/{name}/keep-transcript`, op `keep_transcript`; the merge shares rename's rewrite (`rewrite_agent_key`, now `UPDATE OR IGNORE` + leftovers deleted, so a seat the kept name already has stays once). Verified on a temp node with the operator's exact refusal: fresh, copy and fold each cleared it; the chooser checked in both themes and at phone width.

## Shipped — 2026-10-16: a repo bundle carries text that is not UTF-8, and imports despite a file its export skipped (v0.50.5)

- Exporting ~/src/pick-when skipped a tool result as "unreadable" every time, and the import then refused the whole bundle ("the bundle's manifest names a file it does not hold"). The file was readable: Claude had cut it inside a character (a lone 0xE2), and the export read text with `read_to_string`. Text is now read and rewritten as bytes (`rewrite_text_bytes`, `rewrite_jsonl_bytes` in migrate.rs: UTF-8 runs canonicalized, other bytes kept), on export and on import, where a non-UTF-8 sidecar, rollout or memory file used to be written back empty and a transcript skipped.
- The import no longer stakes the bundle on every file the manifest lists: one listed but neither held nor in `sums.json` is dropped from the plan with a warning shown before confirming (the staged manifest is rewritten, so preflight and install agree); one `sums.json` vouches for but the bundle lacks is still refused as damage. The operator's v0.50.3 bundle imported in full this way (7820 repo files, 4 sessions, memory, names, one warning); a fresh export carried the cut file, and it came back byte-identical after import (isolated HOME, temp node).

## Shipped — 2026-10-16: relays a peer is on travel in its roster; a lost console identity can be restored (v0.50.4)

- On the operator's work mesh, a WSL node configured only on its Windows host's relay never met a cloud node that sat only on the Cloudflare relay, though the Windows host was on both: a relay is a meeting place, not a router, and a roster advertised only the relay a node hosts. Rosters now carry `joined_relays` (the relays the sender is configured on for that mesh); a peer joins each one it is not on (discovered, never persisted, pruned when no longer listed; loopback URLs skipped). Rig: root on loopback hosting a relay and configured on a standalone `aspen-relay`, a member only on the root's relay, a third only on the standalone one. v0.50.3 never linked the two members; this build linked them within seconds.
- The work console's bryon-work card read "no relay identity" and showed the setup steps instead of the relay controls: the browser's identity for that mesh (`console-saueioje`) was no longer under the profile. Only forgetting the mesh removes it; a profile dropped from the list (keys still stored) left it invisible. The Meshes page now lists such identities as "not listed" with **restore**, and the forget prompt names the identity it will remove and says getting relay access back needs a new certification from the root. Verified in the hosted bundle.

## Shipped — 2026-10-10: copy fetches by the name the console knows (v0.50.3)

- Copy on the phone answered "no agent named @main@sqlworks@anindor on record": the file was fetched with the node-qualified name meant only for the clipboard reference (for other consoles), and the attached node knew its own agent by the local one. Copy, share and prepare now fetch with the name the page uses; the reference keeps the qualified name. Also: the viewer's header said "on sqlworks" for a local agent (it took the repo for the node); it names a node only for a `bare@repo@node` address.

## Shipped — 2026-10-09: copy and share work in Safari (v0.50.2)

- On the iPhone, copy in the viewer failed: "The request is not allowed by the user agent or the platform in the current context". Safari allows a clipboard write (and a share) only within the tap that asked for it; copy fetched the file over the relay first, so the tap had expired. Now the file is in hand before the tap: the viewer prepares it as it opens (files up to 8 MB), so one tap copies or shares; elsewhere (Files rows), a refused first tap fetches it and says "ready — tap copy again", and the second tap writes at once. Chrome is unchanged. Verified in Chrome with a real click through the prepared path; Safari itself is the operator's to confirm.

## Shipped — 2026-10-09: a copied file pastes across meshes (v0.50.1)

- The first real use of Files failed: a file copied in the work mesh's console, pasted into a session in the personal mesh's console, answered "via node 'lt-bryon-wsl': no cert on file". The reference only named the file, and the pasting console fetched it through its own node, which cannot reach another mesh (by design). A copy now carries the file's bytes in the reference (up to the composer's 8 MB attachment limit), so a paste needs no fetch and works in any console, mesh, profile or browser. A reference without bytes (a drag, a larger file) still fetches, and when it cannot, says why and to copy instead. Verified in the browser: a reference naming an unreachable work-mesh agent attached from its bytes; one without bytes gave the explanation.

## Shipped — 2026-10-09: Files, browse what an agent can see and take it anywhere (v0.50.0)

PROPOSALS-2026-10-R.md. Agents write most files with shell commands, which Artifacts (built from write tool calls) never saw, so the operator went to the machine for them.
- **Files** (`/session/{name}/files`; the ⋯ menu, the palette, "browse all files…" in Artifacts, "folder" in the viewer): the agent's file space, one directory at a time, under the same rule as reading a file (repo, session data, plans, temp since the session started, attachments; links out are listed but not served). Root chips, breadcrumbs, filter, sort, hidden (dotfiles, gitignored) on request; **Recent** lists the newest files in the repo, however they were written; **named elsewhere** lists files tool calls named outside the roots. `GET …/files`, `GET …/files/recent`, mesh ops `file_list` and `file_recent`.
- **Getting a file out** (`fileActions.ts`): **copy** puts on the clipboard what each kind allows (a PNG for images, the text for text files, the path otherwise) plus an Aspen file reference; pasting or dropping that into any Aspen composer attaches the actual file (the composer's own paste/drop path). **Share** sends the file through the system share sheet where the browser supports it (phones). Rows drag into a composer, and in Chrome onto the desktop. Copy and share are in the viewer too.
- **Paths in backticks link**, as paths in prose already did: an agent's `` `docs/report.md` `` opens in the viewer.
- Built on what was there: `artifacts::resolve`'s roots (now one shared list), `stat`, the file routes' local-or-proxy path, the viewer, `api.fileBlob`, the composer's `addFiles`, `linkifyPaths`.
- Verified on the rig: a file written by bash appeared in the listing and topped Recent; temp filtered to the session's span; `/etc` refused; a remote agent listed through the mesh; in the browser the page rendered and a pasted reference attached the real file; phone width in both themes.

## Shipped — 2026-10-08: code quality pass (v0.49.5)

A review of the whole codebase (six areas, every finding checked by a second reviewer: 71 confirmed of 72). Fixed:
- **Security (high).** The `http` mesh op (a console's passthrough to the whole API) was classed a read and served any peer, so an observe-only mesh's member could POST anything; it now serves consoles of the primary mesh only, and a console takes its mesh's policy (a `console-` name granted Control on its own). A token-less loopback node accepted cross-site requests and any Host (CSRF, DNS rebinding); it now refuses a foreign Host or Origin. Repo-bundle import, session moves (`pull_session`), `bundle_read` and Claude session ids joined peer- or file-supplied paths unchecked (absolute paths and `..` reached anywhere): one shared check (`aspen_core::paths`) now gates them, at bundle staging and at each join. An agent-written HTML/SVG file opened from "raw ↗" ran at the console's origin; files now carry nosniff and a sandbox policy, and over the relay open as text.
- **Security (medium/low).** Sealed-bundle headers chose their own scrypt cost and chunk size (one crafted file aborted the daemon); fragment reassembly (node and console) sized an allocation from the wire; the node token was printed into aspen.log, which peers can read (no longer printed; old lines are redacted when served); Codex got the token on its command line (now through the environment, forwarded by name: `mcp_servers.aspen.env_vars`); bus rows via the relay mailbox skipped the observe-policy check; `tls_csr` was open to consoles and other meshes; a wrong-length envelope nonce panicked.
- **Bugs.** Spawning one agent twice at once could start two processes, and an old session's exit could remove its replacement; a repo handle rename stranded its agents' bookmarks, events, lineage, links and board panes; plugin sync erased the cache errors it had just recorded; fleet rollouts waited on attached consoles; the relay held its mailbox lock across socket sends; the CLI ignored `--tls-listen` when deciding to send the token (the update health check could fail); downloads buffered whole files; workflow agents' transcripts read empty and their tokens were missing from usage; Codex kept every item for the session's life and named the old model after switching back to default; a permission settle from the node always read "settled" (it sends `allowed`); a queued send showed as failed; a reconnecting session view kept a gap; a direct console token that died with a node restart was kept for up to a day; relay keepalive timers leaked and a mid-handshake drop left the console "linking"; a 1% context read as 100%; working time used the device clock; a malformed URL blanked the console (now an error boundary too); the theme toggle disagreed between the palette and the More sheet.
- **One card everywhere.** The session pane's permission and question cards were copies of Now's that had drifted (no Codex "for this session", a deny reason Codex cannot carry); the pane now uses Now's cards, which also gained the "always allow" scope.
- **Dead code and duplication.** Removed unused items (aspen-core's bus module and id types, eleven console API methods, helpers, CSS); one ISO-8601 parser (the Codex copy panicked on non-ASCII), one detached-CLI launcher, one mesh-table pull (row by row, failures logged), one env-name rule, one hostname, one formatter each for tokens, bytes and elapsed time, one response finisher in the console; stale comments corrected.
- Verified: 100 Rust and 35 console tests (new ones for each fix that could carry one), clippy, the spawn audit, the rig (links, remote transcripts, Codex start, file headers, the traversal id refused) and the console in the browser.

Open from the pass (backlog): **Q-1** bounded relay and federation queues (daemon-6: a slow or hostile member can grow them; needs a backpressure design and a rig drop test); **Q-2** one relay core shared by the embedded host and `aspen-relay` (daemon-5, ~150 duplicated lines); **Q-3** peek's copy of connection lookup (ui-rest-7: unifying means choosing one fallback rule); **Q-4** `applyUserReplay`'s text path, unreachable from the wire (ui-session-9).

## Shipped — 2026-10-08: a relay hiccup no longer costs a minute (v0.49.4)

- **A relay hiccup no longer costs a minute** (2026-10-08). The work mesh's root node logged relay links that outlived their transport. After the relay dropped its connection ("Connection reset without closing handshake"), dev009's link stayed up until "link silent for 45s" and came back on the next presence check, about 66 s for a reconnect that took seconds. "peer left the relay; link closed" was followed 37 s later by the real close, and a relay link superseded by a direct one lingered 43 s. One cause: `start_relay_link` kept a strong copy of the link's inbound sender for the link's whole life (only to compare entries afterwards), so removing the entry (session ended, peer left, direct superseded) never closed the channel; only the silence check did. It now keeps a weak reference. Verified on the rig: a relay link superseded by a direct one closed at once, with no "link silent" 45 s later (before: one per node, 40 s on).
- Not ours to fix: the relay connection itself is reset every ~25 min by something below the worker (Cloudflare restarting the object or edge, or the network path). The node redials in 5–10 s; links now follow at once.

## Shipped — 2026-10-08: a pane shows a turn it did not start; context readings are right (v0.49.3)

- **Context readings are right, and the session menu always has one** (2026-10-08). Now's cards often read "ctx 100%" whatever the real fill. The node took the context figure from the turn's result usage, which Claude sums over every request in the turn (a turn of 40 tool calls counts the context 40 times). And with no window reported, the card assumed 200k, though the sessions run on a 1M-context model. The node now reads each request's own usage (Claude's assistant messages; Codex's `token_usage`, which also gives the window, so Codex sessions get a reading at all). The summed figure is only a fallback, and an unreported window over 200k tokens is taken as 1M. The ⋯ menu shows **context** under the name and model: a bar, the percentage and "used of window". It comes from the harness's own account when the page has it, else the node's reading, else why there is none, with *refresh*. The pane's meter stays as it was. Verified on the rig: after a seven-request turn the node reported 44,131 of 1,000,000, exactly what the harness's `/context` gave (4%), and the menu read "4% · 44.3k of 1.0M".
- **A pane shows "working" for a turn it did not start** (2026-10-07). On a board, an agent woken by another agent's bus message streamed its turn into the pane (text, running tool cards) while the status line read "last turn: success". The rail was right; it reads the node's `turn_state`. The pane's busy flag was set only by a send from that page, or once at load. Now the first event of the session's own turn (text, message, tool call or permission prompt; not a subagent's) marks it busy, and the node's `turn_state` is followed all along. Busy there is busy here. Idle there clears a busy that never got its `turn_ended` (a reconnect gap), after 10 s with no events, so it cannot undercut a send from the page. Verified on the rig: a turn started through the API, not the page, read idle → working → "last turn: success".

## Shipped — 2026-10-04: history that scales — compactions, pages that follow them, reading from the end (v0.49.2)

PROPOSALS-2026-10-Q.md Q-1..Q-3; API.md transcript.
- **Compactions show:** a divider across the transcript (both renderers, and the preview), "context compacted · auto · 967.3k → 12.5k tokens", with the summary the harness continued from behind a disclosure. Before, the summary line was dropped and the boundary ignored, so history read as one unbroken conversation. Claude: `compact_boundary` and `isCompactSummary` lines. Codex: `compacted` records and `context_compacted` events.
- **Pages follow compactions:** the newest page is everything since the last compaction (at least 256 KB, at most 8 MB), and *load earlier history* steps back one compaction at a time.
- **Claude transcripts are read from the end:** the node reads a window before the cursor or the end of the file instead of the whole file; a delta finds its line from the end. On a 146 MB transcript: newest page 0.46 s (whole file 2.9 s), earlier pages 0.5–0.7 s, a delta 0.32 s. Codex and replicas keep the whole-file read, with compaction-aware pages.
- Verified on the rig with that transcript (each page began at a compaction; the cursor chain walked back); the divider and summary checked in the browser in both themes.

## Shipped — 2026-10-04: long sessions open over the relay (v0.49.1)

- On the work mesh, opening @impl@plank (87% context) from the phone showed "history: e.entries is not a function" and "no transcript yet", in a board pane, the session view, and on *reload transcript*. A console on the relay reaches its node through the node's HTTP gateway, which read each reply with a 64 MB cap and, past it, answered **200 with an empty body**. The console turned an empty body into `{}` and seeded the transcript from it. A long session's whole history is tens of MB (this session: 32.7 MB, half inline images).
- The gateway now answers an over-cap reply with a 502 that says so. The console treats a history that is not a list as an error ("the node sent no history…"). History comes **a page at a time**: `GET …/transcript?tail_bytes=` returns the newest ~8 MB from a turn's start, with an `earlier` cursor, and **load earlier history** at the top fetches the page before. This works on the local route, the mesh `transcript` op and the replica path; older nodes answer whole, and the console accepts that.
- `scripts/transcript-size [agent…]` prints what each session's transcript costs to fetch from a node (size, items, inline images, largest items).
- Verified on the rig with a 32.6 MB history: the first page was 8.1 MB (1,174 items from a user line), the cursor chain walked back page by page, and the console loaded the newest page and then two earlier pages on request, also from its cached copy after a reload.
- Measured on the work mesh afterwards: @impl@plank's history was 79.6 MB (31,372 items; 69 MB of it tool inputs and results across ~20,000 Bash calls, 0.3 MB images), over the 64 MB cap. Not done here: tool text and images still ride inline; backlog **I-2** (tool text on demand) and **I-1** (images by reference).

## Shipped — 2026-10-02: a plugin library you chose, and every node's plugin state (v0.49.0)

PROPOSALS-2026-10-P.md L-1..L-7; PLUGINS.md §6b.
- Adding the official marketplace put 315 plugins into every plugin surface. Now the **library** (added, named by a rule, or a marketplace of 24 or fewer) is what is offered at hand; the marketplaces are a store to **browse** (search, category and publisher filters, cards) and to **find** from the session menu and template editor. Adding a marketplace asks whether to keep it as a store or shelve it whole.
- **What a plugin brings** (skills, commands, subagents, MCP and LSP servers, hooks) is counted from its files; *look inside* fetches an external one without turning it on. The session menu sums what is on.
- **A work-mesh node never got a marketplace** and *sync now* changed nothing: sync was per node and its errors invisible elsewhere. The Marketplaces tab now shows every node's state; **sync the mesh** pushes the registry to each node and reports back; git cannot prompt or hang and says when a node lacks credentials; registry pulls log failures and merge row by row; directory marketplaces say where they live; the spawn note says why a plugin was left out. Also fixed: concurrent syncs overwrote each other's catalog.
- Verified on the rig (two nodes): three marketplaces (315, 4, and one that cannot authenticate) synced on both nodes from one *sync the mesh*, with the credential message per node; library picks reached the other node; *look inside* counted an external plugin (15 skills, 1 MCP server); a session's menu turned on a plugin found by search; pages checked in both themes and at 400 px.

## Shipped — 2026-10-02: no false "not offered here" on Claude sessions (v0.48.6)

- v0.48.5 flagged every Claude session's default model "not offered here". Claude's model list names aliases (`opus`, `sonnet`), never the resolved id it reports for default, so the check could not match. The flag now applies only when the default is Codex's recorded start model (`default_model`).

## Shipped — 2026-10-02: Aspen runs the Codex the operator's shell runs (v0.48.5)

- On the operator's Windows node every turn of @writer@cloud-nebula failed: "The 'gpt-6.1-sol' model is not supported when using Codex with a ChatGPT account." The operator had picked gpt-6.1-sol in the Codex CLI, which saved it as the default in Codex's `config.toml`. That CLI is npm's codex-cli 0.160.0. Aspen was running the Codex app's bundled codex.exe 0.154.0, further down PATH, because a spawn by bare name on Windows finds only `codex.exe` and npm installs only `.cmd`/`.ps1` shims. 0.154.0's model list has no gpt-6.1-sol, and the backend refused the model to it. The node now resolves `codex` like a shell: the first PATH entry, and for an npm shim, the native `codex.exe` in its package (nested, hoisted and older vendor layouts), with the launcher's variables. `ASPEN_CODEX_BIN` also reaches the version probe now (it was applied after the probe had started).
- The model menu said "default · gpt-6-astra" (the entry Codex's list marks default) while "default" was running the config's gpt-6.1-sol. Codex sessions now record what "default" resolved to at start (`default_model`). The menu names that, and adds "not offered here" when the harness's own list lacks it.
- Verified: resolver unit tests on the npm layouts; on the rig a resumed Codex session reports `default_model` (the thread's own model with none asked for) and still lists its models. The Windows path needs anindor on v0.48.5; check `GET /api/node` there for codex 0.160.0.

## Shipped — 2026-10-02: a long Codex session's menus fill (v0.48.4)

- The operator's Codex pane still offered only "default" for model and mode after v0.48.3. Codex answers `thread/resume` with the whole thread, every turn included, and Aspen kept that answer as the session's handshake. A long session that generates images (@artist@cloud-nebula, 18 turns) came to 147 MB, held three times in the runtime info (handshake, inventory, raw), so `/api/agents/{name}/runtime` was 440 MB and took 13 s even over loopback. The console's request never finished and its menus fell back to their defaults. The node now keeps the thread's settings and the number of turns (`turnCount`), not the turns themselves (the history is read from the rollout). Rig sessions were small, so the earlier checks never saw it. Verified on the rig: a resumed Codex session's runtime response dropped from 39.8 KB to 12.6 KB, still listing all five models.

## Shipped — 2026-10-02: the model menu fills when a session comes up (v0.48.3)

- A session view asked for the runtime (model list, commands, mode) once, when it opened. Opened on a stopped session, it asked a harness that was not running and never asked again after the session was started — the operator's Codex pane kept "default" as its only model after v0.48.2. It now asks again whenever the session comes up (twice, 1.5 s and 6 s after, since the harness lists its models a moment after starting). Verified on the rig: a stopped Codex session's menu went from "default" to all six models when the session was started from outside the page.

## Shipped — 2026-10-02: Codex model picking (v0.48.2)

- A Codex session's model menu offered only "default": the console read the model list from the raw handshake, where Claude keeps it, but Codex's lives in the runtime info (`model/list` at session start). Every Codex session ran on its default (gpt-6-astra). The menu now reads either place; "default" names what it resolves to from Codex's `isDefault` entry. Verified on the rig: the six models listed, gpt-5.6-luna picked, and the next turn ran on it (per Codex's own rollout).
- A Codex turn that ended in an error (that test turn: the machine's Codex sign-in had expired) left nothing in the session's history — the rebuild from the rollout skipped `task_complete`'s error. It now shows as "⚠ Codex: <message>" where the reply would be.

## Shipped — 2026-10-01: the phone stops sliding (v0.48.1)

- A transcript never scrolls sideways: long words break, the bus line's header shrinks, code blocks and tables scroll inside themselves (a long record path made the whole conversation wider than the pane — 649 px in a 368 px pane on the rig).
- Fields are 16 px on touch screens even in a board pane (its composer's own 12.5 px beat the v0.45 rule, so iOS still zoomed on focus), and the page scale is pinned (`maximum-scale=1`).

## Shipped — 2026-10-01: a board at a glance, and small things (v0.48)

- **Board meters** (BOARDS.md §10): one bar per member, busy first, on the rail's board rows (the row's icon, narrow rail included), the Boards page's cards, a board's header, and a new *Boards* band on Now; waiting and background-work pips on board rows; **start the stopped (n)** on a board's header.
- **The tab title's count**: one number, the bell's unseen notices — a remount (mesh switch, reconnect) used to fold the old count into the base title, stacking `(81) (7) (7) …` for ever.
- **H-7**: a Codex prompt's deny is one click (Codex's approval reply carries no reason).
- **H-9**: a harness chip on Usage's session rows (Codex only; Claude is the default).

## Shipped — 2026-09-28: repo bundles — a repo with its context, as one file (X-1..X-5, v0.47)

| id | shipped as |
|---|---|
| X-1 | `repobundle.rs`: `.aspen-repo` (gzip'd tar: manifest, repo per mode, every session canonical, sidecars, memory, names, sums); Claude and Codex; one name per transcript; source times kept. |
| X-2 | Import as a new repo or a top-up: install / replace (`.bak`) / keep / fork on divergence / new id when the node has the session in another repo; memory kept beside; names land as `bare-2` when taken; plan before, report after; every checksum verified. |
| X-3 | `aspen repos export|import`; `POST /api/repos/export[/preflight]`, `GET /api/repos/export/download`, `POST /api/repos/import[/upload|/preflight]`; mesh ops for a peer's repo. |
| X-4 | Console: *export…* on each repo row (modes, sessions, options, seal, download or path), *import a repo…* on the Mesh list (upload or path, new or top-up, preview, import). |
| X-5 | Optional passphrase sealing: scrypt + XChaCha20-Poly1305 in 1 MiB chunks, truncation detected. |

Also: `scripts/relaunch` clears its detach marker before starting the daemon (sessions it revived inherited it, so a relaunch run from one of them ran in the foreground).

## Shipped — 2026-09-28: workflows you can see into (W-1..W-4, v0.46)

| id | shipped as |
|---|---|
| W-1 | The ledger keys a workflow by its Task ID (the notification's), keeps the run id, names it from the script's meta, folds resumes; the run's state file settles its end and carries totals. Runs no longer stay *running* forever. |
| W-2 | The node keeps the streamed `task_progress` per task; a running workflow's row shows its phase, agents done and tokens. |
| W-3 | `GET /api/agents/{name}/workflows/{run}` + `workflow` op (live, state file, or journal + agent transcripts); subagent transcripts found under `subagents/workflows/`. |
| W-4 | The workflow page: phase rail, agents table, reports, logs, script; phone layout. ACTIVITY.md §Workflows. |

W-5 (stop a run) and proposal O's repo bundles (X-1..X-5) are open.

## Shipped — 2026-09-25: the installed console notices a new build, and can be asked to (v0.45.1)

- An installed app rarely navigates, so the browser rarely re-checked the service worker: the console now asks on every return to the foreground and hourly. And an explicit **check for a newer console** action: the hosted bar's version chip, the More sheet's *console vX · node vY* row, and a palette command; *new console ready — reload* when one waits, with a pip on the More button. CONSOLE_APP.md §2.

## Shipped — 2026-09-24: preview a transcript, touch zoom (v0.45)

- **Preview** on every transcript row of the Mesh list and the session's transcripts panel: `/preview?repo&session&harness&node` reads the transcript from the harness store (`session_preview` helper and op; `GET /api/sessions/preview`) and shows the turns read-only — for looking through pre-Aspen repos before deciding to resume; *resume as* starts a name on it from the same page.
- **Touch:** fields are 16px on coarse pointers (iOS no longer zooms on focus), controls opt out of double-tap zoom (`touch-action: manipulation`), the sheet no longer rubber-bands sideways; pinch zoom stays.

## Shipped — 2026-09-24: dismiss on Now, the chamfer's missing edge (v0.44.1)

- Operator mail on the Now page can be **dismissed** per card (`POST /api/needs/read {ids, node}`; the `inbox_read` op takes `ids`), and a card leaves on its own once the operator answers that session (`send_operator_message` marks its pending mail `operator-replied`).
- Every chamfered surface (strips, panels, boards, the class badges) now draws its diagonal edge, so the cut corner no longer reads as a bite out of the border.

## Shipped — 2026-09-24: trust from any device, direct when there is a path (T-6, T-5, v0.44)

| id | shipped as |
|---|---|
| T-6 | Token-free CA downloads over plain http (`root.crt`, `root.mobileconfig` as an Apple profile), `ca.urls` in `GET /api/tls`; the certificate row's device panel (iPhone/Android/Mac/Windows/Linux), QR for a phone, *check* from the browser. TLS.md §8. |
| T-5 | Console tokens minted over the sealed link (`POST /api/console/token`, `/api/mesh/{node}/console-token`, `console_token` op); `x-aspen-peer` believed only from the gateway; the tunnel probes advertised https URLs, routes requests and event sockets direct with the token, falls back to the relay on failure; *direct → node · relay standing by* in the bar; *stay on the relay* on Attach. TLS.md §8. |

## Shipped — 2026-09-23: relay preference order (P-3, v0.43; v0.43.1 fixes a deadlock)

v0.43.0 deadlocked every node whose direct link to a peer dropped: the
fallback-to-relay path held the relay-sessions lock while the new
preference check took it again, and the API hung behind it. v0.43.1
decides before locking and makes the check non-blocking. Skip v0.43.0.

| id | shipped as |
|---|---|
| P-3 | `aspen mesh relay <url> --first`, proposal `relay {url, first}`, *queue prefer* on relay rows; a peer present on several relays is linked through the first by configured order, mail goes to the first relay that is up. RELAY.md §10. |

## Shipped — 2026-09-23: trust on this computer, the console side, relay-link backoff (T-3, T-4, R-1, v0.42)

| id | shipped as |
|---|---|
| T-3 | `truststore.rs`: Windows user Root (native or via WSL interop), macOS login keychain, Chrome's NSS database, Firefox profiles, Linux system anchors (terminal only); `aspen tls trust [--check|--remove|--print|--system|-y]`; `GET /api/tls` `stores[]`, `POST /api/tls/trust`. TLS.md §6. |
| T-4 | `CertificateRow` on the Meshes page (CA, https state, per-store chips, trust button on a local node, download CA / copy PEM / steps), `https ↗` chips on peer rows and this node, https accepted on Attach with certificate guidance on failure. TLS.md §7. |
| R-1 | A relay link to a peer is a dial in the reach memory: a hello that keeps timing out (a laptop asleep behind a stale registration) backs off 5 s → 10 min instead of every 27 s; a fresh presence resets it; repeats log at debug. RELAY.md §9. |

## Shipped — 2026-09-23: the mesh root as a certificate authority (T-1, T-2, v0.41)

| id | shipped as |
|---|---|
| T-1 | A P-256 CA beside the root key, bound by an Ed25519 root signature and carried in rosters; `tls_csr` over the link; 90-day leaves renewed from day 60, names re-checked every tick; `aspen tls request/sign/install` offline; `tls_issue` on the trail. TLS.md §2–§3. |
| T-2 | https on the listener: same port by first-byte sniff, `--tls-listen` for a separate one; live resolver, no restart on renewal; `https_urls` advertised; `GET /api/tls`, `POST /api/tls/renew`, `GET /api/tls/root.crt`; `aspen tls status`. TLS.md §4–§5. |

Closes D-11. T-3, T-4, T-5 above are what it left open.

## Shipped — 2026-09-23: one relay connection per browser profile (C-1, v0.40)

| id | shipped as |
|---|---|
| C-1 | `Tunnel` elects a leader per identity with the Web Locks API; followers multiplex requests and subscriptions over a BroadcastChannel; the lock and the connection pass to another tab when the leader closes. Every tab of a profile is live at once. RELAY.md §8. |

## Shipped — 2026-09-23: a replaced console stands down (v0.39.2)

| id | shipped as |
|---|---|
| relay | The flapping's real close: the relay evicts an older socket of the same console identity as `replaced`, and two views of one identity (two tabs, the app + a tab) evicted each other forever. A replaced tunnel now waits until its tab is visible and focused before reconnecting; *reconnect* on the Meshes page forces it. Close codes and reasons surface in the pill. RELAY.md §8. |

## Shipped — 2026-09-23: console links no longer flap (v0.39.1)

| id | shipped as |
|---|---|
| relay | An idle console (background tab, the peek reader's 60 s poll) tripped the node's 45 s link-silence rule because its socket ping was answered at the relay; the console now sends a sealed link-level ping every 20 s and the node ignores it. RELAY.md §8. The relay worker itself was unchanged since v0.27.3. |

## Shipped — 2026-09-22: the rest — teams told, transcripts, rename, phone boards, chat width, console view (v0.39)

| id | shipped as |
|---|---|
| K-3 | `boards::upsert_and_notify` / `delete_and_notify` on both write paths (API and peer merge): one `notice` per local agent whose board-mates changed, thread `board:<id>`. |
| S-5 | The history drawer is the name's *transcripts*: `TranscriptsPanel` over the shared `sessionRows.tsx` (rows and verbs moved out of Library.tsx); *branched from @x* in words. |
| S-6 | Adoption verbs on the row: a branch-of row's chooser offers *move @parent here* / a new name, ⋯ offers *ignore*; the bell card stays. |
| S-8 | `POST /agents/{name}/rename` (`Store::rename_agent` follows every table incl. board panes and links; refused while running); "rename this name…" in the ⋯ setup group with an inline field. |
| Q-5 | The phone board's strip: numbered pane chips with the waiting pip, one pane open; the note says layout editing is a desktop verb. |
| chat | Both parties fill the view; opposite gutters say who spoke (`--chat-gutter`). |
| console | The console render mode as a terminal: prompt column, hairline turn ends, ruled tool cards. |

## Shipped — 2026-09-22: polish — the console as a crafted studio (L, v0.38)

| id | shipped as |
|---|---|
| L | Token layer with aliases; type scale + label floor; `.btn` system, styled selects, `--surface-input`; chips by signal; `.row-item`, `.table`, `.empty`; one popover skin + motion; drift removed from every page sheet; status bar zones + presence strip + drawn bell; theme in the palette; session bar surface + busy hairline; tool cards in the bubble column; boards square, pane cluster trimmed, `pane` group in ⋯; notices inbox + settings fold; Now column + kind chips; Mesh onboarding folded; Usage segs labelled; History controls clustered; phone status bar reduced. See PROPOSALS-2026-09-L.md §6. |
| draft | One composer draft per session per console (page, any board pane); mounted views follow each other. |
| solo | `bare@repo@<hostname>` resolves as local on a node with no mesh (board panes made by hand or synced). |
| L-x (v0.38.1) | Slash autocomplete grouped by source (commands · plugins · skills); the Mesh map's agents as rail-style pills (presence dot + bare name, two per row); need-card verbs on their own line on phones; the question, answer, skip, always-allow and charter buttons on the button system's heights. |

## Shipped — 2026-09-22: start and stay; a board is a team (K-1, K-2, v0.37)

| id | shipped as |
|---|---|
| K-1 | "stay here after starting a session" on the Mesh page (per browser, per mesh profile); every start path honours it; a *started:* strip of links. |
| K-2 | `Neighborhood.boards` from the board rows; charter + `bus_status` line; in-neighborhood; bare names resolve across a board. |

## Shipped — 2026-09-21: names, transcripts and the branch verb (S-1..S-4, S-7, v0.36)

| id | shipped as |
|---|---|
| S-1 | The branch card on every entry to the verb (⎇, ⋯ row, `/branch`, `/fork`, `/branch <name>`, palette): move preselected bare, new-agent preselected with a name; `<name>-N` prefilled and selected; the button says the outcome; taken names rejected inline; `now` skips the card (`ui/src/branchCard.tsx`). |
| S-2 | `branch_agent` forks first and bookmarks after; a failed fork revives the name in place and says so; `fork_pending` on the agent → "no turn yet" in the bar; `POST /agents/{name}/branch/undo` before the first turn, offered beside the confirmation. |
| S-3 | `sessions_json` (node + federation) carries `agent`/`agents`/`state`/`label`/`bookmark_id`/`agent_live`/`branch_of`/`adoption_id`; titles cleaned of command markup; the Mesh list grouped by name with one primary verb (open / revive / resume…) and ⋯ (ignore branch, forget earlier point); two-line rows on phones. |
| S-4 | `POST /agents/{name}/move-to`; bookmark-resume without `as` folds into it; the adoption card says "move @x here"; the Mesh chooser offers "move a name here". |
| S-7 | Spawn refuses a resume onto another name's current transcript; the Mesh row never offers it; the list marks a transcript with two names. |
| v0.36.1 | A split (and move-to, bookmark-resume, undo) on a peer's agent came back with the peer's bare key, so the console opened a name this node did not have ("no agent named …", the operator's first-week error); `proxy_agent` qualifies it with the node; the rail refreshes before opening the new agent. |
| v0.36.2 | The operator's store showed three names with `fork_pending` on one transcript — branches that never took a turn because the console opened the wrong name (v0.36.1). Now the parent's Mesh row lists branches *waiting for a first turn* with links; the bar offers *undo branch* whenever a name is a pending fork (refused for a split: stop it instead). |

## Shipped — 2026-09-19: the whole console on a phone (Q-1..Q-4, v0.35)

PROPOSALS-2026-09-I.md; CONSOLE_APP.md §4. The audit: Plugins, Usage,
the palette and hover-only details were unreachable on a phone. A More
sheet in the bottom bar, a ⌘ button for the palette, a verbs group in
the session sheet, tap-to-reveal, and phone layouts for the Plugins
page. Q-5 (stacked boards) is the open design.

## Shipped — 2026-09-16: delivery that always lands, on the record (B-1..B-4, v0.34)

PROPOSALS-2026-09-H.md; DESIGN.md §4.2. Every bus message writes now,
idle or busy, as the operator's does; urgency advisory; the node records
every write and completes the transcript from it; merged lines split on
`[aspen bus end]`; a boundary guard nudges when the harness holds input
past a turn end; bus bubbles collapse to sender + first line.

## Shipped — 2026-09-15: several meshes, tier 2 (F-6..F-8, v0.33)

PROPOSALS-2026-09-F.md §8; CONSOLE_APP.md §7. Live switch (the app
remounts on the switch generation, the tunnel restarts; transcript
caches key by profile), peek (a reader per mesh not in view; the
switcher shows needs-you counts, nothing waiting, or unreachable), and
the console's name in a mesh chosen at identity creation.

## Shipped — 2026-09-15: the session menu's second wave (U-5..U-7, v0.32)

PROPOSALS-2026-09-G.md §7. Panels are real popovers (no mouse-leave
close; Esc, outside click, ×); every menu entry is a palette command
(models, modes, render, each panel); `/plugins`, `/artifacts`,
`/activity`, `/recap` in the composer. Also v0.31.1–.5: menu close,
panels beside the menu, rail activity pip, recap on demand, recap for
remote sessions.

## Shipped — 2026-09-15: the top of a session — one row, one menu (U-1..U-4, v0.31)

PROPOSALS-2026-09-G.md; SESSION_BAR.md. One session bar shared by the
page and a board pane (`ui/src/sessionBar.tsx`): presence as one glyph,
name, harness chip; the context meter and the model in use as readouts;
interrupt, branch and stop as icons; one ⋯ menu — setup, inspect, move —
with badges for what it folds away, Esc/outside-click/arrow keys, a
bottom sheet on phones. Every menu row is a palette command from the
same registry (`sessionCommands.ts`). The board's pane bar is gone for
session panes; the pane's number and layout buttons ride the bar.

## Shipped — 2026-09-15: the drain gate defends work, not idleness (v0.30)

SERVICING.md §4, §7. The quiet gate waited for every session to have
been idle five minutes and nothing spawned in that time — on a busy node
some session had always just finished, so the operator always ended up
at `aspen update --restart`. Now it waits only on a turn in flight, an
open prompt, a shell task whose process still runs, or a running
subagent. And *update fleet* no longer marks this node done at the
request: it shows as current, draining, until the updater launches.

## Shipped — 2026-09-15: one console, several meshes (F-1..F-5, v0.29)

PROPOSALS-2026-09-F.md; CONSOLE_APP.md §7. Profiles (one mesh as the
hosted console sees it; every per-mesh key scoped, transcripts too; a
one-time migration), the mesh label and switcher in the status bar, the
Meshes page (a card per mesh, a fresh identity per mesh, direct nodes
filed by the mesh they report), push in every mesh with a console-held
sender key and `mesh=` links that switch first.

## Shipped — 2026-09-14: the plugins menu (G-1..G-6, v0.28)

Design: [PROPOSALS-2026-09-E.md](PROPOSALS-2026-09-E.md); as built:
PLUGINS.md §5–6. Plugins on the roster, the harness's own plugins shown,
per-session toggles and versions in the menu, update from the menu,
sync before spawn, content-hashed cache keys. Backlog from it: adopting
the harness's own plugins into the library; per-plugin usage; hot
reload where the harness can.

## Shipped — 2026-09-10: Web Push (D-4, v0.27)

NOTIFICATIONS.md §6: VAPID keys on the node, subscriptions per browser
with per-device kinds (needs-you by default), delivery from the node to
the browser's push service, the worker showing the notice and setting the
badge, a test button. Not built: relaying a push through a peer for a
node without outbound HTTPS.

## Shipped — 2026-09-09: the console as an app (D-1, D-2, D-3, D-10, v0.26)

Design: [PROPOSALS-2026-09-D.md](PROPOSALS-2026-09-D.md); as built:
[CONSOLE_APP.md](CONSOLE_APP.md). Installable with a dock badge and
shortcuts (D-1); a service worker for the shell and the console's own
update (D-2); the console hosted on GitHub Pages with connections to a
local node or a relay, node CORS for listed origins (D-3); a phone layout
(D-10). D-4..D-9 and D-11 above are what it left open.

## Shipped — 2026-09-09: catch me up, search, auto-start (T-1, T-2, T-3, v0.25)

Design: [PROPOSALS-2026-09-C.md](PROPOSALS-2026-09-C.md). The
"since you last looked" digest and the harness recap
(CATCH_UP_AND_SEARCH.md §1–2, T-1); text search across every session the
mesh holds with a Search page and palette fall-through (§3, T-2); user-
level auto-start on Linux/WSL, macOS and Windows with supervisor-aware
down/restart/update (AUTOSTART.md, T-3). The live-elsewhere note reads as
written and is dismissable.

## Shipped — 2026-09-08: MCP surface, session processes, mesh-wide runtime defaults (M-1, M-2, M-3, v0.24)

Design: [PROPOSALS-MCP.md](PROPOSALS-MCP.md). One round: the session's
MCP servers with status, error, tools and the harness's controls
(reconnect, enable/disable, authenticate, add), `/mcp` opening it, a
refresh that asks the harness now, notices and a fleet chip (M-1); the
status line's activity count, the details view (status, runtime,
script, output) with a stop that terminates the process, and the
session's child processes listed with a stop (M-2); harness defaults as
a synced table with per-node overrides and an effective-value panel on
the Mesh list view (M-3).

## Shipped — 2026-09-07: Codex as a second harness (H-1, v0.20–v0.23)

Design first ([PROPOSALS-HARNESSES.md](PROPOSALS-HARNESSES.md)), then
four rounds, each verified on the rig with the Claude flows re-run:
v0.20 the seam (HARNESSES.md §1–5), v0.21 the Codex adapter
(`aspen-codex`, `aspen mcp`; HARNESSES.md §6, CODEX_RUNTIME_REFERENCE.md),
v0.22 the console and the gates (HARNESSES.md §7), v0.23 the mesh
features (HARNESSES.md §8, MIGRATION.md "Harnesses"). H-2..H-9 above are
what it left open.

## Shipped — 2026-09-07 slate (S-1..S-12, v0.15–v0.19)

Design: [PROPOSALS-2026-09-B.md](PROPOSALS-2026-09-B.md).

| id | tag | ask | round |
|---|---|---|---|
| S-1 | protocol + sessions | Transcript replication, opt-in (REPLICATION.md). | v0.16 |
| S-2 | console | Fleet-wide activity in Now. | v0.15 |
| S-3 | console + protocol | Notifications: toasts, bell, webhook and command hook (NOTIFICATIONS.md). | v0.15 |
| S-4 | console + sessions | Cost and usage roll-up (USAGE.md). | v0.15 |
| S-5 | protocol + sessions | Memory convergence with a stored base and 3-way merge (MEMORY.md). | v0.16 |
| S-6 | protocol | Hybrid logical clock for mesh-wide rows (SYNC.md §3). | v0.16 |
| S-7 | sessions + console | Session templates (PLUGINS.md §templates). | v0.17 |
| S-8 | servicing + console | Evacuate a node, bring it here, preflight readout (MIGRATION.md). | v0.17 |
| S-9 | protocol | Multi-mesh membership for one node (MESHES.md). Closes P-1. | v0.18 |
| S-10 | protocol + console | Console through the relay (RELAY.md §11). Closes P-4 and P-5 (`hint: wsl-nat`). | v0.18 |
| S-11 | console + protocol | Pair mode on boards (BOARDS.md §8). | v0.19 |
| S-12 | console | Task notifications collapsed to summary cards. | v0.15 |

S-1, S-5 and S-8 together close B-5b (migration phases 3–4). H-10
(direct-link keepalive, from the 2026-09-08 hang audit) shipped in
v0.23.3 as link liveness for every link kind (RELAY.md §8.1).

## Shipped — 2026-09-06/07: the console round (B-1..B-8, v0.10–v0.14)

Design: [PROPOSALS-2026-09.md](PROPOSALS-2026-09.md).

| id | tag | ask | round |
|---|---|---|---|
| B-1 | console | Composer drafts persist. | v0.10 |
| B-2 | console | Tool calls live while running, summary after, click to expand. | v0.10 |
| B-3 | console + protocol | Open what the agent points at, from any node (the viewer). | v0.10 |
| B-4 | console + sessions | Paste attachments inline. | v0.10 |
| B-6 | console | Boards (BOARDS.md). | v0.12 |
| B-7 | protocol + sessions + console | Plugins: a mesh-managed library, activated by scope (PLUGINS.md). | v0.13 |
| B-8 | sessions + console | Activity: tasks, monitors, subagents, workflows (ACTIVITY.md). | v0.14 |
