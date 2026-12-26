# Transcript replication (opt-in)

**Status:** reference for what is built (2026-09-07, v0.16). Proposal:
PROPOSALS-2026-09-B.md §1. Code: `crates/aspen-node/src/replicate.rs`
(the replicator, the target ops, staging a bundle), `store.rs`
(`replicas` and `project_replicas` tables), `node::pull_from_replica`, the transcript fallback
and `/api/replicas` in `api.rs`, the banner and picker in the console.

Not the default mode of operation. A node replicates only when its
operator points it at a peer.

## 1. Opting in

- `aspen config replicate <peer>` (`off` to stop), or **Copy conversations
  to** in **Settings → Machines**, for the machine you
  pick. Settings:

  ```json
  "replication": { "to": "j2", "repos": ["hub"], "accept": true, "keep_days": 30 }
  ```
  `repos` limits which handles replicate (default all); `accept: false`
  makes a node refuse replicas; `keep_days` prunes replicas nobody has
  written to.

## 2. Mechanism

Every five seconds the source walks its agents (skipping moved ones and
repos not in the list) and, for each session's files — the main
`<sid>.jsonl` and everything under `<sid>/` (subagent transcripts, tool
results) — compares the file size with what the target has acknowledged.
Anything longer is sent in 256 KB chunks over the sealed link as
`replica_append {session_id, repo, title, ctx, rel, offset, data,
truncate}`; the target appends and answers with the bytes it now holds.
A file that shrank on the source (a rewrite) is re-sent from zero with
`truncate`. Six chunks per tick keep a big backlog from starving the
roster.

Offsets are learned, not assumed: once per agent per link-life the
source asks `replica_offsets {agent}` and resumes from the answer, so a
restart, a link outage, or a prune on the target all resolve to
"send what is missing". The target trusts the file on disk over its row
if they disagree.

The target keeps files under `<data>/replicas/<node>/<agent>/<rel>` and
a `replicas` row per file (node, agent, rel, session id, repo handle,
title, the source's `PathCtx`, bytes, updated_at). `ctx` is what lets a
replica become a session elsewhere: paths are canonicalized with it at
import time exactly as an export would have done.

## 3. Reading a replica

`GET /api/agents/{name}/transcript` for `bare@node`, when the link to
`node` is down and a replica is held here, serves the replica (the
delta form too). `GET /api/agents/{name}/replica` says whether one is
held and whether the home is up; the session page shows a banner —
"*node* is down — showing the replica held on *me* as of *t*" — with
the composer left alone (messages queue on the bus as before). The Mesh
list has a **Replicas held here** section; `GET /api/replicas` lists them.

## 4. Starting from a replica

`POST /api/agents/{name}/move {to: me, from_replica: true}` — or the
banner's *start from the replica here*, or the move dialog when the
source is down — stages the replica as a bundle (tiers A and B,
canonicalized with the stored ctx), imports it as a **copy**, and spawns
it as a fork. It can't take the original off its node: the report notes that
the source may still run it, and when the source returns the operator
keeps one (the adoption verbs apply). A replica without a main
transcript yet cannot be started.

## 5. Verified (rig, 2026-09-07)

j1 pointed at j2: a 600 KB transcript arrived within a tick; a new turn
on j1 appeared at the tail of j2's copy; with j1 down, j2's console
rendered the session from the replica with the banner, and *start from
the replica here* produced a live fork on j2.

## 6. A project's home (Proposal 2026-12-J §4.6)

A project can have a home: a node that keeps a copy of every member's
agent transcripts on the project, as they're written. This is the
organization's record, so it doesn't depend on `replication.to`, and it
runs beside a personal target when one is set.

- **Which node.** The project's role list names it in `service`, with
  `service: "project-home"`. An organization's controller puts the entry
  in every list it signs. On a personal mesh, the root names one with
  `aspen roles home <project> <node>`, and `--off` stops it. With no
  home, nothing changes.
- **What's sent.** Every agent of this node that is on the project (its
  `agents` list) streams its session files to each home, in the same
  256 KB pieces as a personal replica. Mesh ops: `project_replica_offsets`
  and `project_replica_append`, which name the project and the agent in
  the body. Both need `project.read` on the project.
- **What the home accepts.** A piece when the list names this node
  `project-home`, the sending node's certificate names a person, that
  person is on the project (the mesh's owner is on every project), and
  the project's `agents` list doesn't name the agent as someone else's.
  The sending node's person owns its agents. A `service` node sends
  nothing.
- **Where it's kept.** `<data>/project-replicas/<project>/<node>/<agent>/`,
  with a `project_replicas` row per file that records the person.
- **Who reads it.** Its person. Another member reads it only when the
  list's settings have `open_desks: true` and their role may run agents
  (`agent.run.write`). The home's own token (its operator, who can read
  the disk anyway) reads every one. The mesh's owner reads only their own
  agents' transcripts, like anyone else.
  - `GET /api/boards/{id}/transcripts[?home=]` lists them, and
    `GET /api/boards/{id}/transcripts/{node}/{agent}[?home=&rel=&offset=]`
    returns a piece of one file (1 MB at most, base64 in `data`, with
    `size`). On a node that isn't the home, the request goes to the home
    over the mesh (ops `project_transcripts` and `project_transcript`), and
    the home judges the asking node's person.
- **Removal and retention.** When a person is removed from the project,
  the home keeps their transcripts. The list's
  `settings.transcript_retention_days` decides how long a transcript is
  kept after its last write. With no such setting, the home keeps them.

- **An organization's home (w-2630).** A machine joins with
  `aspen login <controller> --service project-home`, approved only by an
  administrator. Its certificate is of kind `service`, with no person, and
  the controller names it in every project's list. It makes each project's
  record from the list, holds everything the project shares, and refuses
  every agent start. Members take the versions it passes on for the
  projects whose list names it as `project-home` (`MergeGate::home_of`): it
  judged each one by its writer's role when the version reached it. So two
  members whose nodes are never on at once still sync through it.
  `GET /healthz` answers without a token, for a container platform's probe.

**Verified (rig, 2026-12-22).** `home1` joined with `--service
project-home`. Rig Third's approval was refused (`administrators_only`), and
`admin@rig.test` approved it. It made Billing's record from the list within a
second and pulled the project from g2. An agent start on it was refused. With
g2 stopped, g1 added a work item; `home1` had it 0.5 s later. Then g1 was
stopped and g2 started: g2 had the item at once, by Rig Owner, via `home1`.

**Verified (rig, 2026-12-21).** j2 (`anindor`, the owner's node) named
the home of `racetest`, with Ana a builder and an agent of hers on j8 on
the project:

- The 162 KB transcript reached j2 within 2 seconds, kept under Ana's
  person id. Each line appended to it afterward reached j2 within one
  5-second tick.
- Ana read it from j8 and from her console node j7c, both asking j2.
- The owner, asking from the console node j6c, saw an empty list, and a
  read was refused.
- No warning or error in the four nodes' logs (other than the rig's
  usual marketplace warning).

The home on this rig is the owner's own node. A `service` node as the
home is the J6 rig.

## 7. Not built

Replicating to more than one peer; replicating memory (S-5 converges it
instead); History's session lists for a down node; a per-session
opt-out.
