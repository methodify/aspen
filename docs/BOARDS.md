# Boards: layouts of sessions across the estate

**Status:** design reference for what is built (2026-09-07, v0.12).
Proposal: PROPOSALS-2026-09.md §6. Code: `ui/src/pages/Board.tsx`
(page, split renderer, picker, boards list), the pane mode of
`SessionView` in `ui/src/pages/Session.tsx`, the `boards` table and sync
in `crates/aspen-node/src/store.rs` and `federation.rs`, routes in
`crates/aspen/src/api.rs`.

## 1. The object

A board is a named **split tree**: a node is a split (row or column,
with percentage sizes) or a pane. Panes are references — a session by
its full address (`main@hub@anindor-wsl`), an artifact viewer (agent +
path), or empty. A session may sit in any number of boards; each pane
mounts its own session view with its own event stream, so two panes of
one session are two independent views of one transcript.

```
Board { id, name, layout: Node, query?: DynamicQuery, updated_at, deleted }
Node  = { kind:"split", id, dir:"row"|"col", sizes:[%], children:[Node] }
      | { kind:"session", id, agent }
      | { kind:"view",    id, agent, path }
      | { kind:"empty",   id }
```

**Boards ride the mesh.** They are stored on the node (`boards` table;
deletes are tombstones with a bumped `updated_at`). Every roster carries
a digest for each project the peer may read, over its board, work items,
and file entries; when one differs, the receiver pulls that project's
differing parts (`project_pull`, API.md) and merges them **last writer
wins per field**. A change on any node reaches
every node within a roster tick, and every console shows one set of
desks. `PUT /api/boards/{id}` and `DELETE` on the console's node are the
only writes; a delete propagates as a tombstone.

## 2. Editing

- **Presets** on the boards page: `1`, `1 | 2`, `1 / 2`, `1 | 2/3`,
  `2 × 2`, `main + stack`. A new board's panes are empty; each offers
  *choose a session…* (a picker over the fleet, remote nodes included,
  with state dots and *needs you* chips) or an artifact viewer by agent
  and path. Sessions also drop onto a pane.
- **Dividers** drag (pointer events, 10% minimum per side); double-click
  equalizes. **Split right / split down**, **close** (a split left with
  one child collapses), **swap** by dragging one pane's bar onto
  another, **change** what a pane shows (⋯), **zoom** a pane to fill the
  board and back (`alt+z`).
- **Add to board** from any session page: *board ▾* lists the ordinary
  boards; *add* fills the first empty pane or splits right; ⫿ / ⫽ split
  the whole board right or down.
- The name is edited in place; **export** copies the board's JSON; the
  boards page **imports** JSON into a new id.
- Below 900px the board becomes **tabs** across the top, one pane
  visible; the layout is untouched.

## 3. Working in a board

- **Focus.** One pane has focus (its border says so); its composer holds
  the keyboard. Click, `alt+1…9` by pane order, or `alt+arrows` by
  screen position. The session view's own hotkeys are inactive on the
  board route; the board's live in the `board` scope and appear in the
  palette. `alt` was chosen over `ctrl`+digit, which browsers own.
- **Compact panes.** Vertical space is the scarce thing in a pane, so
  a session pane has one row: the session bar (SESSION_BAR.md) with the
  pane's number first and the pane's layout buttons after a hairline at
  the end — pair ⇄, open as a page ↗, zoom ⤢, change contents ⇅, split
  ⫿ ⫽, close ×. The bar is what you drag to swap panes. Everything the
  old control row held is in the bar's ⋯ menu. (v0.31; before that the
  chrome was two rows plus a pane bar.)
- **Cached transcripts.** A session view keeps its transcript state
  across mounts (zoom, navigation, the same session in two boards). On
  return it shows the cached state at once and fetches only the items
  after its last user line (`GET …/transcript?after=<uuid>`, also over
  the mesh); if that line is gone it refetches everything. The cache
  lives in memory for the page and in IndexedDB across page loads
  (saved at every turn end, on unmount, and on `pagehide`; ≤8 MB per
  agent), so a reload also asks only for the tail. No more "no
  transcript yet" flash and no full re-transfer per zoom or reload.
- **Hotkeys**: `b` goes to Boards, `[` collapses or expands the rail —
  both registered in the global scope, so the `?` help lists them from
  the registry like everything else. The narrow rail shows sessions as
  two-letter glyphs colored by presence.
- **The rail collapses** («/» at its top) to a strip of keys and dots,
  remembered per browser.
- **Attention.** The board polls open prompts (the needs endpoint) every
  3 s; a pane whose agent is waiting gets a red border and a *needs you*
  chip; `alt+.` cycles focus through them.
- **Broadcast.** A header toggle, confirmed inline the first time on a
  board: after the focused pane sends, the same text goes to every other
  session pane (`sendMessage` per pane, best effort). Every session pane
  shows a *bcast* chip while it is on. Off by default.
- **Drafts** are per pane (`aspen.draft.<agent>.<board>:<pane>`), so two
  panes of one session keep separate drafts.
- **Viewer panes** are the artifact viewer embedded: a report or log the
  agent keeps writing, beside the session writing it.

## 4. Dynamic boards

A board with a `query` computes its panes from the fleet on every roster
poll: `state` (busy / live / needs attention / any), `node`, `channel`,
`name contains`, laid out as a grid by count or main + stack (with the
panes needing attention first). Panes come and go with the fleet;
editing is locked. **pin** freezes the current membership into an
ordinary board. Built-in uses: everything busy now; one repo across
nodes; needs attention (empty when all is well); everything on a node.

## 5. A fix that fell out

Testing copy-then-board exposed that a session **forked** (branch, copy)
holds its parent's id until the runtime announces its own on the first
turn; a daemon restart in that window revived it in place on the
**parent's** transcript — two writers. Rows now carry `fork_pending`,
set at a forking spawn and cleared when the runtime announces the new
id; a revive while it is set forks again. Verified: copy, restart before
any turn, first turn → its own id and file.

## 6. Verified (rig, 2026-09-07)

A `1 | 2` board on j2 filled with two j1 sessions through the picker;
both live and streaming; focus and per-pane composers; the board synced
to j1 and r within a roster tick; broadcast from pane 2 reached both
agents (each answered with its own name); inline confirmations (no
browser dialogs). Dynamic boards, zoom, tabs and drag were exercised by
hand.

## 7. Not built

Pane-to-pane text drag; per-repo default boards; capturing per-pane render mode in the layout;
a Flow pane filtered to the board's agents (the artifact viewer and
session panes are the two kinds).

## 8. Pair mode (v0.19)

Two panes' sessions joined on a bus thread (PROPOSALS-2026-09-B §11).
Click ⇄ on a session pane, then ⇄ on another: the board records the
pair (`Board.pairs: [[paneA, paneB]]`, synced with the board), a two-way
**link** is declared between the two agents (purpose: "paired on board
…", so `bus_status` explains it to them), and each gets a `notice` on
the bus naming the other and the thread id `pair:<board>:<a>:<b>`, with
the ask to carry that thread on `bus_send`. A **thread strip** appears
under the panes for each pair: what the two say to each other (rows on
the thread, or between the two at all), live every 3 s, with a composer
that posts to both on the thread. A **mirror** toggle per pair also
sends what the operator types in either paired pane to the partner as
operator mail on the thread. Paired panes carry a ⇄ chip; *unpair*
removes the pair, the strip and the link (the messages stay in Flow).

Verified (rig, 2026-09-07): two sessions paired on a board; both
received the notice, the link appeared in the Mesh list, and a message
one sent to the other with the thread showed in the strip; *send to
both* reached both; unpair removed the link.

## 9. A board is a team (v0.37)

Every session pane on a board is a **board-mate** of every other: the
agents' neighborhood (topology.rs, `Neighborhood.boards`) includes them,
so the charter at spawn and `bus_status` say *On the operator's board
"dw" with @arch, @pdt@lt-bryon-win — they are your team for it*, closed
topology admits them, and bare names resolve across the board the way
they do across a link. It is derived from the board rows every node
holds, never stored, so editing the board is editing the team; dynamic
boards do not count. A running agent is told (K-3, v0.39): when a board's session panes
change — by a write here or a merge from a peer — every local agent
whose set of board-mates changed gets one `notice` from the operator on
thread `board:<id>` ("@x joined. With you now: …", "you are no longer on
the board …"); layout-only edits send nothing. Under always-lands
delivery that is one turn per affected agent per membership change.


## 10. A board at a glance (v0.48)

A board's members are its session panes (a laid-out board) or whatever its
fleet query matches (a dynamic one); `ui/src/boardStatus.ts` resolves
them — a pane naming `bare@repo@<this node>` is the local session — and
counts busy, live-and-idle, down (a pane naming a session this console
cannot see counts as down), waiting on the operator, and running
background work.

- **The board meter** (`BoardMeter`): one bar per member, busy first — a
  busy member's bar dances like the session meter, a live idle one stands
  full, a stopped one lies flat. Past six members the bars are shared in
  proportion, never dropping a state that is present. A board with no
  members shows the flat line. Reduced motion stills the bars.
- **The rail**: each board row's icon is its meter (in the narrow rail too);
  the name dims when nothing on it runs; the pips say who waits on you
  (red) and who runs background work (green); the title spells it out
  ("1 busy · 1 idle · 1 down · 1 with background work").
- **Now**: a *Boards* band above the fleet — one tile per board with
  members, working ones first: meter, name, counts, the waiting pip.
- **The Boards page**: each card carries the meter and the counts.
- **A board's header**: the meter and the counts, and **start the stopped
  (n)** on a laid-out board — revives every member that is down; a member
  the one-writer gate holds back is named, to open and decide.

## 11. The bench and tabs (v0.51, PROPOSALS-2026-10-T)

A board is a project's roster. Members sit on the **stage** (the panes)
or the **bench** (`Board.bench: [{agent, at, slot?}]`, synced with the
board); both are the team. `topology::board_panes` reads the bench beside
the layout, so benching or bringing back changes no one's board-mates and
sends no notice.

- **Bench a pane** with ⤓ on its bar. **×** on a session pane asks:
  *bench @x* or *remove from team* (the old close, which tells the
  board-mates). Empty and viewer panes close at once.
- **The bench strip** runs along the bottom: the member's meter, its
  name, how long since it last worked (`Agent.last_active`), a red pip
  when it waits on the operator, a green one for background work, and an
  accent dot when it wrote since the operator last had it in view. Waiting
  members sort first, then the most recent. It folds (`bench (n) ▸`),
  remembered per board on this console.
- **Peek**: click a chip and the member opens in a side sheet over the
  board, with its full view (transcript, composer, permission cards). The
  layout does not move. `esc` closes it; ⤒ brings it back onto the board.
- **Bring back** (⤒ on a chip or in the sheet): to the slot it left if
  that split still exists, else into the first empty pane, else beside
  the pane with the most room. **Drag** a chip onto a pane to swap them.
  An empty pane offers the bench's members. Adding a benched member to the
  board from a session's *board ▾* brings it back the same way.
- *Start the stopped* starts stage members only. The header counts the
  whole team and adds `· n benched`.
- **Tabs** (`layout | tabs` in the header): one member at full size, a
  strip to switch: stage members in layout order, then the bench, dimmer
  and dashed. Each tab has its number (`alt+1…9`), meter, waiting pip and
  unread dot; `alt+[` and `alt+]` step. The last three tabs stay mounted,
  so switching is instant. The choice is remembered per board on this
  console, the last choice the default for a board never set. Below
  900px a board is always tabs: one strip on every screen.
- **The strip's pin** (PROPOSALS-2026-12-D, decision 16): pinned (the
  default) the strip sits above the desk. Unpinned it is hidden, and
  hovering, focusing or selecting **Desk** shows it over the desk, under
  the tab, like a menu; picking a tab hides it again. The pin is at the
  strip's right end and in the header's ⋯, remembered per console. In
  Tabs a pane's head keeps branch, stop and ⋯; zoom, split and close are
  Layout's.
- **+ at the end of the strip** adds a member without leaving tabs
  (v0.51.1): the board's picker ("Add to the board") lists the fleet,
  marks who is on the board already, and starts a **new agent** in any
  repo on the mesh (name, then start, through the trust gate). The member
  joins the layout without asking where (`placePane`: the first empty
  pane, else beside the pane with the most room), so layout view stays
  usable, and its tab opens. Picking a benched member brings it back; one
  already on the stage just shows.
- A rename or a fold of names (`keep-transcript`, `merge`) rewrites bench
  entries like panes. An older node drops `bench` from boards it rewrites,
  and a board saved without the field keeps the stored bench, so a stale
  console cannot wipe it.

Code: `ui/src/boardOps.ts` (`benchPane`, `unbench`, `benchSwap`,
`stageBench`, with tests), `ui/src/pages/Board.tsx` (strip, sheet, tabs),
`crates/aspen-node/src/topology.rs` (`bench_agents`).

**Tab order** (v0.52, PROPOSALS-2026-10-U §U-4). `Board.tab_order` (agent
addresses, or `pane:<id>` for a viewer or empty pane) orders the tabs;
members it does not name follow in layout order, and the stage and the
bench keep their sections. Drag a tab along the strip (an accent bar
shows where it lands) or press `alt+shift+[` / `]` to move the active
one. The layout does not move. Synced with the board; a board saved
without the field keeps the stored order; rename and the name fold
rewrite it.

**Board keys work** (v0.52). The hotkey matcher refused every `alt`
chord, so `alt+1…9`, `alt+arrows`, `alt+z`, `alt+.` and `alt+[ ]` never
fired. Chords now compare the physical key (`e.code`): a Mac types `¡`
for `alt+1`, and shift turns `[` into `{`.

## 12. Boards become projects (v0.53, PROPOSALS-2026-11-A)

A board is now a **project**: a place for work, its layout the **desk**.

- **Fields:** `status` (active · paused · archived), `charter` (to every member), `notes` (the
  operator's only), `rail` (`{shown, order}`, synced), beside the desk's layout, bench, tab order
  and pairs.
- **The page** (`/project/{id}`, `/board/{id}` still works) has three views, the choice in the URL
  (`?view=`): **Desk** (as before), **Brief** (`?view=brief`: the charter, rendered and edited in
  place; the decisions with the box that posts to the team or posts and pins; the team with each
  member's role, node, state, and desk or bench, and remove; the project's events, one line each;
  your notes, folded) and **Files**. The header's **Search project** (`/`) is `?view=search`. The
  old `?view=team`, `charter` and `activity` open Brief (PROPOSALS-2026-12-D, W4). The header's ⋯
  holds *show in the column*, *pause* / *archive* / *resume*, *stop all*, broadcast, and the tab
  strip's pin.
- **Status:** paused keeps the members, says nothing more until it resumes, and leaves the rail;
  archived is read-only and no one's team (`board_panes` is empty).
- **Charter layering:** each project an agent is on adds a block to its instructions at spawn (the
  team, then the charter, capped at 8 KB), between the harness's prompt and the agent's own charter;
  `bus_status` shows the same.
- **Ambient notices** (`urgency = "ambient"`): every lifecycle notice (joined, left, charter, status)
  waits for the next thing written to the agent and never wakes it. Aspen's alone: `bus_send` does
  not offer it. The `messages` table is rebuilt once to allow it.
  - Before they go out, `settle.rs` compares them with how things stand. A work notice whose item no
    longer needs what it says is left out (`delivered_via` is `outdated`), the requests that still
    wait become one notice, and joined and left notices become the difference that remains. One that
    waited more than an hour says when it was written. What a person or an agent wrote isn't touched.
- **Sync:** field by field with hybrid-clock stamps; the console writes patches. A rename or a name
  fold stamps the fields it rewrites.
- **The rail** lists active projects in their synced order; the Projects page (`/projects`) groups
  them (in the rail, drag to order; not in the rail; paused; archived) with an *in rail* toggle on
  each. A hidden project with someone waiting on the operator shows as *hidden · N waiting*.

## 13. A project the team shares (v0.54, PROPOSALS-2026-11-A §5)

- **Agent tools** (beside the bus tools, both harnesses): `project_list`, `project_get` (charter,
  team with roles, nodes and states, decisions, the folder), `project_post` (one post to every other
  member on thread `project:<id>`, `normal` or `notice`; `kind: "decision"` also pins it),
  `project_files`, `project_read`, `project_write`, `project_delete`, and since v0.64
  `project_pin` / `project_unpin` (a file or folder in the agent's own repo). `project_get` lists
  the pins; `project_read 'pin:<id>[/sub/path]'` reads through one from any node: through a member
  of that repo on its node, by the `file_stat` / `file_list` / `file_read` ops, so a pin serves only
  what that member's file space does (PROPOSALS-2026-12-E). A project is named by id or
  name; an agent on one project may leave it out. `bus_status` and the spawn instructions name the
  folder.
- **The team thread** shows in Flow, on the project's thread, gathered from every reachable node (a
  post lives on its sender's node and each recipient's). The operator posts from Brief.
- **Decisions** are a synced set (`decisions`, merged by id; an unpin is a later edit). Pinned ones
  are listed in Brief and in every new member's briefing.
- **The briefing:** a member's joining notice (ambient) carries the charter, the team with roles,
  the decisions, the folder and the file list.
- **Project files:** a manifest synced like boards (per-path entries with revisions, ancestors and
  the last 10 versions) and content-addressed blobs (`<data>/blobs/`), pulled in 1 MB pieces.
  - On a node with a member, a real folder `<data>/projects/<id>/`, linked into each local member's
    repo as `.aspen/projects/<slug>` (a symlink; a junction on Windows) with `/.aspen/` added to
    `.git/info/exclude`. The link goes when the repo has no member left; only Aspen's own links
    are removed.
  - The folder is scanned every 3 s: a change there is a version (by the node's only member, or the
    one mid-turn, else `(folder on <node>)`); a file removed there is deleted. Editor droppings are
    ignored.
  - Two writes to one path made apart: the later `(at, rev)` keeps the name, the other is kept as
    `name (from @x).ext`, marked *both kept*. A write on top of a version this folder had not seen
    yet is kept beside it the same way.
  - 64 MB per project; relative paths only; nothing is made executable.
  - Members (not the writer) get one ambient digest that grows while it waits, a line per path.
  - The console's Files view lists, previews (text, images), edits text, uploads (button or drop),
    downloads, deletes and restores from a path's history.
- **Search** within a project: its files (by line), its team thread, and its members' transcripts
  (the mesh search, narrowed to the team).
- **Project templates:** *save as template* takes the charter and each member's role (name, repo,
  node, harness, effort, charter); *New project from a template* makes the project and starts each
  role on its node (`POST /api/templates/{id}/spawn {role}`), placing it on the desk. Session-template
  pickers leave project templates out.
- **On a phone** (≤ 720 px) the project header is two rows: where (projects / name, status), how
  the team is, and ⋯; then the views in one scrolling row. Pause, archive, the rail, starting the
  stopped and broadcast move into ⋯ (a bottom sheet); save as template, export and delete live there
  at every width. A pane's bar shows the bare name and drops the layout verbs (the tab names the
  member), and the catch-up recap folds to three lines (tap for all).
- **The desk, at a glance** (v0.55): Brief's team counts who is on the team and who is on the
  desk, and each member has *desk* and *bench*: bench keeps it on the team, briefed and on the
  thread; desk brings it back where it sat.

## 14. Linked folders (v0.61, PROPOSALS-2026-12-C)

A project can keep a folder on one node in sync with its files under a prefix, for example a
SharePoint library that OneDrive syncs to a Windows folder: project `sharepoint/…` ↔ the folder.
Link one from **Files → link a folder…**; the node that has the folder checks and approves it,
and only links that node approved are synced. A delete made on the mesh waits for you to confirm
it before the folder's copy goes (unless the link mirrors deletes); a delete made in the folder
reaches the project. Office lock files, OneDrive's conflict copies, and cloud-only placeholders
are left out; a linked folder has its own size limit (2 GB by default).

To change a linked folder's display name, its size limit, or what a delete on the mesh does, use
**settings…** on its row in Files. The node, the folder, and the project folder it fills stay as
they are: to change one, unlink the folder and link it again. If you turn deletes on while some
already wait, you choose whether to delete those files from the folder or go on deciding on each
one. A file that can't be deleted, for example because it is open in Office, is tried again at the
next check. The folder's node must be on a version that has these settings, and must be reachable.

## 15. Project work (v0.67, PROPOSALS-2026-12-G)

A project holds its team's work, its memory, and a watch over its members. Work items and
memory are each turned on or off in the project's settings (**Settings…** in its ⋯ menu, or
**Settings → Projects**): a project made on v0.67 or later starts
with both on, and one from before starts with both off.

- **Work.** The **Work** tab lists the project's items: what to do, with a priority (0 is most
  urgent), a kind (task, bug or question), who it is for, what it waits on, and notes. An item is
  ready when it is open, nothing open blocks it, and it is not deferred. Members list, add, claim,
  update and close items with the `work_*` tools; you do it in the tab. Items sync to every node.
  To bring in a Beads project, use **import from Beads…** with its `issues.jsonl`; **export**
  downloads the items in the same format.
- **Requests from other projects.** An agent asks a project it isn't on for work with
  `work_request` (the project, a title, and a body). To do the same from the console, use **ask
  another project…** in the Work tab. The request lands in that project's ledger as kind
  `request`, with who sent it and from which project. It is never ready, so nobody takes it. A
  member accepts it (`work_accept`) or declines it with a reason (`work_decline`), or you do it in
  the **Requests** section at the top of the Work tab. Accepted, it becomes an ordinary item. The
  sender is told when it is accepted or declined, and again when an accepted request is closed. An
  agent sees where its requests stand with `work_list` (`which: "sent"`); the sending project's
  Work tab lists them under **Sent**.
- **Taking work.** To have members start on the next item themselves, turn on **Members take ready work** in the project's settings, and choose what they take:
  assigned, then ready, or assigned only. An agent's ⋯ menu can set it on or off for that agent.
  A member takes one item at a time. An item with parts that aren't done is a heading, so holding
  it in progress doesn't stop the member from taking the parts. No member is given a heading while a
  part is open. When the last part is done, the heading's assignee gets it, to check the whole and
  close it, or to add what's missing.
- **Outlines.** For work that is planned and not detailed enough to start, give the item the label
  `outline`. No member is given it until someone takes the label off or adds its parts.
- **Members that stop.** An agent can end its turn with "next I'll do X" and then wait, with
  nothing to wake it. To have Aspen ask it to go on, turn on **Ask a member who stopped partway to go
  on** in the project's settings, and choose how long the member is idle first
  (5 minutes unless you change it). Aspen sends one message: go on, or say on the item what you're
  waiting for and set it to blocked. The message says that it isn't an answer or an approval from
  you. If the member stops again and the item hasn't changed, you get a notice, and Aspen sends
  nothing more until you write to the member or the item changes. After three messages in a row
  without a word from you, you get the notice even if the item changed.

  Aspen doesn't ask a member that has work or a monitor running in the background, a wake-up or a
  schedule of its own, queued messages, a question open for you, or a usage limit, or one whose
  turn you stopped. A server that a member left running in the background counts as background
  work. Aspen can't see a message you're still writing.
- **Memory.** Notes the team keeps (Brief → **Memory**, or `project_remember`): every member
  carries them in its start instructions, within a budget. Past the budget the oldest are left
  out of the instructions, and `project_recall` still finds them.
- **Search.** Each node keeps a full-text index of its transcripts, project files, Brief,
  decisions, work items, memory, and bus messages. To search a project, use **Search project** in
  its title bar; results are ranked, and each opens where it lives. Members use
  `project_search` (project, query, and optionally kind and limit) and get the same results.
  Work items and memory are left out of the index while the project has them turned off.
- **The goal.** What must be true when the work is done, who leads, and whose move it is: GOALS.md.
- **The watch.** A member that may be stuck shows a mark (`quiet 16m`, `Bash running 40m`,
  `retrying ×4`) on its card, row and status line, with **stuck or thinking?** beside it, and you
  get a notice. When the last running member stops, you get one notice for the project. The
  project's settings say when a member counts as quiet and when a tool call counts as long.

## 16. The team's project and each person's desk (Proposal 2026-12-J §4.4, J4)

A project splits in two:

| Part | Fields | Syncs to |
|---|---|---|
| The project, shared | `name`, `status`, `charter`, `notes`, `settings`, `decisions`, `memory`, `pins`, `roots`, `links`, `mesh`, `creator`, and `agents` | the project's holders |
| A desk, one per project and person | `layout`, `tab_order`, `rail`, `pairs`, and where each benched pane sat | that person's nodes and consoles, and the project's `service` holders |

- **Who is on a project** is its `agents` list: `{id, agent, node, person,
  added_by, at, edited, removed?}`, merged as a set by `id` (the agent's
  address). A desk's layout no longer decides it. Adding or removing your
  own person's agent needs `agent.run.read` or `agent.run.write` on the
  project, and removing it only `project.read`; anyone else's
  needs `project.admin`. A peer's entry must be true to its sender:
  `person` is the sending node's person and `node` one of that person's
  nodes, both read from certificates, or the entry is refused (`authz.rs`
  `agent_entry_allowed`).
- **The bench is derived:** the project's agents that aren't on your desk's
  layout. Another member's new agent appears on your bench.
- **A dynamic board** (`query`) is a desk with no project: only its
  creator's nodes hold it.
- **Desks** live in the `desks` table, keyed by project and person (`owner`
  for the mesh's owner, and for everyone before people). A roster carries
  `desks: {"<project> <person>": digest}`, cut to that person's nodes and
  the project's `service` holders; `desk_pull {project, person}` fetches
  one. A node takes a desk from a node of its person, the project's
  `service` holder, or the mesh owner's node (which serves any member's
  console).
- **The console doesn't change.** `GET /api/boards` serves each project
  with the caller's desk and derived bench. `PUT /api/boards/{id}` splits a
  patch: desk fields go to the caller's desk, and a change to its panes or
  bench becomes `agents` entries. A patch that sends `bench` says who is on
  the project; one that sends only `layout` can add members, never remove
  them.
- **The migration** runs once at node start: each board's desk fields
  become the owner's desk, and its panes and bench its `agents`. With one
  person the console reads what it read before. A node before J4 gets each
  board with the owner's desk (mesh op `boards`), and its whole-table
  boards are taken as the owner's desk.

**Verified (rig, 2026-12-21).** j2 (the owner's), j8 (Ana's node), and j7c
(Ana's console node). After the migration, all six of j2's projects read
the same to the owner as before. Ana's layout and tabs saved on j7c reached
j8 in under a second and back; j2 kept no desk of Ana's; and the owner's
desk on j2 stayed as it was, and its tab order didn't reach Ana's desk.
