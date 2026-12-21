# A node in more than one mesh: membership, exposure, capabilities

**Status:** reference for what is built (2026-09-07, v0.18). Proposal:
docs/proposals/multi-mesh.md (§8 order, built in one round). Code:
`aspen-wire::identity` (extra certs), `crates/aspen-node/src/mesh.rs`
(per-mesh files, policy), `federation.rs` (union `MeshState`, hello
negotiation, per-mesh rosters and relays, the capability guard, exposure
filters), `store.rs` (`repo_meshes`), `meshops.rs` (join a second mesh,
leave one, policy), `api.rs` (`meshes`, `consoles`, `/api/repos/expose`),
the Mesh panel and list.

## 1. Membership

A node is **one keypair and one name** in every mesh it belongs to. The
first mesh is the **primary** (`mesh.json`, `identity.cert`); each
additional mesh is `meshes/<name>.json` with its own root, peers, relays
and policy, and its cert in `identity.certs`. `aspen mesh enroll` on a
certified node prints the same enroll blob it always did; the other
mesh's root holder runs `aspen mesh certify`, and `aspen mesh join
<bundle> [--policy full|observe]` installs the second membership. `aspen
mesh leave --mesh <name>` drops it; `aspen mesh status` lists all; `GET
/api/mesh` carries `meshes: [{mesh, primary, policy, peers, relays,
root_here}]` and `multi_mesh`.

**Names are unique across every mesh a node is in** — a join that would
collide (the certifier's name, or the node's own) is refused — so
`name@repo@node` keeps three segments and links, rosters and health stay
keyed by node name.

**TLS (v0.41, TLS.md).** The root holder also keeps a P-256 certificate
authority beside the root key, vouched for by the root's signature and
carried in rosters; members ask it for 90-day leaves over the link and
serve https on their listener. A node in several meshes serves its
primary mesh's leaf.

## 2. Links

A hello carries the primary cert plus every extra cert (`certs`). The
receiver picks the first it can verify against a root it holds; that
mesh is the link's mesh (`MeshState.link_mesh`), remembered until the
link drops. A peer met through a relay before any config listed it is
recorded in the config of the mesh its cert names. Relays belong to the
mesh whose config lists them (a discovered relay, to the mesh of the
peer that advertised it); the relay client registers with that mesh's
name and cert. The embedded relay host admits members of any mesh its
node is in. Peer lookups for sealing, dialing and routing span every
mesh.

## 3. Exposure

While a node is in one mesh, everything is exposed — the single-mesh
behavior, unchanged. Joining a second mesh **pins every existing repo to
the primary** (`repo_meshes`), so the rule change leaks nothing; a repo
added afterwards is exposed to no mesh until the operator says
(`POST /api/repos/expose {path, meshes}`; the *exposed to* chips on a
repo's row in the Mesh list). Rosters to a peer carry only agents in
repos exposed to its mesh; ops from a peer are refused for an unexposed
agent or repo before dispatch and filtered afterwards (`node_repos`,
`node_discover`, `history`, `needs`, `fleet_activities`, `usage`,
`notices`, `adoptions`).

**Mesh-wide state stays in the primary mesh.** Boards, the plugin
registry, templates and memory digests ride only rosters to primary-mesh
peers, and the ops behind them are refused to others — so a work mesh
never learns a personal mesh's boards, and never writes into them.
Operator mail, memory conflicts and node servicing (update, evacuate,
logs, links, adoptions) are likewise the primary mesh's.

## 4. Capabilities

Every op is classed `observe` (transcripts, activities, artifacts,
files, runtime, boards, registry, templates, needs, repo and session
listings, history, usage, notices, replica offsets, preflight, event
subscriptions, `http`), `spawn` (`spawn`, `template_spawn`), `trust`
(`adoption`, `node_repo_skip`), or `control` (everything else). A mesh's
**policy** says what its peers get here: `full` — all four, the default
for the primary mesh; `observe` — reads only, the default for a mesh
joined second. `aspen mesh policy <mesh> full|observe` changes it. The
guard runs before dispatch (`forbidden: Control not granted to mesh
'work' here (policy observe)`), bus rows from an observe-only peer are
dropped, and every `spawn`/`trust` op from any peer is recorded on the
fleet trail as `remote_control {peer, mesh, op, agent}`. A console peer
(RELAY.md §11) gets what its mesh's policy grants, like any member (a
`console-` name is not itself a credential). The `http` op, a console's
passthrough to this node's whole API, serves consoles of the primary mesh
only; other peers use named ops (v0.49.5).

**A node speaks only for itself** (PROPOSALS-2026-12-I Part 2 T1). A bus
row from peer N, over a link or from a relay mailbox, is stored as
follows:

- `x@repo` becomes `x@repo@N`, and `x@repo@N` is kept.
- A sender that names any other node is refused. The refusal is logged
  and recorded as `bus_refused {peer, sender, uuid, via}`, and N gets an
  ack so it stops retrying.
- `operator` stays `operator` when N belongs to this node's owner, which
  until people exist means N is on the primary mesh. From any other mesh
  it becomes `operator@N`, the owner of N. A reply to `@operator@N`
  reaches that node's operator.

One case loses a message: a row waiting for an agent that moved to
another node, sent by an agent on a third node, can't be passed on,
because the forwarding node would be speaking for the third.

**A node forwards only its owner's requests.** Every request carries its
caller (`aspen_node::caller`), and `api_call` refuses to forward a
console's request unless the console is the owner's. Until certificates
name people, every console a node serves is its owner's, so this changes
nothing yet.

**Each write records who made it** (Part 2 T2). The caller is recorded
as `by: {person, name, console, node}`:

| How the request arrived | `person` | `console` | `node` |
|---|---|---|---|
| The node's token (CLI, or a browser on the same machine) | `owner` | none | this node |
| A console over a console link | `owner` | the console | this node |
| An op from peer node N | `owner` if N is the owner's, else `owner@N` | none | N |

`name` is the owner's name: `aspen config owner-name`, else
`git config --global user.name`, else the login name. The console shows it
where it showed `@operator`; the address stays `@operator`. Work that runs
on its own, such as a take-work nudge, records this node's owner.

These writes record it:

- Chat input: the `inputs` row (`by_json`) and the `ask` event. The turn
  that input starts keeps it as `started_by` in the agent summary; bus
  input starts a turn with its sender's node.
- Permission and question answers: the `prompt_answered` event.
- Work items, memory notes, project files, decisions, and boards: an
  `edited_by` field, merged with the record (last writer wins). On a
  board, a change to `edited_by` alone isn't a change.
- Update and evacuate requests and their cancels: the event's `caller`.

Each record also carries the `serial` of the certificate the request
came over, when that certificate is version 2.

### People and certificates (Part 2 T4)

**Certificate version 2.** A version 2 certificate keeps the version 1
fields and signature, so a node without Part 2 still accepts it, and adds
a root-signed body: `{v, org, kind, name, keys, person, owner, not_before,
not_after, serial, issuer}`. The body is the exact signed bytes, with
`aspen-cert-v2\0` in front. `kind` (`node` or `console`) replaces the
`console-` name prefix as how a node knows a console. `person` names who
the certificate belongs to, and `owner` names the mesh's owner, so a node
learns who the owner is from certificates alone.

**Lifetimes.** A console certificate lasts 14 days and a node certificate
30 days. When half its lifetime is gone, a node renews:

- It asks the root node over its link (op `cert_renew`), or renews
  locally when it holds the root key.
- A node or console whose certificate has expired asks in its hello
  instead (`renew` in the hello). The receiving node answers with
  `{t: "renewed", cert}` or `{t: "renew_refused", reason}`, then closes the
  link, and the requester links again with the new certificate.
- A console asks in every hello while it holds version 1 or once its
  certificate is half gone. When the certificate still stands and the
  renewal fails, the link comes up as usual.

A renewal request proves possession with the subject's own key and names
its record (mesh, name, keys), never its current certificate, so an
expired certificate renews like a valid one. The root refuses anything
revoked. Its register is `people.json` and `certs.json` beside the root
key.

**Revocation notices.** A root-signed `{mesh, serial, revoked, min_cert,
issued_at}`. `revoked` lists certificate serials and key fingerprints (the
full SHA-256 of the signing key, which covers version 1 too). Every roster
carries the newest notice, the highest serial wins, and each node keeps it
in `mesh.json`. On a new notice a node checks every live link at once.
A sweep every 15 seconds checks every link against the certificate it was
admitted with, so a revoked or expired peer is dropped well within 60
seconds. A hello with a revoked certificate is refused, and a revoked
certificate is never recorded. A console's direct-call token stops working
with its certificate.

**The directory.** A root-signed `{mesh, serial, people: [{id, name,
handle, owner}]}`, carried and kept like the notice. It's a convenience
for showing names (**Mesh → People**); no check reads it.

**Commands** (where the root key lives):

| Command | What it does |
|---|---|
| `aspen mesh upgrade` | Makes you the owner, gives this node version 2, registers every peer on file, sets the policy to `roles`, and publishes the directory and a notice. The other nodes and consoles renew to version 2 on their own. |
| `aspen mesh upgrade --require-v2` | Sets `min_cert: 2`, so version 1 certificates are refused everywhere. Refused while a registered subject still holds only version 1. |
| `aspen people add "Ana Ruiz"` | Adds a person, addressed as `@person:ana`. Refused while any node of the mesh hasn't sent a roster that says it runs Part 2. |
| `aspen people list` and `aspen people remove ana` | Lists people; removing one revokes every certificate they hold. The owner can't be removed. |
| `aspen mesh certify <blob> --person ana` | Certifies a console for Ana. A node can belong only to the owner for now. `--kind` overrides the kind the name suggests. |
| `aspen consoles` and `aspen consoles remove <name>` | Lists every console with its person, certificate, and last connection; removing one revokes it. |

`aspen mesh peers-remove` keeps its meaning: stop dialing that peer here.
Its certificate still stands, so to stop trusting it everywhere, use
`consoles remove` or `people remove`.

The policy `roles` behaves as `full` until role lists exist (Part 2 T5).
Only the root node's policy is set by the upgrade.

For a rig test of renewal and expiry, `ASPEN_CERT_LIFETIME_SECS` (60 or
more) on the root node shortens the lifetime of the certificates it
issues. It is never set in normal use.

## 5. Console

The Mesh panel groups peers by mesh with the policy, `primary` and
`root key` chips; remote agents carry their mesh as a chip in Now; the
Mesh list's repo rows show and toggle exposure while in more than one
mesh.

## 6. Verified (rig, 2026-09-07)

A fourth node created a second mesh and certified an existing member's
enroll blob; the member joined it (policy observe), pinned its repo to
the first mesh, and linked to both; the new peer saw nothing until the
repo was exposed, then saw its sessions, could read a transcript and
history, was refused a message until the policy became `full`, and then
got a reply across meshes. The first mesh's peers saw the same sessions
throughout.

## 7. Not built

Different names per mesh; root-signed role claims in certs (policies
are local); bridges labeled in Flow (a channel spanning meshes is
possible only through a node in both, and is unlabeled); the proposal's
per-peer grants finer than the mesh policy.
