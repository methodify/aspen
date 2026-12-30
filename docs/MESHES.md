# A node in more than one mesh: membership, exposure, capabilities

**Status:** reference for what is built (2026-09-07, v0.18). Proposal:
docs/proposals/multi-mesh.md (§8 order, built in one round). Code:
`aspen-wire::identity` (extra certs), `crates/aspen-node/src/mesh.rs`
(per-mesh files, policy), `federation.rs` (union `MeshState`, hello
negotiation, per-mesh rosters and relays, the capability guard, exposure
filters), `store.rs` (`repo_meshes`), `meshops.rs` (join a second mesh,
leave one, policy), `api.rs` (`meshes`, `consoles`, `/api/repos/expose`),
the Mesh page and Settings.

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

**A project belongs to one mesh** (Proposal 2026-12-J §4.1, J2). Its
`mesh` is set when it's made, from the mesh the new-project form names
(asked only on a node in more than one) or else the primary, and never
changes; projects from before J2 get the primary mesh at node start.
Each mesh's links carry only that mesh's projects: the roster's
`projects` digests and role lists, the pulls behind them, and the ops
about one project, which are refused on a link of another mesh. A
record that names another mesh is refused whole. A role list counts
only when its `org` is the project's mesh, and only that mesh's root
can sign one, so `aspen roles set` refuses another mesh's project.

**Whose a peer is counts in the project's mesh** (w-6bd0). A node judges a
peer by its certificate in the mesh of the project that a record is
about, whichever mesh either machine has first: what it takes from the
peer (projects, files, work, patterns, desks), and what the peer holds and
may pull. A peer with no certificate in that mesh changes nothing there. A
version 1 certificate speaks for its own mesh only. A project that a node
has no record of yet is the link's mesh's.

A node keeps its person's desks under one key, theirs in the primary mesh.
A link carries each desk under the key of its project's mesh, so machines
with different primary meshes share a desk.

What a node writes about its person on a project names them the same way,
by their id in the project's mesh: whose an agent is, who lets an agent
answer or a folder be read, and who wrote a pattern's draft (w-eb1b). An
entry of a node's own agent that an older version wrote with the wrong
person is put right once, at start or when the project arrives.

**Other mesh-wide state stays in the primary mesh.** The plugin
registry, templates, memory digests, and the whole-table project ops
an older node uses ride only rosters to primary-mesh peers, and the ops
behind them are refused to others.
Operator mail, memory conflicts and node servicing (update, evacuate,
logs, links, adoptions) are likewise the primary mesh's.

## 4. Capabilities

**One authorization table** (PROPOSALS-2026-12-I Part 2 T3). Every API
route, mesh op, and agent tool maps to what it needs, in
`aspen-node/src/authz.rs`:

| Rule | Who may |
|---|---|
| `Updates` | the node's owner, or an administrator's console on a machine of the organization's |
| `Project(cap)` | someone whose role on the project grants that capability, such as `project.read`, `work.write`, or `project.admin` |
| `OwnAgentOr(cap)` | the caller's own agent on this node, or that capability on its project (`desk.read`, `agent.message`, or `desk.control`) |
| `NodeOwner` | the node's owner only |
| `MeshMember` | anyone the mesh admits |
| `Shell` | the node's own token from a shell on the machine: `aspen mesh people` and the other shell-only steps |

Four places check it:

- **API routes.** A route middleware looks up the matched route template.
  A route with no entry is refused, and a test reads the router and fails
  when a route lacks an entry or the table lists one the router doesn't
  serve. The `http` op and console tokens come through this middleware.
- **Ops.** The op dispatcher checks the same table before it serves a
  peer's or a console's op. An op with no entry is refused, and a test
  fails when an op `serve_api_req` serves lacks one.
- **Agent tools.** A tool call is checked as the agent's owner, who is the
  owner of its node, on the project the tool names or the agent's own.
- **Merging replicated records.** See [Roles](#roles-part-2-t5).

The node's owner, from any of their consoles or nodes, passes node-scoped
entries. The mesh's owner is owner of every project. Anyone else gets what
their mesh's **policy** allows:

| Policy | Another person or mesh gets |
|---|---|
| `roles` (set by `aspen mesh upgrade`) | what their role on the project allows; a project with no role list allows only the owner. Node-scoped writes are never allowed for another person. |
| `full` (the primary mesh before it upgrades) | everything but starting agents (`spawn`, `template_spawn`), which only the node's owner may do |
| `observe` (the default for a mesh joined second) | reads only |

Each entry also keeps its old class, `observe`, `control`, `spawn`, or
`trust`, which is what `full` and `observe` go by. `aspen mesh policy
<mesh> full|observe|roles` changes a mesh's policy. A refusal says why
(`forbidden: only this node's owner may do that, not Ana Ruiz`). Bus rows
from an observe-only peer are dropped, and every `spawn` or `trust` op
from a peer is recorded on the fleet trail as `remote_control {peer,
mesh, op, agent, by}`. A console (RELAY.md §11) acts as its person (a
`console-` name isn't itself a credential). The `http` op, a console's
way into this node's API, serves consoles of the primary mesh only;
other peers use named ops.

**Two protections on trust-class ops.** Trust-class entries include
signing a node in, moving an agent to another repo, adding or skipping
repos, worktrees, linking a folder to a project, adopting a session, and
repo imports and transfers.

1. **Every other console hears of it.** A trust-class route or op that a
   console does raises a `trust_op` notice, for example "@phone started a
   sign-in on anindor", that every console of the owner sees and that
   pushes to devices that asked for it. It's also a card in **Needs you**
   until you dismiss it with **that was me**, and an event on the fleet
   trail (`trust_op {what, agent, node, by}`).
2. **A sign-in shows the account.** The node remembers the last account
   each runtime reported (`signin-accounts.json`). After a console's
   sign-in, it compares the account `claude auth status` reports with the
   one before. When it changed, the Mesh page and **Needs you** show the
   new account, and the node's agents of that runtime start no turn, from
   chat, the bus, or a queue, until the owner confirms it with **confirm
   account** (`POST /api/signin/confirm`). Signing back in to the account
   before ends the hold without a confirmation.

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

**When a renewal is refused,** the machine waits before it asks that peer
again, as for an address that doesn't answer: 5 seconds, then twice as long
each time, up to a minute for an address you set and 10 minutes for one Aspen
found (w-119c). The same holds for any link a peer refuses before it's up,
such as one from another mesh. The peer gives the same answer for 30 seconds
without asking the root, and its log says so once an hour. To bring the
machine back, certify it again and run `aspen mesh join` there. The running
node takes the new certificate and dials at once.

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
| `aspen mesh certify <blob> --person ana` | Certifies a console or a node for Ana. Her node may write only what her roles allow. `--kind` overrides the kind the name suggests. |
| `aspen consoles` and `aspen consoles remove <name>` | Lists every console with its person, certificate, and last connection; removing one revokes it. |

`aspen mesh peers-remove` keeps its meaning: stop dialing that peer here.
Its certificate still stands, so to stop trusting it everywhere, use
`consoles remove` or `people remove`.

Only the root node's policy is set by the upgrade. A caller whose
certificate names a person other than the owner gets the `roles` rules on
every node, whatever that node's copy of the policy says.

For a rig test of renewal and expiry, `ASPEN_CERT_LIFETIME_SECS` (60 or
more) on the root node shortens the lifetime of the certificates it
issues. It is never set in normal use.

### Issuer keys (2026-12-I, the chain)

On a personal mesh the root signs every certificate, role list, and notice
itself. An organization keeps its root key offline and signs with issuer
keys instead. The root vouches for each issuer key with a statement:

```text
{id, public, alg, uses, not_before, not_after}
```

The statement is signed by the root with `aspen-issuer-v1\0` in front.

- `id` is `iss:` and the first 16 hex characters of the key's SHA-256.
- `alg` is `ed25519`. The field is there so `p256` can be added later.
- `uses` lists what the key may sign, from `cert`, `roles`, and `notice`.
  A key that may sign certificates can't sign a role list, and the
  reverse.

**Opening a document.** A node accepts a certificate, a role list, or a
notice when the root signed it, or when its issuer has a statement that:

- verifies against the root public key the node holds;
- is within its validity, with the usual clock slack;
- lists the use that matches the document.

Every other document (the directory and renewals) still needs the root.

**Carrying statements.** A certificate signed by an issuer key carries its
statement (`issuer_statement`), so a node holding only the root public key
can check it. Each node also keeps the statements it has learned in
`mesh.json` (`issuers`), and every roster for the primary mesh carries
them. A node keeps the statement with the later `not_after` for each id
and drops a statement at its `not_after`. The relay host checks a
registering node the same way.

**Kinds.** A certificate from an issuer key may also have the kind
`workspace` or `service`. A `service` certificate names no person; every
other kind names one. The root itself issues only `node` and `console`.
Issuer certificates are version 2 only, with an empty version 1 signature,
because an organization's mesh never accepts version 1.

**An administrator's console (w-19a1).** The body of a console's certificate
may carry `"admin": true`. It is left out when false, and a node from before
the mark ignores it. A node reads it only when all of this holds:

- The certificate is of kind `console`, names a person, is signed by an
  issuer key and not by the root, and was made to last 24 hours at most.
- This machine's own certificate in the same organization is `service`. If
  the machine is also in another mesh as someone's node, the mark doesn't
  count.

It then allows the requests with the rule `Updates`, and nothing else beyond
the person's own roles: read the update state and the runtimes' versions,
check now, update, and cancel (SERVICING.md §7). It allows nothing on a
person's machine or in a workspace. `Issuer::certify_admin_console` signs one,
or `admin_console_draft` for a key in a vault; both refuse a longer lifetime.
When someone stops being an administrator, revoke the certificate by its
serial: each node that takes the notice drops the console's links and its
tokens.

**Signing outside Aspen.** The private controller signs with the public
functions in `aspen_wire::identity`: `MeshRoot::vouch` for a statement,
then `Issuer::new(secret, id, org, root_public)` with
`Issuer::with_statement`, and `certify_v2`, `sign_roles`, or
`sign_notice`. For a rig, `cargo run -p aspen-wire --example issuer_rig`
makes an issuer key from a root key and certifies an enroll blob with it. It
names the person as the mesh's owner too, unless you add `org` or `admin`.

**Verified (rig, 2026-12-21).** Two nodes on a new mesh: `i1` holds the
root key, and `i2`'s certificate was signed by an issuer key.

| Case | Result |
|---|---|
| `i1` holds only the root public key; `i2`'s certificate carries the statement | Linked. `i1` recorded `i2` and took the statement from its roster. |
| `i2`'s certificate carries no statement; `i1` holds it in `mesh.json` | Linked. `i2` registered with the relay. |
| No statement anywhere | Refused: `i1` dropped every hello, and the relay refused the registration. |

Not built yet:

- Revoking an issuer key. A statement ends at its `not_after`. A notice
  can't name an issuer key yet.
- The console checks only version 1 signatures (`verifyCert` in
  `ui/src/tunnel.ts`), so a console refuses a node certificate signed by
  an issuer key.

### Joining an organization (`aspen login`)

An organization's controller certifies its machines, so a node joins it by
signing in instead of carrying a bundle. The contract is in the aspen
project's `proposals/2026-12-K-aspen-login-contract.md`.

To add a machine, run this in a shell on it:

```sh
aspen login https://grove.example.com
```

1. The node reads `<url>/.well-known/aspen-grove`. It prints the
   organization's name and its root key's fingerprint, and pins that root
   from then on. The https certificate of the address is what this first
   contact trusts. Plain http is accepted only for a loopback address (a rig
   controller). When the controller says it's a development controller, the
   node says so: it signs certificates with a development key.
2. The node sends a request signed with its own key (`/device/start`) and
   prints an address, a code, and the fingerprint of its key: the first 16
   bytes of the key's SHA-256, as hex in groups of four. The node computes
   the fingerprint itself. A person signed in to the organization opens the
   address, compares the fingerprint, and approves. They can also enter the
   code in the console, with **Add a machine**. The node opens the page
   in a browser unless you pass `--no-browser`.
3. The node polls (`/device/poll`) until someone approves or the code
   expires. It checks the certificate it gets against the pinned root: the
   organization's root must equal it, and the certificate must verify and
   name this node's name and keys.
4. The node joins the organization as one more mesh membership
   (`meshes/<org>.json`), with policy `roles`, the issuer statements, and the
   organization's relays. On a node in no mesh yet, the organization becomes
   its primary mesh.

**Renewal.** The daemon renews the certificate with the controller
(`/cert/renew`) every `renew_every` seconds, and sooner when the certificate
is half gone or has expired, checked on its 15-second certificate tick. The
proof is the node's key, never its current certificate, so an expired
certificate renews the same way. After a failed renewal it waits as long as the controller says (`retry_after`), or 10 minutes.

**The files on disk.** `mesh.json`, `meshes/*.json`, and `identity.json` are
replaced whole (`aspen_core::wholefile`), and `mesh::files_lock` is held from
the read to the save. Take that lock before any lock on the live mesh state,
never after.

**When the controller changes its issuer key** (w-52eb), a role list or a
revocation notice may come from the controller or its relay signed by a key
the node doesn't know. The node then reads `/.well-known/aspen-grove` again,
keeps each statement in `issuers` that the pinned root signed, and checks the
document again. It does this at most once a minute for each organization, so
bad documents can't cause more. A document that arrives in between and still
doesn't verify comes again with the 5-minute fetch.

**When the controller asks for a sign-in** (`needs_sign_in` or
`unknown_machine`), the node marks the membership **needs sign-in**: the
**Mesh** page and **Needs you** say to run `aspen login <url>` on that node
again. It tries again once every `renew_every` seconds meanwhile. On
`person_inactive` it stops renewing. Local work continues in every case.
When the certificate expires, links to the organization's nodes are refused,
and links in other meshes aren't affected.

**The machine's report** (w-749b). The node tells the controller which
versions it runs (`POST /machine/report`, as a signed call): the version of
Aspen and its update policy, the version of each runtime and whether an agent
still runs an older one, the operating system, whether the node runs from a
container image (`ASPEN_FROM_IMAGE=1`, or a workspace), and how the last
update of each ended. It holds no names of people, agents, or repos, no
paths, and not what an update printed. A report goes out when the node
starts, when an update ends, at most once an hour after another change, and
once a day without one. If the controller has no such route, the node asks
again after a day or at its next start.

`aspen login` says what the administrators can see before you approve the
machine. To read the last report exactly as it was sent, open **Settings →
Organization**, and select **what <organization>'s
administrators can see**. The node keeps it in `fleet-reports.json`.

Under terms that say `report: activity`, a report also says when Aspen
started (`started_at`) and how many agents run each version (`running`).

**The organization's terms** (w-2916). An organization can say what it asks
of a machine: `updates` is `ask` or `managed`, and `report` is `versions` or
`activity`. The machine's owner accepts the terms before they hold, and what
they accepted holds until they accept something else.

- `aspen login` shows the terms and asks before it sends anything. In a
  script, `--accept-terms <version>` answers the question. It's refused
  when the terms have another version than the one you name.
- When the terms change, **Now** and **Settings → Organization** show what
  changes and the command to run. To accept, run `aspen terms accept <org>` in a shell
  on the machine. To read what you accepted, run `aspen terms`.
- A console can't accept terms, and the API has no route for it: an
  organization's controller can serve the console, and could then accept its
  own terms.
- A new version with the same terms, for example with another date or note,
  needs no new yes.
- An organization's own machine (a `service` or `workspace` certificate) has
  no person to ask, so it takes the terms in force.
- A release that doesn't know one of the terms can't accept them. It says to
  update Aspen.
- `code_reads` is a limit, not a request: `off` stops the organization's
  machines from showing code to other people's agents ([CODE.md](CODE.md)). It
  holds as soon as the machine has the signed terms, and a change of it alone
  needs no new yes. Without it, or with `allowed`, each person decides. A
  release before v0.89.0 doesn't know this term, so a controller sends it only
  when it's `off`.

When the controller refuses to renew with `terms`, the card says so, the node
reports at once, and it tries again an hour later or as soon as you accept.
The terms come with the well-known document, a bundle, the answer to a
report, and the relay. Each is checked against the organization's root, and
only one with a higher serial replaces the one held. The node keeps them in
`terms/<org>.offered.json` and `terms/<org>.accepted.json`, and leaving the
organization removes both.

The formats are in `aspen_wire::fleet`, signed under `aspen-terms-v1` by an
issuer key whose statement has the use `fleet`. The sentences a person reads
come from `fleet::words`, so a machine and an administrator read the same
text. To sign terms for a test, use `issuer_rig terms`
(`crates/aspen-wire/examples/issuer_rig.rs`).

**The fleet notice** (w-0a1d) names the lowest version of Aspen and of each
runtime that an organization wants on its machines. It comes with a bundle,
the answer to a report, and the relay, and it's signed under
`aspen-fleet-v1` with the same use, `fleet`. What a node does with it depends
on the terms its owner accepted for that organization:

- **Under `ask`, or without terms,** **Now** and **Settings → Organization** show
  what the organization asks for, with **Update**. When the owner's own policy is
  `auto`, the node also looks for a release at once and follows that policy.
- **Under `managed`,** the node updates by itself. SERVICING.md ("An
  organization's update") has the rules.
- **A machine that runs from an image** does nothing. Its report says
  `from_image`.

A machine that is past a version stays there. With notices from several
organizations that manage the machine, the highest version counts. When the
controller refuses to renew with `behind`, the card says so, and the node
renews as soon as an update ends, or tries again after an hour. To sign a
notice for a test, use `issuer_rig fleet`. The design is in the aspen
project's `proposals/2026-12-O-fleet-formats.md`.

A node has one name in every mesh. `--node <name>` names a node before it
joins its first mesh; after that, the name is fixed.

**Verified (rig, 2026-12-21)** against the organization's rig controller
(`dev`, `renew_every` 90 seconds):

| Case | Result |
|---|---|
| A new node logs in | The page showed the same key fingerprint the terminal printed; the node joined `rig` as its primary mesh with policy `roles` and the issuer statement |
| A node already in a personal mesh logs in | Joined `rig` as one more membership (`meshes/rig.json`); its personal mesh stayed the primary |
| Renewal | Every 90 seconds on both nodes |
| The controller closes the sign-in window | The next renewal was refused; **needs sign-in** showed on the **Mesh** page and in **Needs you**, and the node's API kept answering |
| `aspen login` again, approved by the same person | **Needs sign-in** cleared, and renewals resumed |
| A request denied in the browser | The terminal said so and installed nothing |
| A plain http address that isn't loopback | Refused before any request |

### Roles (Part 2 T5)

**Role lists.** Each project has at most one root-signed list: `{v, org,
project, serial, issued_at, not_after, roles, members: [{person, name,
role}], service?, settings?}`, with `aspen-roles-v1\0` in front of the
signed bytes. `service: [{name, service}]` names the `service` nodes that
hold the project, such as a project home. `settings` carries what the
signer decided: `on_removal` (`hide` or `delete`) and
`transcript_retention_days`. A personal mesh's root writes
`on_removal: "hide"` into every list it signs. A controller also writes
`name`, and `kind: "library"` for a library: a node that has no record of the
project makes one from them, with work items and memory on. Whatever someone
set on the project wins over that record, also when they set it earlier. Roles are
data: a role names a set of capabilities from the vocabulary in
`aspen-wire/src/identity.rs` (`project.read`, `project.admin`,
`files.write`, `memory.write`, `work.write`, `work.request`,
`proposal.approve`, `agent.message`, `desk.read`, `desk.control`, `code.read`,
and the rest). Capabilities are code. The starting roles are:

| Role | Grants |
|---|---|
| `owner` | every capability |
| `builder` | reading, writing files, memory, and work, requests, decisions, messaging agents, reading other members' agents, and reading shared code |
| `observer` | `project.read` |

A roster carries a project's list only to the project's holders (below),
and to a node that listed the project last time, which is how a removed
node learns it was removed. Each node keeps the lists in its mesh's file
(`mesh.json`, or `meshes/<name>.json`). A node takes a list only when its
`serial` is higher than the one it holds, so an old list can't bring back
a removed member.

**Lifetime.** A list lasts 30 days. The root node re-issues any list more
than a day old at start and every 6 hours, so a list runs out only when the
root node has been off for weeks. **Mesh → People** and `aspen roles show`
warn when 7 days are left. A list past its end allows existing members only
`project.read` until a fresh one arrives.

**Defaults.**

- With one person, the owner is owner of everything, and nothing changes.
- With more than one person, a project with no list allows only the owner,
  and only its creator's nodes hold it.
- The mesh's owner is always owner of every project.
- A person always controls their own agents on their own node.

**Merges.** A version pulled from peer P is accepted when P's owner may
make that write:

| Record | Needs |
|---|---|
| A work item | `work.write` on its project; a new one, `work.write` or `work.request` |
| A project file | `files.write` |
| A board's `memory` | `memory.write` |
| A board's `decisions` | `proposal.approve` |
| A board's `pins` | `files.write` |
| Any other board field, or a new board | `project.admin` (a new board, only the mesh's owner) |
| Skills, templates, harness defaults, and plugins | the mesh's owner; another person's node keeps its own |

A board field the peer's owner may not change keeps this node's value. A
version stamped more than 5 minutes ahead of this node's clock is refused,
and accepted on a later pull once the clock catches up. A peer of the
owner's merges as before, so a builder's edit still travels on through the
owner's nodes. When a version came through a peer that didn't make it,
the console shows "by X, via P" on the work item or file (this node keeps
that note; it isn't replicated).

The lists a person's node is sent (`boards`, `project_work`,
`project_files`) and the console's `/boards` and `/agents` hold only the
projects they may read.

**Holders** (Proposal 2026-12-J §4.2, J3; `aspen-node/src/holders.rs`). A
node keeps a copy of a project only when it holds the project:

- its person is on the project's list, in any role;
- the list names it in `service` (a `service` certificate alone holds
  nothing);
- the project has no list and its person made it (the project's
  `creator`, set once when it's made);
- its person is the mesh's owner, who holds every project; or the mesh
  has no people yet, and every node holds everything, as before.

A node works this out from the list and the peer's certificate, never from
the peer's word. Each roster is cut for the peer it goes to: its project
map keeps the projects both nodes hold, and its agent list keeps the
agents of projects the peer holds, plus every agent when the peer is the
same person's node. An agent on no project goes only to its own person's
nodes. `project_pull` and `project_blob` answer only a node that holds the
project, and a node pulls a project only from a peer that holds it.

**Removal** (§4.5). When a new list leaves this node's person off a
project, the node applies it as soon as the list arrives:

1. Sync stops: the project leaves its project map, and no holder sends it
   to the node or takes it from it.
2. The project leaves every list here, so its agents here are on no
   project and their project tools refuse.
3. The copy follows the list's `settings.on_removal`: `hide` keeps it,
   read-only, under **Removed projects** (`/projects/removed`), where its
   owner can delete it; `delete` deletes its record, work items, file
   entries, and the blobs nothing else uses. Without a setting, it's
   `delete` in an organization (a membership with a controller) and `hide`
   on a personal mesh. Nothing is tombstoned, so no peer takes a delete.
4. The node's owner gets a `project_removed` notice. It says deleting is a
   courtesy, not a protection: what was on the machine, checkouts
   included, may still be on it.

A list that names the node again brings the project back: a kept copy
returns to the lists, and a deleted one is pulled again.

**Commands** (where the root key lives):

| Command | What it does |
|---|---|
| `aspen roles set <project> ana builder` | Gives Ana a role on the project and signs a new list. `none` removes her. The owner can't be given a role. |
| `aspen roles home <project> <node>` | Names a node the project's home, which keeps every member's agent transcripts on the project (docs/REPLICATION.md §6). `--off` stops it. |
| `aspen roles show [project]` | Prints each list, its serial, and when it runs out. |

`aspen people remove` also takes the person off every list.

### Project homes and service nodes (Proposal J)

A project home is a `service` node: its certificate names no person, and
it holds only the projects whose role list names it in `service`. It
keeps every desk of those projects and every member's agent transcripts
on them (docs/REPLICATION.md §6).

- **Who certifies one.** An issuer key: an organization's controller, or
  on a rig `issuer_rig certify <issuer.json> <enroll blob> service -`. A
  personal mesh's root signs only nodes and consoles, and a node refuses a
  root-signed `service` certificate.
- **What it may do.** It reads a project whose list names it, and only
  reads it: no work, files, agents, or project changes. It is never the
  mesh's owner, neither to itself nor to its peers, and what it sends
  isn't merged as the owner's. A blob request from it must name a
  project, like anyone else's.
- **Naming one.** An organization's controller puts the entry in every
  list it signs. On a personal mesh, the root runs
  `aspen roles home <project> <node>` (`--off` stops it).
- **Reaching it.** Every node that sends it transcripts or reads from it
  needs a link to it: a relay, or `aspen mesh peers-add`.

**A project's blobs.** A node serves or reads a blob for a project only
when the bytes arrived for that project: written to it on this node, or
fetched for it from a peer that had them for it (the `project_blobs`
table). A file entry naming a sha isn't enough, because any member may
write an entry, and one who knows another project's sha could name it.
When the table is new, every blob a project's files name counts as that
project's, once.

**Mixed versions.** A node from before J1 serves any project file's blob to
any peer that names its sha. So `aspen people add` and giving a person a
role (`aspen roles set`, not `none`) are refused while any node of the
mesh doesn't sync project by project yet, and the refusal names those
nodes. `GET /api/mesh/people` lists them in `without_sync2`.

**Copies a node shouldn't keep.** At start and whenever role lists change,
a node removes a project with no role list that it doesn't hold (a copy
from before J3, when every node got every project) by its mesh's default
(`hide` on a personal mesh), with a notice. It also drops another person's
desks, unless it is that project's home. When J4 split each board, the
layout went to the desk of the node's own person, so another person's
console reads the layout it showed before.

**Another of this node's meshes.** This node's owner may make and change
projects in another mesh the node is in when their certificate there makes
them that mesh's owner, or names no person (a mesh before people): their
personal mesh beside an organization's. A roster carries a mesh's TLS CA
only to that mesh.

### Attention for each person (Part 2 T7)

Each person sees what is theirs (`aspen-node/src/attention.rs`). With one
person, everyone a node serves is the owner, so nothing changes.

**Mail.** `@operator` is the owner of the node the message is kept on. A
message to another person goes to `@person:<handle>` and is kept as
`person:<id>` on the sender's node; on that person's own node it is plain
`operator`. A person's console sends as `operator` on their own node and as
`person:<id>` elsewhere, so a reply finds them. A peer may forward a
`person:<id>` sender only when it is that person's node or a node of the
mesh's owner, which serves their console. Read state is kept per
recipient, so one person marking mail read doesn't change another's.

**Needs you** shows a person:

| Card | When |
|---|---|
| Prompts and questions, adoptions, memory conflicts, trust-class ops | from nodes they own (only a node's owner starts agents on it) |
| Mail | to them, on every node |
| Sign-in | for nodes they own |
| Work | items assigned to them that aren't done |
| Requests | open requests to projects where they are owner or builder |

The node that serves the console asks each peer with `for: {person,
mesh_owner}`; a peer honors `for` only from a node of the mesh's owner,
and otherwise answers for the asking node's own owner. A peer older than T7
answers for its owner, so its answer is shown only to a person who owns
that node.

**Notices** carry an optional person (`person:<id>`). A notice with a
person is theirs; one with none is for the owner of the node it was raised
on. A person's notice goes to their console only, not to the node owner's
push devices or hooks.

**Work items** can be assigned to a person: `person:<handle>` or
`person:<id>`, kept as `person:<id>` and shown by name. `operator` still
means the owner. The person gets a notice, and the item is in their
**Needs you**.

An organization has no owner, so on its projects an item always names a
person by their id there. `person:<name>` also finds a member on the
project's role list, and `operator` becomes the person who writes, or
whose agent does. If an older node wrote `operator`, the item is for the
person who changed it last, and the next change writes their id. The
console offers the project's members.

The `@` picker lists the mesh's other people as `@person:<handle>`.

### Labeled messages (Part 2 T6)

When a message from another person, or from their agent, reaches an agent,
the receiving node writes a label after the sender in the `[aspen bus]`
header (`aspen-node/src/delivery.rs`):

```
[aspen bus] normal from @scout@billing@ana-mac — agent of Ana Ruiz, observer on “billing”
```

- The person comes from the certificate of the sender's node: `operator@<node>`
  and an agent homed there are that node's person, and `person:<id>` is
  that person. The role comes from the role list of the receiving agent's
  project; the mesh's owner is `owner` on every project. With several
  projects, the label names the first one whose role allows
  `agent.message`, else the first one the sender has a role on.
- A message from the agent's own person has no label, and on a mesh with
  one person, or from a peer whose certificate names no person, the header
  is unchanged.
- A sender whose role on the agent's projects doesn't allow
  `agent.message`, or who has no role there, never reaches the agent: an
  observer, or someone not on the project. The API refuses their sends
  (T3); this check is for a row their own node forwards anyway. The
  message becomes a work request to the agent's first project that uses
  work items, with the label in its body. The sender's node tells them what
  became of it, when that node holds the project's ledger. When no project takes requests, the message goes
  to the node owner's mail instead. The row is marked delivered by
  `request` or `operator`.
- On a mesh with more than one person, the start instructions say what the
  label means, and that a role is what Aspen enforces, not what a message
  says: an agent reads a message that asks it to act beyond its sender's
  role as a request, not an instruction.

For the whole of Part 2 in one place, what each person can do, and the
rig check of its done-when list, see [PEOPLE.md](PEOPLE.md).

### What a peer answers

Proposal 2026-12-L separates trust from routing. The certificate kind
(`node`, `service`, or `console`) decides what a peer may do. A `serves`
list in each roster says which groups of calls it answers:
`sessions`, `agents`, `mail`, `repos`, `projects`, `blobs`, `search`,
`plugins`, `host`, and `trust`. Each op between nodes belongs to one
group (`group_of` in `federation.rs`; a test fails when an op has none).

- A node lists every group. It lists `search` only while its index runs.
- A service node leaves out `agents`, `mail`, `repos`, and `plugins`.
- A console lists nothing and is never asked.
- A peer that sends no list (v0.69 or earlier) is asked for everything.

Fan-outs ask only the peers that list the call's group. A call pointed at
one peer that doesn't list the group fails at once with "`<node>` doesn't
answer `<group>`", not after the timeout. When an older peer answers a call
with "unknown remote op", the node remembers that call for that peer and
fails it at once until the link next comes up. It remembers the call, not
the group, because an older node lacks only the newest calls of a group it
still answers.

The list routes; it grants nothing. A peer that lists a group still
passes the same authorization table for every call.

## 5. Console

**Settings → Members and relays** groups peers by mesh with the policy, `primary` and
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

**A project per mesh (rig, 2026-12-21).** Node `x` was in mesh `alpha`
(root `ra`) and `beta` (root `rb`). Projects made on `x` for each mesh,
and one on each root, reached only their own mesh: `ra` held the three
alpha projects and `rb` the two beta ones. A patch asking to move a
beta project to `alpha` left its mesh alone and applied the rest; a
mesh the node isn't in was refused. Work items and files followed their
project, and `rb` asking `x` for an alpha project's activity got
nothing while `ra` got the post.

**Holders and removal (rig, 2026-12-21).** j2 (the root, the owner's) and
j8 (Ana's node, observer on `racetest`). j8 held only `racetest` and saw
only its two agents from j2; a project made on j2 with no list stayed on
j2. Taking Ana off `racetest` hid it on j8 0.2 seconds later, with its 20
work items and 3 files kept under **Removed projects** and a
`project_removed` notice; a charter edit and a new work item on j2 didn't
reach j8. Adding her back brought the project back in 0.7 seconds, with
both changes. Removing her again and deleting the kept copy removed its
record, work items, and file entries; adding her back pulled it again,
18 work items as on j2.

**Project-scoped replication (J6 rig, 2026-12-21).** One mesh
(`rigmesh`, root `anindor`) with two people: Bryon (the owner: `anindor`,
`j3`, and the console `j6c`) and Ana (`j8` and the console `j7c`). `h1`
was a `service` node certified by an issuer key, named home of
`racetest`. `j8` also joined Ana's personal mesh `ana-home` (root `ap`).
A separate one-person mesh (`o1` on this build, `o2` on the released
v0.68.0) tested a mixed update.

| Check | Result |
|---|---|
| Ana's nodes hold only her projects | `j8` held only `racetest`, with only its files, work, role list, and Ana's desk. A secret file and work item added to `pinrig` reached neither `j8` nor `h1`. `j7c` hid its five copies from before J3 at start. |
| Including by blob | Ana's node forged a `racetest` entry naming the `pinrig` file's sha, and the entry spread, since a builder may write files. No node served the blob for `racetest`, `anindor`'s own read and search refused it, and asking for it under `pinrig` was refused. Before the fix, the rig found two leaks: `anindor` served it because a `racetest` file named it, and `j3`, still before J1, served it by sha alone. |
| Removal | Taking Ana off `racetest` hid it on `j8` and `j7c` 0.5 seconds later. A charter edit afterward reached `anindor` and `h1`, not Ana's nodes. Adding her back was refused while `j3` ran a version before J1, naming it, then allowed once `j3` updated, and `j8` caught up on the edit. |
| Desks stay apart | Ana's tab change on `j8` reached `j7c` and `h1`. The owner's change on `anindor` reached `j6c` and `h1`. Neither reached the other person's nodes, even with `j3` (before J4) sending whole boards. |
| The home | `h1` held only `racetest`, its role list, and both desks. Ana's transcript arrived within 6 seconds of a link to `h1`. Ana read only hers, the owner only theirs, and nothing after Ana was removed. |
| Personal and organization projects | Two `ana-home` projects (one made on `j8`, one on `ap`) stayed on `j8` and `ap`. No `rigmesh` project, file, or work item reached `ap`. |
| A one-person mesh through a mixed update | `o1` and `o2` showed the same boards, desks, files, and work before, during, and after `o2` updated, including a desk edit on the new node and a charter edit on the old one while mixed. |
| Drop test | `kill -9` on `j8`, then `h1`, then the root: every other node's `/api/mesh` answered within 0.04 seconds, and each relinked on restart. |

Other things the rig found and fixed: a `service` node counted itself the
mesh's owner and pulled owner-only tables, and its peers merged what it
sent as the owner's; nobody could read a project as its home; J4's split
gave Ana's nodes an `owner` desk; Ana couldn't make a project in her
personal mesh from a node whose primary is the organization's; and a
roster sent the organization's TLS CA to the personal mesh.

## 7. Not built

Different names per mesh; root-signed role claims in certs (policies
are local); bridges labeled in Flow (a channel spanning meshes is
possible only through a node in both, and is unlabeled); the proposal's
per-peer grants finer than the mesh policy.
