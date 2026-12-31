# Servicing: updates, drain, inventory, rollout

**Status:** design reference for what is built (2026-09-03). Companion to
DESIGN.md §8.2 (release authenticity) and §8.1 (what a peer may do).

A fleet of daemons on several machines has to be *serviced*: told a new
version exists, moved onto it without losing work, watched while it comes
back, and put back if it doesn't — from one console, without a shell on
every box. This document is the model for that. The auto-updater is its
first consumer; drain, inventory, and remote logs are the primitives it
introduced, and they are reused by anything that has to take a node out of
service for a moment.

---

## 1. Knowing: the release check

Each node checks the release channel **for itself**: at daemon start (after
a short delay), every 6 hours, on an operator request, and on a *hint* from
a peer (§6). The check fetches release metadata (`releases/latest`, or a
pinned tag) and records:

```
ReleaseInfo { version, tag, published_at, notes }      // the newest release seen
CheckResult { at, ok, error }                          // the last attempt
```

`notes` is the release body — the console shows it, so "v0.4.0 available"
carries what changed. `behind` is true when the release is newer than the
running binary (numeric semver compare; prereleases are not fetched).

While the repo is private the daemon inherits `GITHUB_TOKEN`/`GH_TOKEN`
from the shell that ran `aspen up`. Public repos need no token. Overrides
(`ASPEN_RELEASE_REPO`, `ASPEN_GITHUB_API`) are honored exactly as by
`aspen update`, so tests can point a daemon at a fake server.

## 2. The policy

Three knobs, per node, in `settings.json` under `update`:

| knob | values | meaning |
|---|---|---|
| `mode` | `notify` (default) · `auto` | notify = check and badge, never apply. auto = apply when the gates in §4 pass |
| `window` | none · `"HH:MM-HH:MM"` (node-local time) | if set, `auto` only fires inside it; wrapping windows (`22:00-06:00`) are fine |
| `soak` | none · a duration (`24h`, `90m`) | don't auto-apply a release younger than this — lets a bad tag be pulled before the fleet takes it |

Plus `skip`: a version to snooze (the badge goes quiet for that version;
`auto` will not apply it). And `check: false` turns the check off entirely
for a node that must never touch the network for this.

Why not "immediate"? A restart interrupts any turn in flight — the tool
call is lost, the session resumes at its last completed message. "Install
regardless" is therefore never what an unattended policy should do; it
exists only as a human verb (§5, *update now*).

Why no "max wait"? If `auto` is on and the node has not been quiet for 24
hours, the node **escalates** instead of forcing: the console shows the
pending update in *Needs you* with what it is waiting on. Policy never
interrupts work; it asks.

The policy is a settings mutation, not a trust mutation: `aspen config
update auto`, `PUT /api/settings` (merge), and the console all set it. The
console can also push one node's policy to every node in the mesh
(`PUT /api/update/policy` fans out over the `node_update_policy` op).

## 3. Node state: ready → draining → updating

A node is in exactly one servicing state:

```
ready                        normal operation
draining { since, by, when, waiting_on[] }
                             an update is requested; new spawns are refused
                             (409 "node is updating"); waiting for quiet
updating { since }           the updater child has been launched; the daemon
                             expects to be stopped any moment
```

`by` is who asked (`policy`, `operator`, or a peer node's name); `when` is
`quiet` or `now`. The state is visible in `/api/update`, `/api/node`, the
roster (so peers and their consoles see it), and `aspen status`.

Drain is a primitive, not an updater detail: "refuse new work, wait until
quiet, then act" is what `aspen down --drain` and a host reboot want too.
The updater is one reason to drain.

## 4. The quiet gate

Safe to restart means, **all of** (rewritten 2026-09-15, v0.30):

- no live session is mid-turn;
- no open permission prompt or question on any session (the human's answer
  would be lost across a restart);
- no session has background work still going: a shell task whose
  process is still running under the session (the ledger says what was
  started — `running_acts`, the same one that raises `activity_settled`
  — and the process tree, procs.rs, says whether it is still going,
  because the harness records a background task's end only at the next
  turn, so a finished-but-unconsumed task would otherwise hold the gate
  until someone spoke to the session); or a subagent the ledger shows
  running (in-process, nothing to corroborate, the ledger is trusted);
- if a window is set: now is inside it;
- for policy-driven drains: the release has soaked (§2).

An agent under an agent host (v0.59.0, PROPOSALS-2026-12-A) is no reason to wait at all, busy or
not: it keeps running while the node restarts, open prompts included, and the new node takes it
back. A node whose agents are all hosted updates as soon as the release has soaked.

An *idle* session is not a reason to wait: a restart revives it where it
is. The first version of this gate also required every session to have
been idle for five minutes and nothing to have spawned in that time,
which on a node with a dozen chatty sessions meant *some* session had
always just finished — the node was undrainable in practice and the
operator ended up at `aspen update --restart` every time. Gone, with the
`ASPEN_QUIET_SECS` knob.

`when: now` skips the first three gates and restarts through whatever is
running (sessions are revived; in-flight turns are lost). A drain that has
waited longer than 24 hours is flagged `overdue` and surfaces in the
console's *Needs you* band.

## 5. Applying: the unattended updater

The daemon never replaces its own binary in-process. When the gate passes it
launches a detached child:

```
aspen update --restart --unattended --trigger <policy|operator|peer:NAME>
```

with stdout/stderr appended to `aspen.log`, and moves to `updating`. The
child is the same code path as an operator typing `aspen update --restart`,
which is already proven on every platform (on Windows the updater is itself
`aspen.exe`, so the rename-aside trick is exercised every time). Three
things the unattended case adds, and the attended case now gets for free:

1. **A rollback slot.** Before replacing, the previous binary is kept as
   `aspen.prev` (unix) / `aspen.exe.old` (Windows; the rename target). The
   slot is overwritten only by the *next* successful update.
2. **A health check.** After starting the new daemon the updater waits (30s)
   for `daemon.json` to carry the child's pid **and** `/api/node` to answer
   with the expected version. If either fails: stop whatever started,
   restore the slot over the binary, start the previous daemon, and report
   `rolled_back`. Nobody is at a shell for an unattended update on a remote
   node, so this is not optional. `aspen update --rollback` performs the
   same swap by hand.
3. **An outcome record.** `update-outcome.json` in the data dir:
   `{ from, to, ok, rolled_back, error, trigger, started_at, finished_at }`.
   The next daemon to start reads it, records a fleet event
   (`update_applied` / `update_failed` / `update_rolled_back`, agent
   `node`), keeps it for `/api/update`, and marks it consumed.

Fleet events for the whole lifecycle: `update_available` (once per
version), `update_requested`, `update_started`, `update_applied`,
`update_failed`, `update_rolled_back`, `update_cancelled`. History shows
them like any other event; a remote node's failure is readable from here.

`aspen up` no longer deletes `aspen.exe.old` at start — it is the slot.

A data folder has one node at a time. `aspen up` locks `node.lock` in the
folder before it touches anything else, and holds it until the node has
stopped. If a node already runs there, `aspen up` names it and ends. If
one is starting or stopping, `aspen up` waits up to 10 seconds. The system
releases the lock when the process ends, also after a crash. Agent hosts
don't hold it. A node from before v0.78 doesn't take the lock, so a newer
one can't notice it. A workspace takes no lock: its folder can be a
network share, and its controller runs one container at a time.

## 6. The mesh: hints, not authority

When a node learns of a newer release it sends `{ t: "update_hint",
version, tag }` to every linked peer. A peer treats a hint **only as a
reason to check now** (rate-limited to once a minute). It never trusts the
peer's claim of what the version is, and it never accepts bytes from a
peer: every node fetches from the release channel and verifies the
checksum itself. A compromised or stale peer can make a node *look*, not
*install*.

The roster carries each node's servicing summary (`available`, `state`,
`state_detail`, `policy mode`, and the inventory of §8), so every console
in the mesh sees the same picture without a round trip.

## 7. Remote update and rolling rollout

`node_update { when }`, `node_update_cancel`, `node_update_check`,
`node_update_policy { policy }`, `node_update_status`, `node_logs { lines }`
are node-scoped `api_req` ops, like `spawn` and `node_repo_skip`. They are
control-class — a peer makes another machine fetch and execute a binary —
but from a source that machine verifies for itself. Since Part 2 (DESIGN
§8.1) they need the node's owner (`authz.rs`): the owner's other nodes and
consoles may run them, and another person's may not. A foreign-mesh peer
never may.

**On an organization's own machine**, such as a project home, an
administrator's console may also read the update state, check now, update, and
cancel, for Aspen and for the runtimes (w-19a1). Its certificate says that it's
an administrator's (MESHES.md, **Issuer keys**). The console asks that machine
itself, because a node passes on only its owner's requests. It may not change
the update policy, read the log, dismiss a failed update, or start a rolling
update. The record says "`<name>`, administrator", with the certificate's
serial. It can't cancel an update that the organization's fleet notice started.

**Update fleet** (`POST /api/update/fleet { when }`) is a rolling rollout run
by the node whose console asked:

- one node at a time, in roster order, **this node last** so the console
  you are watching from stays up until the end. The last step is a drain
  request to this node: the rollout shows it as current, with what it is
  waiting on, until the updater launches and stops the daemon (v0.30 —
  earlier it marked itself done at the request, which read as "the fleet
  updated but not this node" while this node sat draining);
- each node is sent `node_update { when }` and then watched (its roster
  version, or `/api/node` for self) until it reports the target version, or
  15 minutes pass, in which case the rollout **stops** and reports which
  node failed — a bad release costs one node, not the mesh;
- `DELETE /api/update/fleet` stops after the node in progress;
- progress (`order`, `done`, `current`, `failed`, `stopped`) is in
  `/api/update` under `rollout`.

Serial is the default because the point of a rollout is to notice. A
parallel flag can come later.

## 8. Inventory

Servicing needs to know what is on each machine. Every node reports, in
its roster and `/api/update`:

```
inventory { os, arch, started_at, pid }
```

Uptime is `started_at`. The console's node rows show Aspen's version,
state, and uptime, and flag a version that differs. The runtimes' versions
are in section 8d.

## 8b. Machine stats (v0.63.0)

A node that answers slowly is often a busy machine: a compile or a test
run holding every core. So that you can see this without going to the
machine, every node reads its machine every 10 seconds and sends the
newest reading in its roster:

```
host { at, cpu, cores, load?[1m,5m,15m], mem_used, mem_total,
       swap_used, swap_total, uptime, top[{name, count, cpu, mem}] }
```

- `cpu` is the whole machine's use, 0–100. `load` is absent on Windows,
  which has no load average.
- `top` is the three busiest programs: every process of one name folded
  together (so a build reads as `rustc ×6`), with CPU as a share of the
  whole machine. Threads are not counted as programs.
- The reading is one CPU, memory and process-table read, off the runtime
  workers, with no child processes on any platform (the `sysinfo`
  crate). It adds about 300 bytes to each roster.

### When a node can't save (w-e560)

Every minute, a node writes 4 KB to its data folder, syncs it to the disk, and deletes it. It does the
same in `ASPEN_DB_DIR` if you set that. It also reads `bus.db`'s own result after each use, so it knows of
a failed write when the code that made it drops the error. If either reports that the disk is
full, the folder is read-only, or the disk gives errors, or if a write takes more than about a minute:

- The reading has `trouble {since, why, said}`. It's kept in memory only, so it doesn't need the disk.
- **Needs you** has a card on each of your consoles, and **Mesh → Machines** shows **can't save**.
- You get a `disk` notice (NOTIFICATIONS.md).

It ends when nothing has failed for three minutes. If the node stops answering altogether, its card
goes away after ten minutes, and the link shows as down. A disk that is only getting full shows as
**disk low**, as before, without a notice.

### The database and its disk (w-fb35)

The reading also has `database {size, free, tight}`, once a minute: how large `bus.db` is, and how much
is free on its disk, which is another one than the data folder's if you set `ASPEN_DB_DIR`. A backup
makes a copy there (BACKUP.md §2). When less is free than the database's size and a quarter more,
**Mesh → Machines** shows **no room for a backup**. A limit that a container service sets on a disk,
without showing it as the disk's size, isn't seen here. On a Mac, free space is what `df` says; Finder
can show more, because it counts files that macOS could clear.

### Where the readings go

Each node keeps the last 15 minutes of readings, its own and every
peer's, and serves them at `GET /api/mesh/hosts`. The console draws them
on Mesh → Machines: CPU now and its trend, memory, swap, load, the busiest
programs, and uptime. A peer on an older version sends no readings and
says so; a peer with no link keeps its last reading, dimmed.

## 8c. Model sign-in (Proposal 2026-12-I §I2)

A provider sign-in lasts a few weeks. When it ends on a node you aren't sitting at, every agent
there fails. Each node now checks its sign-in and lets you renew it from the console.

- **Status.** Every 30 minutes, and after a turn fails on the sign-in, each node runs
  `claude auth status --json`. The roster carries the result (`signin`: harness, `signed_in`,
  method, plan, `ends_at`, `account`, `org_name`, `org_id`). Mesh → **Machines** shows a line per
  runtime under each node's name, with the account and its organization below the state.
  An installed runtime that can't be read reports nothing.
- **Who sees the account.** The node's own person and the mesh's owner. Everyone else gets the
  state, the end, the method, and the organization's name, from the roster, the API, and History
  alike. Claude names a personal account's organization after its email address, so a name with an
  address in it is left out for them. A node doesn't know who administers an organization, so an
  administrator is treated as everyone else. A node before this change still sends its account to
  every node it links to, until it's updated.
- **Notices.** Three days before a sign-in ends, and when a node isn't signed in, the node raises a
  `sign_in` notice. **Needs you** on the Now page shows a **sign in** card while either holds.
- **Remote sign-in.** To renew a node's sign-in, select **sign in** on its line. The node runs
  `claude auth login` with its pipes held (on Unix with `BROWSER=true`, so no browser opens on
  that machine). It sends back the address the program prints. You sign in on the provider's page
  and paste the code into the console, and the node writes it to the program. Only the console
  that started the sign-in gets the address. The node keeps the address and its handle on the
  program only while the program runs, never stores the code, and logs neither. One sign-in runs
  per node at a time. Without a code, it stops after 15 minutes. After the code goes in, the
  dialog says that the node is finishing the sign-in, which can take a minute.
- **When it fails,** the dialog shows the last line the program printed on its error output after
  the code went in, else its last line, else its exit status. The node logs `sign-in ended` with
  the exit status and the last 20 lines. The address, the code, and anything else that looks like
  a secret are taken out of both.
- **The credential.** Aspen never reads, copies, or moves the credential file. The provider's
  program writes it where it always does.
- **Pause.** A turn that ends on Claude's `authentication_failed` pauses the agent with the
  usage-limit pause (`limit: "sign_in"`). Its queue is held, it reads as paused everywhere, and
  its status line offers **sign in**. When the node is signed in again, whether from the console
  or at a terminal, every sign-in pause ends. Agents that were mid-work are told to continue.
- **Trust.** `signin_start`, `signin_code`, and `signin_cancel` are Trust ops from a peer (a
  stronger grant than answering a permission prompt). They are recorded on the fleet trail
  (`remote_control`), and the node records `sign_in_started` and `sign_in_ended`. All sign-in ops
  belong to the node's primary mesh.
- **Other runtimes.** `signin.rs` puts the status check, the sign-in exchange, and the pause behind
  one `Runtime` interface. Codex (device sign-in, no code typed back) needs only another
  implementation.

## 8d. Runtime versions and updates (Proposal 2026-12-M)

Mesh → **Machines** has a table under the cards: the version of Claude, Codex, and agy installed on
each machine, and a way to update them. The node side is `runtimes.rs`.

- **What a node reads.** It runs each runtime's `--version` at start, every hour, when an agent
  starts, and after an update. For each running agent it also keeps the version the agent started
  with (`runtime-agents.json`), because a running agent keeps its version until it starts again. On
  Linux the running program's own path is asked first, so agents from before this feature count
  too. Elsewhere those read as "an unknown version" until they start again.
- **The roster** carries it as `runtimes`: version, running versions, the update running or the last
  one. A node before v0.75.0 sends none, and its cells say so. A workspace's runtimes come with its
  image, so they have no **update** button, and the node refuses one.
- **The newest version** is the newest seen on any machine, or the publisher's: npm's for Claude and
  Codex, and for agy the manifest its installer reads (`linux_amd64.json`; every platform gets the
  same version). The node asks once a day and on **check now**. It doesn't ask daily when Aspen's own
  release checks are off. `ASPEN_NPM_REGISTRY` names another registry, and `ASPEN_AGY_MANIFESTS`
  another place for agy's manifests. Until agy's server has answered, its **update** button is
  always there, and its own updater says whether there is something newer.
- **An update** runs the runtime's own command (`claude update`, `codex update`, or `agy update`)
  with fixed arguments, no shell, and the node's own rights. The node answers at once and carries
  on. One update runs per runtime on a node, and a quiet restart of Aspen waits for it.
- **The ending** comes from reading the version again, not from the exit code: `updated`,
  `already_newest`, `failed`, `timed_out` (after 10 minutes, with everything it started), or
  `interrupted` when the node stopped in the middle. The run is in `runtime-updates.json`, so the
  next start can settle it. Every ending is a `runtime_update` event in History. The last three
  are also a notice, and a card in **Needs you** until you dismiss it or a later update goes well.
- **Start idle agents again** takes the agents that run another version than the installed one, one
  at a time, with their conversations. It leaves an agent that is working, waiting for an answer,
  paused, or running something in the background, and says why.
- **Update all** (from two machines that are behind) goes one machine at a time and stops at the
  first failure. It runs on the node your console talks to, takes only your own linked machines, and
  does that node last. If that node restarts, the rest are left; each machine still keeps its own
  ending.
- **Who may.** The same people who may update Aspen on that node (§7).
- **Not done:** installing a runtime that isn't there, automatic updates, and going back to an
  earlier version. A runtime installed while the node runs shows as such, and the node uses it
  after it starts again.

## 8e. An organization's update (w-0a1d)

When a machine's owner accepted `updates: managed` (MESHES.md), the
organization's fleet notice starts updates here. `fleet_notice.rs` decides
when, every 10 seconds; sections 3 to 5 and 8d do the work as for any other
update, with `organization` as the one who asked.

- **Which version.** Exactly the Aspen version the notice names, and never an
  earlier one than runs. A runtime's updater goes to its newest.
- **Not urgent:** in the owner's update window, at a quiet moment. From the
  notice's `by` date on, at any quiet moment. If the window closes first,
  the node stops waiting and takes new agents again.
- **Urgent:** within 5 minutes, at a random moment for each machine. Aspen
  waits up to 10 minutes for agents without a host, then goes. It always
  waits for a runtime's update and for agents that are starting again.
- **Order.** Runtimes first, then Aspen.
- **After a runtime's update,** the node starts idle agents again, and looks
  every 5 minutes for others that became idle. It never stops a turn for a
  runtime.
- **When it goes wrong.** An update that changed nothing, for example because
  the version doesn't exist, runs again after 6 hours. One that was rolled
  back runs again after a day, three times at most. A runtime's updater runs
  at most once a day. A notice with a higher serial starts over.
  `fleet-tries.json` keeps the count.
- **The owner's settings** stay as they are. `soak` and `skip` don't apply,
  **Cancel** isn't offered, and a notice says afterward what happened and
  gives the administrators' note.

The updater gets the named version from its download address
(`github.com/<repo>/releases/download/…`), not through GitHub's API, which
answers 60 calls an hour for each address without a sign-in. With
`GITHUB_TOKEN` set, it uses the API. In tests, `ASPEN_RELEASE_BASE` stands in
for `https://github.com`, and `ASPEN_FLEET_SPREAD` for the 300 seconds.

## 8f. Machine notices (w-b577)

Mesh → **Machines** → **Post a notice** tells every agent on a machine something, such as "the GPU is
in use until 5". The node side is `machine_notes.rs`.

- **When an agent sees it.** With its next turn, whatever starts the turn: your message, a queued
  one, a peer's, a work item, or Aspen's own. A notice starts no turn. When the runtime starts a turn
  by itself, for example because a command in the background ended, the notice goes in at the turn's
  first tool call. If such a turn makes no tool call, the notice waits for the next one. agy gets
  notices only with what Aspen writes to it.
- **A turn that was running** when you posted doesn't get it, unless something else is written to the
  agent during that turn.
- **At most once.** The node records who got a notice before it writes it. If the runtime refuses the
  write, the record goes. If the write gets no answer within 30 seconds, the record stays, because the
  notice may have arrived. A renamed agent is the same agent. An agent made while the notice is in
  effect gets it with its first turn.
- **It ends** at the time you pick, or when you retract it. The node looks for notices only when it
  writes, so an agent that hasn't seen it by then never does. The ones that have aren't told.
- **Until then** it's among the notes above the agent's message box, and the card says how many
  agents have seen it. Agents that are stopped count as still to go.
- **Who may:** the machine's owner. The text stays on that machine, and isn't in its roster. A notice
  is 4 KB at most, and 20 can be in effect.

## 9. Version skew and compatibility

During a rollout the mesh runs mixed versions for hours; that is normal
and must not fail strangely. The federation hello now carries a **protocol
number** (`proto`, currently 1). A peer whose number differs is refused at
hello with a health error that says so (`peer speaks protocol 2, this node
speaks 1 — update`), instead of silently mis-parsing frames later. Absent
`proto` (pre-servicing daemons) is treated as 1. Bump the number only when
a frame format actually changes incompatibly.

## 10. Remote logs

`GET /api/logs?node=&lines=` tails `aspen.log` on this node or a peer (the
`node_logs` op). The first failed remote update sends the operator to the
log on another machine; this keeps them in the console. Read-only, capped
at 2000 lines.

## 11. Console

- **Version badge** (status bar): a dot and tooltip when a newer release is
  known — *v0.4.0 available · notes*; the existing stale-UI reload button
  is unchanged.
- **Now → Needs you**: one card when any node is behind, draining, updating,
  overdue, or the last update failed: *v0.4.0 · 2 of 3 nodes behind ·
  [Update fleet] [Notes] [Snooze]*; when a rollout is running, its progress.
- **Mesh → Machines**: one row per node (self first):
  version (skew flagged), harness version, uptime, servicing state with
  what it is waiting on, **Update** (as soon as quiet), **Update now**
  (confirm names the sessions it will interrupt), **Cancel**, **Check**,
  **Logs** (drawer), and **Settings…**, which opens that machine's settings.
- **Settings → Machines**: the update policy of the machine you pick (what it
  does about a release, the hours it may install in, and how long it waits for
  agents), with **Copy to other machines…**.

Two verbs on purpose: *Update* waits for quiet; *Update now* interrupts.
"Now" is always a human's decision — no policy value produces it. An
organization's urgent update is separate: it waits 10 minutes at most (section 8e).

## 12. Security consequences, stated plainly

- **Signing is the precondition for `auto` in public.** Auto-update is the
  threat model where whoever can write a release to GitHub gets code onto
  every node with no human in the loop. Checksums prove the download
  matched the release; only a signature (DESIGN §8.2, minisign) proves the
  operator cut it. `mode: auto` ships now for the private phase; signing is
  the blocker for going public, as already planned.
- **Peers can trigger, never supply.** No frame carries a binary or a URL to
  fetch from; the release source is compiled in (overridable only by the
  daemon's own environment).
- **Every remote update request is a fleet event** with the requesting node
  in `detail`, the audit trail §8 asks for.
- **An administrator's console** can make an organization's own machine install
  the newest published release at a moment it chooses, and run its runtimes'
  updaters. It can't supply a program or do anything on a person's machine.
- **An organization's fleet key.** Whoever holds an issuer key with the use
  `fleet` can make each machine under `managed` install a real, published
  release at a moment they choose. They can't supply a program, go back to an
  earlier version, or change the terms without each owner.

## 13. Retracting a release

Deleting a tag on GitHub makes `latest` go backwards. A node running a
version newer than `latest` reports `withdrawn: true`; the console says
*you're on 0.4.0, which is no longer published; latest is 0.3.1* and
offers `aspen update --version v0.3.1` (auto never downgrades).

## 13b. Evacuate: empty a node before servicing it (v0.17)

`aspen evacuate [node] --to <peer>`, `POST /api/mesh/{node}/evacuate
{to}`, or *evacuate…* on a node's row in
**Mesh → Machines**. The node enters
**evacuating** (a fourth state beside ready / draining / updating):
spawns are refused, the roster says so, and a driver moves every live
session to the target one at a time — each is a MIGRATION.md move
(`session_pull` run by the target, mode move), so it resumes there with
its context and this address becomes a pointer. Busy sessions wait for
their turn boundary; a session that cannot move (no counterpart repo on
the target, a name already taken there, no transcript yet) is skipped
and named. The node returns to ready when nothing live remains or after
an hour; `DELETE /api/update` (the update cancel) cancels an
evacuation too. Progress rides `service_detail` ("evacuating to j1: 2
moved, 1 pending, 1 skipped") and the fleet trail (`evacuate_requested`,
`evacuated {moved, skipped}`). An update request is refused while
evacuating; evacuate first, update second, is the intended order.

## 14. Not built (yet), and why

- **Peer-to-peer binary distribution** for air-gapped nodes — breaks §6's
  "peers never supply"; would need signed artifacts first.
- **Parallel rollout** — serial is the point until releases are boring.
- **A tunable quiet interval** — removed in v0.30 with the interval
  itself (§4).
- **Harness update orchestration** — Claude Code updates itself; we report
  its version and skew, nothing more.

## No console windows on Windows (v0.28.1)

Every process the daemon or the CLI starts on Windows is started
without a console: `aspen_core::quiet_command` (`CREATE_NO_WINDOW`), or
the flag set by hand where a `tokio::process::Command` or a detached
launch needs it. The cascade of black boxes during `aspen update` was
`tasklist`, polled for liveness by a process that itself had no console
— each poll opened one. `scripts/check-spawns` runs in CI and fails on
any `Command::new(` that is neither a helper nor annotated
`// quiet: <why>`; a new spawn site has to say how it is silent.

## Start-up: nothing slow on a request (v0.25.2)

A Windows node served the console's HTML at once but answered no API
call for 15–20 s after start. Two probes ran inside the first request
that needed them, on a runtime worker, with every other request queued
behind: `claude --version` and `codex --version` (a Node start-up each on
Windows) and the Windows Firewall rule scan (PowerShell). Both now run on
their own threads from start-up; until they answer, the version is
`null` and the firewall hint absent, and no request waits. Rule: nothing
that can take a second runs on a runtime worker inside a request — probe
on a thread, cache, answer with what is known.

## Under a supervisor (v0.25) — AUTOSTART.md

A daemon started at login by `systemd --user` or launchd says so in
daemon.json (`supervisor`), and `aspen down`, `aspen restart` and the
updater's restart go through the supervisor instead of signalling and
re-spawning. The unit's `KillMode=process` is what lets the updater the
daemon launched outlive it. Details in AUTOSTART.md §3.

## Beside Litestream (w-65ab)

A node in a container can keep its databases on local disk and have
[Litestream](https://litestream.io) copy them to object storage, restoring
at start. A restored copy can be about a second old (aspen-grove's
`docs/STORAGE_TEST.md` measured 0.84 s).

- **Which files.** Only `bus.db` needs copying. `index.db` is the search
  index, rebuilt when it's missing. Keys, certificates, settings, and
  folders are plain files, which Litestream doesn't copy; keep them on a
  persistent volume.
- **Where the databases go.** `bus.db` and `index.db` are both SQLite
  databases in WAL mode, so neither can be on a network share, such as SMB
  or Azure Files. If the data folder is on one, set `ASPEN_DB_DIR` to a
  folder on local disk (w-851d). Both databases go there, and everything
  else stays in the data folder. Give each node its own folder, and set the
  variable for `aspen` commands you run beside the node too. If the data
  folder already has a `bus.db` and the new folder has none, the node
  doesn't start and tells you which files to move.
- **Checkpoints.** To leave checkpoints to Litestream, set
  `ASPEN_LITESTREAM=1` in the node's environment. The node then sets
  `wal_autocheckpoint = 0` on `bus.db`. Without Litestream, leave it unset:
  with no checkpoints the WAL grows without limit.
- **Notice ids.** A notice's id starts from the clock in milliseconds, so
  a restored store never hands out an id it lost again, and a console's
  cursor past the lost ids still sees every new notice.
- **What a restore loses.** Mesh-wide rows come back from peers. Bus
  messages the node had acknowledged in that second, and its own events,
  are lost.

## In an organization's workspace (w-354a)

An organization's controller starts a workspace as a container from
`docker/workspace/Dockerfile` (the node, Claude Code, and git; build it from
the repository's root). The node's data, and its user's home with Claude
Code's sign-in and transcripts, are on the person's volume at `ASPEN_DATA`.

- **Enrolling.** With `ASPEN_CONTROLLER`, `ASPEN_ORG`, `ASPEN_NODE`, and
  `ASPEN_ENROLL_TOKEN` set, `aspen up` enrolls at `POST /workspace/enroll`
  before the node opens, unless it already belongs to the organization. A
  node that has a membership asks the controller first (`POST /roles`): a
  workspace that was deleted, and started again from its kept files, was
  removed while it was stopped, and enrolls again. If enrolling fails,
  `aspen up` exits.
- **Reporting.** Every 60 seconds, and when it changes, the node tells the
  controller whether the workspace is busy and when to start it again
  (`POST /workspace/report`, `aspen-node/src/workspace.rs`). `busy` comes
  with `why`: `turn`, `sign_in` (a model sign-in waits for its person), or
  `background` (a command, subagent, or workflow that outlives its turn).
  A monitor may never end, so it doesn't count.
- **Stopping.** SIGTERM stops the node and its agents, which resume at the
  next start. On other nodes, agents keep running under their hosts.
- `ASPEN_LISTEN` sets the address the node listens on inside the container
  (default `0.0.0.0:7420`), and `GET /healthz` answers without a token.

### With Litestream (w-1663)

Where the volume is a network share, use the image that has Litestream. It
keeps the databases on the container's own disk at `/local`, restores
`bus.db` before the node starts, and copies it away while the node runs.

To build it, run
`docker build -f docker/workspace/Dockerfile --target litestream -t aspen-workspace-litestream .`
(RELEASING.md says how a release's image is made)

- **Where the copy goes.** Set `ASPEN_LITESTREAM_URL`, for example
  `abs://<account>@<container>` for Azure Blob Storage or `s3://<bucket>`.
  Each workspace's copy is in a folder of its own there,
  `<ASPEN_ORG>/<ASPEN_NODE>`, so one address serves every workspace.
- **One container writes at a time (w-451d).** Two that write to one copy can
  spoil it, and a platform may start the new container before it stops the
  old one. On Azure Blob Storage, the container takes a lease on the blob
  `writer.lock` beside the copy before it restores, and renews it while it
  runs.
  - While another container holds the lease, a new one waits, for 5 minutes
    at most, and then ends with exit code 1. To change that time, set
    `ASPEN_LITESTREAM_WAIT` in seconds. `/healthz` doesn't answer meanwhile,
    so don't use a probe that must pass before the old container is stopped.
  - A container that was stopped releases the lease. After one that was
    killed, the lease runs out within 30 seconds.
  - A container that loses the lease, or can't renew it for about 20 seconds,
    stops at once and sends nothing more. When it starts again on the same
    disk and another container has written since, it moves its database to
    `set-aside-<time>` beside it and restores the copy.
  - On other storage, such as S3, there is no lease, and the log says so.
    Never run two containers for one workspace at once there.
- **Access to the storage.** Use the platform's managed identity where there
  is one. Otherwise pass Litestream's own variables, such as
  `LITESTREAM_AZURE_ACCOUNT_KEY`, as secrets. The lease uses the same
  access. The node and its agents don't
  get storage keys in their environment, but they run as the same user as
  Litestream, so an agent that looks for a key can find it. Give the key or
  the identity rights to this storage only.
- **When the restore fails,** the container ends with exit code 1 and the
  node doesn't start, so an empty database never replaces a good copy. The
  same happens when a workspace that has joined its organization has no copy
  at the address. To start that one with an empty database, set
  `ASPEN_START_EMPTY=1` for one start.
- **On a stop,** the node ends first, then Litestream sends the last
  changes, and then once more: a Litestream that gets two signals leaves
  without its last copy, and some platforms send two. It usually takes a
  second or two. Allow 60 seconds, because the node may take 20 and
  Litestream 10 before that last pass. If the container is killed instead,
  about the last second of changes is lost.
- **In an image of your own,** start the node with
  `aspen litestream -- aspen up --headless …`. It needs `litestream` on the
  path, and `ASPEN_LITESTREAM_URL`, `ASPEN_LITESTREAM=1`, `ASPEN_ORG`,
  `ASPEN_NODE`, `ASPEN_DB_DIR`, and `ASPEN_DATA`.

## Local development cycle (2026-09-06)

Releases are for the fleet; day-to-day work on a node runs from its own
checkout. The mechanism is the same one an update uses, minus the download:
build, stop, start, and let the `live` marks bring every session back.

**Why revive is unconditional.** Whatever took the daemon down — crash,
`aspen down`, `aspen restart`, `aspen update --restart`, a relaunch — a
session that was running comes back at the next start. The `live` mark in
the agents table is maintained continuously and is *not* cleared by a
daemon shutdown or crash, only by an operator stop or the session exiting
on its own. The one-writer gate (DESIGN §14b) treats a marked-live agent as
the node's own; the first mac restart after that gate landed refused its own
session as "written by a process this node doesn't manage" — fixed 2026-09-06.

**Why the relaunch is detached.** The operator's Claude session is usually
one of the daemon's managed sessions. A restart run from inside it stops
the daemon, which stops that session, which would kill a plain shell script
mid-cycle — daemon down, nothing to start it. `scripts/relaunch` re-execs
itself under a new session (`setsid nohup`, all fds to
`$DATA_DIR/relaunch.log`) and returns at once; the detached copy builds the
UI and the release binary, refuses to touch the daemon if either build
fails, then runs `aspen restart` with the freshly built binary (so the new
daemon is the new code even if `PATH` points elsewhere), waits for
`daemon.json`, and writes `aspen status` and the revive lines to the log.
The session that ran it is revived by the new daemon and reads the log to
see how the cycle went.

```
scripts/relaunch              # build + restart, detached
scripts/relaunch --no-build   # restart only (binary already built)
tail -n 30 ~/.aspen/relaunch.log
```

Per platform: WSL/Linux and mac run the script from their checkout
(`~/.local/bin/aspen` may symlink to `target/release/aspen`; the running
daemon keeps its old inode, so the build never disturbs it). Windows locks
a running executable, so there the daemon goes down before the build;
the operator does that cycle by hand (`aspen down`, build, `aspen up -d`).

## Diagnosing a hang (2026-09-08)

A daemon that is alive but answers nothing is usually runtime workers
pinned on a lock or on blocking work (DESIGN.md §14b, v0.23.2). Two steps:

1. `GET /api/ping` touches nothing. `pong` means the acceptor is alive
   and the workers are pinned; no answer means the I/O driver itself is
   held by a blocked worker (tokio parks the others, so even idle workers
   never see the connection).
2. A thread dump, without stopping the daemon (Linux/WSL):
   ```
   sudo apt-get install -y gdb
   PID=$(python3 -c "import json;print(json.load(open('$HOME/.aspen/daemon.json'))['pid'])")
   sudo gdb -p $PID -batch -ex 'set pagination off' -ex 'thread apply all bt' > ~/aspen-threads.txt 2>&1
   ```
   Windows: `procdump -ma <pid>` and WinDbg `~*k`, or Process Explorer's
   thread stacks. Look for two threads parked in `Mutex::lock` under the
   same module (a lock inversion) or many workers in file reads /
   `Command::output` (blocking work on the runtime).

Release binaries keep their symbol table since v0.23.3 (`profile.release
strip = "none"`); earlier releases were stripped by the zig linker, so
their dumps show addresses only.
