# Aspen node API (localhost, v0)

The `aspen up` daemon serves HTTP + WebSocket on `127.0.0.1:7420` (configurable
via `--listen`). v0 is localhost-only and unauthenticated; the mesh security
model (DESIGN.md §8) arrives with federation. All bodies are JSON.

## Addresses

Agents are named **per repo**: the address is `name@repo`, and `name@repo@node`
when the same repo handle exists on more than one node. The repo segment is
the repo's **handle** (defaults to the directory basename; unique per node;
`POST /api/repos/rename`). `Agent.name` in every response IS the address —
route keys, bus addresses, and channel members all use it; `Agent.bare` is
the short name. When spawning, send the bare name; the node composes the
address. Bus sends resolve from the sender's context: a bare `name` reaches
the sender's own repo first, then the single agent of that name anywhere,
then the single one sharing a custom channel with the sender — anything
ambiguous is refused with the candidates. `operator` is global.

**Topology.** Links are declared pathways between endpoints with a purpose;
an agent's neighborhood = its repo-mates + link targets + channel
co-members (+ the operator). `bus_status` leads with the neighborhood and
the charter carries it; bare names also resolve through links. In *open*
topology (default) a send outside the neighborhood delivers with a note;
in *closed* (`aspen config topology closed`) it is refused. Replies to
whoever messaged you are always allowed.

## REST

**Who may call (v0.49.5).** A loopback-only node takes no token but refuses a request whose `Host` is not this machine (`localhost`, `*.localhost`, an IP literal) or whose `Origin` is neither its own nor a configured console origin: the CSRF and DNS-rebinding guard. A node listening beyond loopback (`--listen` or `--tls-listen`) requires the node token on every call. Files served from `/api/agents/{name}/file` carry `x-content-type-options: nosniff`, and HTML, SVG and XML a `content-security-policy: sandbox`.

| Method & path | Body | Returns | Notes |
|---|---|---|---|
| `GET /api/node` (`node` is the mesh identity when in a mesh, else the hostname; `hostname` is always the OS name — v0.25.1) | — | `{ node, version, sha, built, update_available, update_skipped, withdrawn, service_state, service_detail, started_at }` | identity/health; `sha`/`built` are stamped at compile time. The servicing fields are the badge's summary (`service_state`: ready / draining / updating) |
| `GET /api/agents` | — | `Agent[]` | full roster: registered agents + live state. `last_active` (epoch s) is when each last worked: its transcript's modification time, for remote agents from the peer's roster |
| `POST /api/agents` | `{ name, repo, charter?, model?, allow_all?, resume?, skip_permissions?, acknowledge_trust?, title?, extra_args?, node? }` | `Agent` (+ `spawn_note`) | start a session + join bus. 409 if name is live. `resume` = a session id from `/api/sessions` to continue an existing one; 409 when that transcript is already another name's current one ("open it, or branch it" — one transcript, one name). `skip_permissions` (bool) runs it in bypassPermissions; omit to use the repo's stored default. With `node`, the session spawns on that peer over the mesh (returns `name@node`). An untrusted repo that would auto-run hooks/MCP returns 428 + `{autorun}` until retried with `acknowledge_trust: true` (the trust gate). Resuming a session whose transcript was written in the last 2 minutes by a process this node doesn't manage (a terminal, another node) is **refused with 409** + `{ live_elsewhere: { session, written_ago_secs } }` until retried with `resume_choice: "fork"` (same history, new id, lineage recorded) or `"in_place"` (same id, two writers — the operator's call); the console asks. The choice is echoed in `spawn_note` |
| `POST /api/repos` takes `node` (v0.25.2): register a path that lives on that peer, which canonicalizes and adds it |
| `GET /api/repos` | — | `Repo[]` | remembered repos (path, skip default, session/live counts) |
| `POST /api/repos` | `{ path, skip_permissions? }` | `Repo` | remember a repo (must be a real directory) |
| `POST /api/repos/skip` | `{ path, skip_permissions, node? }` | `{ ok }` | set a repo's skip-permissions default; `node` acts on that peer's registry |
| `POST /api/repos/rename` | `{ path, handle, node? }` | `{ ok }` | rename a repo's handle (address segment + channel); refused while sessions in it run; cascades to agents, channel members, bus rows |
| `POST /api/repos/forget` | `{ path, node? }` | `{ ok }` | forget a repo (sessions on disk are untouched); `node` acts on that peer's registry |
| `POST /api/repos/discover` | `{ node? }` | `{ found: [{path, sessions, added}] }` | recover repos from Claude Code's session store (`~/.claude/projects`, real paths read from transcript `cwd`) and register the new ones. With `node`, runs on that peer (its repos register there) |
| `POST /api/shutdown` | `{}` | `{ ok, stopping }` | graceful stop (same ladder as SIGTERM); what `aspen down` uses on every platform — Windows has no SIGTERM and a detached process has no window for taskkill |
| `GET /api/mesh` | — | `{ in_mesh, mesh, node, identity{node,fingerprint,certified,cert_blob,version,sha,has_root,root_key_path}, root_public, peers[{node,url,console_url,link_up,agents,no_node[],fingerprint,has_root,health{…},serves}], relay, pending }` | membership + health; `peers[].serves` lists the groups of calls the peer answers (MESHES.md §4, What a peer answers), or `null` for a peer on a version that doesn't say; when not in a mesh, `identity.enroll_blob` if enrolled. `peers[].has_root` (from rosters) says where certify happens; `console_url` is derived from the dial URL. `peers[].no_node` (no link only): the agents that keep running there under their hosts without a node — named by the node's last roster as it stopped (`kept`), or, after a crash, the agents its last roster had live and hosted; cleared by its next roster |
| `POST /api/repos/export/preflight` | `{ path, node? }` | sizes per repo mode, largest dirs, sessions, memory, names | BUNDLES.md §3 |
| `POST /api/repos/export` | `{ path, node?, repo_mode, sessions?, sidecars, memory, names, passphrase?, out? }` | `{ out, bytes, files, sessions, sealed, notes, file? }` | writes a repo bundle on the repo's node |
| `GET /api/repos/export/download` | `?file=` | the bundle | streams a file from the node's exports dir (direct connections) |
| `POST /api/repos/import/upload` | raw body | `{ file, path, bytes }` | a bundle into the node's imports dir (direct connections; no body limit) |
| `POST /api/repos/import/upload/{id}` | `{ offset, data (base64, ≤1 MB), node? }` | `{ size }` | one piece of an upload, any node, over the relay too; a wrong offset is refused with the size so far. `GET` the same path (`?node=`) answers `{ size }`; `POST …/{id}/done` `{ node? }` answers `{ file, path, bytes }` |
| `GET /api/repos/export/read` | `?file=&offset=&len=&node=` | `{ data, size, eof }` | a piece (≤1 MB) of an exported bundle, by bare name in the exports folder |
| `GET /api/fs/list` | `?node=&dir=` | `{ dir, parent, entries[{name, kind, is_dir, size, mtime, hidden}], starts[{label, path}], truncated, sep }` | a node's directory, names only (no `dir`: the starting points). Control: a full-policy peer or the node's own console |
| `POST /api/repos/transfers` | `{ to, from, path, …export choices, import: {target, mode, repo_files, names} }` | `{ id }` | start a transfer job on node `to`: export on `from`, pull here, plan. `GET …/{id}?node=` answers the job (`step`: exporting · pulling · planning · ready · installing · done · failed, `bytes`, `total`, `plan`, `report`, `error`); `POST …/{id}/install` `{ node? }` installs a ready plan and deletes the source's copy |
| `POST /api/repos/import/preflight` | `{ file, node?, passphrase?, target, mode: new\|top_up, repo_files: none\|missing, names }` | the plan, with `staging_id` | BUNDLES.md §4 |
| `POST /api/repos/import` | the same + `staging_id` | the report | installs a staged bundle |
| `GET /api/agents/{name}/workflows/{run}` | — | `WorkflowRun` | one workflow run: phases, agents, results, logs (ACTIVITY.md §Workflows); a peer's via the `workflow` op |
| `GET /api/sessions/preview` | `?repo&session&harness?&node?&recent?` | `HistoryItem[]`; with `recent=true`, `{items, earlier, title, messages}` | a transcript read without resuming it (Mesh list → *preview*); `recent=true` reads only the newest part of a long one, and `earlier` says there is more before it; a peer's via the `session_preview` op (observe class, repo exposure applies) |
| `GET /api/tls` | — | `{ mesh, root_here, ca{fingerprint,not_after,root_sig_ok,here,pem}, leaf{names,not_before,not_after,fingerprint,issuer,covers_current_names,serving}, names, https_port, separate_port, last_error, last_attempt, last_ok }` | TLS.md: the mesh CA as known here, this node's leaf, the renewal loop |
| `POST /api/tls/renew` | — | `{ ok, summary }` | request (or mint, on the root) a leaf now; 400 when the root is not reachable |
| `POST /api/tls/trust` | `{ stores?: [id], remove? }` | `{ ok, results[{id,ok,detail}], stores }` | TLS.md §6: put the mesh CA into this computer's trust stores (every writable one, or the named ones), behind the platform's own prompt; `GET /api/tls` carries `stores[]` |
| `GET /api/tls/root.crt` | — | PEM, `application/x-x509-ca-cert` | the mesh CA as a download; **token-free**, also over plain http |
| `GET /api/tls/root.mobileconfig` | — | Apple configuration profile | the CA for an iPhone or a Mac; token-free (TLS.md §8) |
| `POST /api/console/token` | — (over the mesh link) | `{ token, expires, node }` | a 24 h direct-call token for the console asking over its sealed link; 403 to anyone else |
| `POST /api/mesh/{node}/console-token` | — (over the mesh link) | `{ token, expires, node }` | the same, minted by a peer (`console_token` op) with this node vouching |
| `POST /api/mesh/inspect` | `{ blob }` | `BlobInfo` | read-only: what an enroll/cert/bundle blob is, fingerprints, warnings, what accepting it would do here |
| `GET /api/mesh/pending` | — | `{ proposals, outcomes }` | the console-authored queue and recent `aspen mesh apply` results (with artifacts) |
| `POST /api/mesh/pending` | `{ kind: init\|enroll\|certify\|join\|peers_add\|peers_remove\|relay\|leave, args }` | `{ ok, proposal, apply }` | queue a mesh change — the daemon never executes it; `aspen mesh apply` (a shell) does. `init {mesh, node}` creates a mesh here (mints the root key); `peers_remove {node}` forgets a peer; `relay {url, first: true}` makes a relay the preferred one (P-3); `leave {discard_root?}` drops membership (refused while holding the root key unless `discard_root`) |
| `DELETE /api/mesh/pending/{id}` | — | `{ ok }` | withdraw a proposal (`id=outcomes` clears the outcome list) |
| `POST /api/mesh/reload` | `{}` | `{ ok, summary }` | apply mesh files to the running daemon (join live / pick up peers+relay); the mesh CLI calls it after every mutation |
| (cross-origin) | — | — | CORS + Private Network Access headers for origins in `aspen config console-origins` (default the hosted console); token in `X-Aspen-Token` (CONSOLE_APP.md §3, v0.26) |
| `GET /api/push/vapid` | — | `{ public_key }` | the node's VAPID public key (NOTIFICATIONS.md §6) |
| `POST /api/push/subscribe` | `{ subscription, console?, kinds?, vapid? }` | `{ ok, kinds }` | register a browser's push subscription; kinds default to question+permission; `vapid` = `{ private_key, public_key }` (base64url) when the subscription was made with the console's own sender key (v0.29) |
| `DELETE /api/push/subscribe` | `{ endpoint }` | `{ ok, found }` | forget one |
| `POST /api/push/test` | `{ endpoint }` | `{ ok }` | send a test push now (502 with the push service's answer on failure) |
| `GET /api/push/subscriptions` | — | `{ subscriptions: [{ id, console, endpoint, kinds, created_at, last_ok, last_error }] }` | what is registered here |
| `GET /api/history?from=&to=&agent=&n=&mesh=` | — | `{ from, to, self, events: FleetEvent[], messages }` | the fleet timeline: events (`ask` with from=operator/bus, `turn` with duration/cost/reply, `tool`, `prompt`, `exit`, `spawn`/`revive`/`branch`) plus bus rows in the window, this node and reachable peers, each tagged with `node`; defaults to the last 24h |
| (any `/api/agents/{name}…`) | — | — | `bare@repo@<this node's mesh identity>` collapses to `bare@repo` before routing (v0.25.1): a board or link made on another node names agents fully qualified |
| `POST /api/agents/{name}/glance` | `{}` | `{ text, at }` | "stuck or thinking?": one line from a side copy of the agent, which is not disturbed (Claude: a one-shot fork saved nowhere; Codex: its ephemeral fork); 409 for agy or when it fails. The answer also shows in `summary.watch.glance` until the turn ends (PROPOSALS-2026-12-G §G3) |
| `POST /api/agents/{name}/take` | `{choice: "on"\|"off"\|"project"}` | `{ ok, projects }` | whether the agent takes ready work when idle, on every project it is on (§G4); `summary.take` is `{choice, on}`. `summary.goal` (Claude only, from v0.67.3): the session's `/goal` as its transcript records it — `{condition, active, set_at, checks, last_reason, last_check_at, ended ("met"\|"cleared"), ended_at, duration_ms, tokens, iterations}`, read on the watchdog's 30 s tick (a goal keeps its turn from ending); null when the session never set one |
| `POST /api/agents/{name}/consults` | `{ on }` | `{ ok, consults }` | whether the agent may ask side copies of your other agents (CONSULT.md); node owner only. The agent's row carries `consults` |
| `GET /api/agents/{name}/answers` | — | `{ tokens, why_not, permits, projects, servers, log }` | what a first question reads now, why the agent can't answer (or null), the projects it answers for and what a copy may use for each (`permits[].tools`, `permits[].aspen`), the MCP servers that can be picked, and other people's questions in full, each with the MCP `tools` the copy called (ASKING.md); node owner only |
| `PUT /api/agents/{name}/answers` | `{ project, allowance, text?, tools?, aspen? }` | `{ ok }` | let the agent answer other people's questions about the project, up to `allowance` tokens a day. `tools`: other MCP servers a copy may use, as in `side-tools`. `aspen`: whether it gets Aspen's reading tools (on). One left out stays as it was; node owner only, with `agent.run.write` on the project |
| `DELETE /api/agents/{name}/answers?project=` | — | `{ ok }` | it stops answering at once; node owner only |
| `GET /api/boards/{id}/answers` | — | `{ answers, yours, shared, may_list, admin }` | who answers for the project, asked of each answering node; `holds` is null when that node can't say |
| `PUT /api/boards/{id}/answers` | `{ id, text }` | `{ ok }` | when to ask that agent; `agent.run.write` |
| `DELETE /api/boards/{id}/answers` | `{ id }` | `{ ok }` | take the agent off the list; `project.admin` |
| `GET /api/boards/{id}/code` | — | `{ parts, found, folders, nodes, admin, may_offer, may_read, off }` | the parts of the project's code and the machines that share one (CODE.md); a place's `path` and `leave_out` only for its own person |
| `PUT /api/boards/{id}/code` | `{ id?, name, what, kept, origin? }` | `{ id }` | add a part, or change one; `project.admin` |
| `DELETE /api/boards/{id}/code` | `{ id }` | `{ ok }` | remove a part, or take a machine off it; `project.admin` |
| `POST /api/boards/{id}/code/look` | `{ node?, path, leave_out? }` | `{ git, origin, count, secrets, left_out, files, check }` | what sharing a folder would show; node owner only |
| `PUT /api/boards/{id}/code/place` | `{ node?, part, path, leave_out? }` | `{ ok }` | let the project read the folder; node owner only |
| `DELETE /api/boards/{id}/code/place` | `{ node?, part }` | `{ ok }` | stop sharing it; node owner only |
| `GET /api/boards/{id}/code/reads?node=` | — | `{ reads }` | what other people's agents read there; node owner only |
| `PUT /api/agents/{name}/side-tools` | `{ allow: ["server", "server/tool"] }` | `{ ok, side_tools }` | the MCP tools the agent's side copies may use (CONSULT.md); none at first; node owner only. `GET …/mcp` answers `side_tools`, and `side_servers`: the servers that can be picked |
| `POST /api/agents/{name}/recap` | `{}` | `{ text, took_ms, at }` | the harness's own one-line recap (Claude `/recap`), nothing entering the conversation; 409 mid-turn or with one in flight, 501 for a harness without one (CATCH_UP_AND_SEARCH.md) |
| `GET /api/search?q=&limit=&repo=&project=&agent=&kind=&since=&until=&mesh=&stream=` | — | `{ q, sessions: [...as before...], results: [{ node, kind, source, title, snippet, rank, ts, repo, agent, project, extra }], indexed, scanned, nodes, nodes_failed, took_ms }` | ranked search over each node's FTS5 index (`index.db`): transcripts, project files, Brief, decisions, work items, memory, and bus messages. `kind` is one of `transcript`, `file`, `brief`, `decision`, `work`, `memory`, `message`; `project` keeps hits from that project and its members; `since`/`until` are RFC 3339. Each word must match; when no row has every word, rows with any word of three or more letters come back. `snippet` marks the match with U+0001 and U+0002. `indexed` is false while the index is still being built, and the node then answers with the older text scan, `sessions` only; a peer from before the index answers the same way. `sessions` keeps its earlier shape (Proposal 2026-12-I §I1) |
| `GET /api/search?…&stream=true` | — | `{ job, pending, done: false, …the same fields, empty… }` | starts the search and answers at once. The console polls the job, and each node's rows are merged in when that node answers. Only nodes are asked, never consoles. A node before streaming ignores `stream` and answers whole, with no `job` |
| `GET /api/search/job/{id}` | — | the search's fields so far, plus `job`, `pending` (nodes not yet answered), and `done` | 404 when the job ended more than five minutes ago, or was stopped |
| `DELETE /api/search/job/{id}` | — | the answer so far, `done: true`; `pending` names the nodes no longer awaited | stops waiting on the nodes that haven't answered |
| `GET /api/node/autostart?node=` | — | `{ supported, kind, enabled, unit, path, supervised, supervisor }` | auto-start at login as the user (AUTOSTART.md); `GET /api/node` carries the same under `autostart` |
| `PUT /api/node/autostart` | `{ enabled, node? }` | `{ started, pid, enabled }` | enable/disable, here or on a peer; runs as a detached `aspen autostart enable\|disable` (enabling restarts the daemon under the supervisor) — poll the status |
| `GET /api/links` | — | `Link[]` | declared links: `{ id, src, dst, two_way, purpose, urgency }`; endpoints are `agent:name@repo[@node]`, `repo:handle[@node]`, `node:name`, `operator` |
| `POST /api/links` | `{ from, to, two_way?, purpose?, urgency? }` | `{ ok, id }` | declare a link (bare `@x` / `#x` accepted); mirrored to any peer node hosting an endpoint |
| `DELETE /api/links/{id}` | — | `{ ok }` | remove a link (mirrored) |
| `GET /api/mesh/hosts` | — | `{ node, every_secs, nodes: [{node, self, link_up, version, serves, samples: [{at, cpu, cores, load?, mem_used, mem_total, swap_used, swap_total, uptime, top: [{name, count, cpu, mem}]}], signin: [{harness, signed_in, method, plan, ends_at, checked_at}], runtimes: [RuntimeStatus] \| null}], runtimes: {newest: {claude, codex, agy}, published: [harness], asked_at, newest_error, update_all} }` | each node's machine readings, oldest first, the last 15 minutes (SERVICING.md §8b); this node first; a peer on a version before 0.63.0 has none. `serves` as in `GET /api/mesh` |
| `GET /api/machine/notices?node=` | — | `{ node, notices: [{id, text, at, expires \| null, by, told: [agent], waiting}] }` | the notices in effect for every agent on a machine (SERVICING.md §8f); `waiting` is how many agents would still get it |
| `POST /api/machine/notices` | `{node?, text, expires?}` | as `GET` | post one; `expires` in seconds since 1970 |
| `DELETE /api/machine/notices/{id}?node=` | — | as `GET` | retract one |
| `GET /api/runtimes?node=` | — | `{ node, runtimes: [{harness, installed, version, needs_restart, from_image, checked_at, running: [{version, agents}], run: {id, harness, state, from, to, output[], started_at, finished_at, by, seen} \| null, again: {started_at, finished_at, done[], left: [{agent, why}]} \| null}] }` | a node's runtimes (SERVICING.md §8d); `run.state` is `running`, `updated`, `already_newest`, `failed`, `timed_out`, or `interrupted` |
| `POST /api/runtimes/check` | — | `{ ok }` | every linked node reads its versions again, and this one asks npm and agy's release server for the newest |
| `POST /api/runtimes/update` | `{node?, harness}` | `{ run }` | start the runtime's own update command there; answers with the run, which goes on. While one runs, answers with that one. 409 when the node can't |
| `POST /api/runtimes/update-all` | `{harness}` | `{ update_all: {harness, order[], done[], current, failed: [node, why] \| null, stopped, started_at, finished_at} }` | every machine that is behind, one at a time, stopping at the first failure; `DELETE` stops after the current one |
| `POST /api/runtimes/again` | `{node?, harness}` | `{ again }` | start the idle agents that run another version than the installed one again |
| `POST /api/runtimes/dismiss` | `{node?, harness}` | `{ ok }` | take a bad ending out of Needs you |
| `GET /api/signin?node=` | — | `{ node, signin: [...], runtimes, job: {id, harness, state, takes_code, error, started_at, by} \| null }` | a node's model sign-ins and the sign-in running there; `job.address` is always null here (SERVICING.md §8c) |
| `POST /api/signin/check` | `{node?}` | as `GET /api/signin` | check the node's sign-ins now |
| `POST /api/signin/start` | `{node?, harness}` | `{ job }` with `address` | run the runtime's own sign-in on the node; answers once the program prints its address; 409 while another sign-in runs there |
| `POST /api/signin/code` | `{node?, id, code}` | `{ job }` | pass the code from the sign-in page to the program; answers when it finishes (state `done` or `failed`) or after 45 s (`checking`) |
| `POST /api/signin/cancel` | `{node?, id}` | `{ job }` | stop the sign-in |
| `GET /api/mesh/repos` | — | `{ nodes: [{node, self, reachable, repos}] }` | mesh-wide repo registry grouped by node (this node + each peer); an unreachable peer lists no repos |
| `GET /api/settings` | — | `Settings` | node settings: per-harness default CLI args, daemon defaults, topology, `update` policy. `?node=` reads a peer's |
| `PUT /api/settings` | partial `Settings` | `{ ok }` | **merge**: only the fields present change, in each section too, and `null` clears one. `?node=` changes a peer's, except how it starts, listens, and lets consoles in, and a command for notices; arg strings and the update policy are validated |
| `GET /api/speech` | — | `{ machine, state: "off"\|"getting"\|"ready"\|"failed", here, got, size, error, running, on_gpu, gpu, gpu_failed }` | speech to text (SPEECH.md) on the machine that reads it for this node: itself, or the one in its settings. `?node=` names another. `got` and `size` are bytes, while it downloads; `on_gpu` and `gpu` are null until the model has started |
| `POST /api/speech` | `{ id, how?: {live, language, verbatim}, at, sound, end?, cancel? }` | `{ settled, guess, starting }`, or `{ text }` once done | one piece of speech. `id`: made up by the console, one for each time someone speaks. `sound`: base64 of 16-bit little-endian samples, 16,000 a second, one channel; `at`: where it starts, in bytes, so a piece sent twice counts once. With `end`, the answer waits up to 8 s for the text; without it, ask again |
| `DELETE /api/speech` | — | as `GET` | delete the speech model and its program, once speech to text is off there. `?node=` names another |
| `GET /api/measurements?weeks=` | — | `{ on, list: [{name, unit, ranges[], labels[], asks}], weeks: [{v, week, os, arch, saved_at, stopped, by_version: {<version>: {since, until, figures: {<name>: {<labels>: {n, sum?, ranges?}}}}}}] }` | how this node behaves, newest week first; 4 weeks unless `weeks` says otherwise ([MEASUREMENTS.md](MEASUREMENTS.md)) |
| `POST /api/measure` | `{ items: [{name, labels[], value?}] }`, at most 500 | `{ on, kept }` | what a console timed and counted. The node keeps only names and labels on its list, and turns a called path into its route's pattern. `on: false`: stop sending |
| `GET /api/mesh/measurements?weeks=` | — | `{ this_week, last_week, list, nodes: [{node, self, age, linked?, answered?, older?, on, weeks}] }` | the same from this node and each linked one, for Mesh → Health. `older`: the node's version doesn't measure |
| `GET /api/mesh/report?weeks=&node=` | — | `{ name, text, machines }` | the same as Markdown to read and share, for every machine or the one named. It numbers the machines and names none; `name` is a file name |
| `/api/joins`, `/api/boards/{id}/join` | see JOIN.md §5 | | join projects of your own mesh to an organization (docs/JOIN.md) |
| `GET /api/backup?node=` | — | `BackupState` | a machine's backups (docs/BACKUP.md): `dir`, `key` (the recovery key's id), `nightly`, `days`, `weeks`, `last`, `running`, `history`, `others`, `restoring`, `restored`, `home` |
| `PUT /api/backup?node=` | `{ dir?, cloud?, key?, nightly?, days?, weeks?, work? }` | `{ ok }` | changes only the fields present. `key` is the public half, base64. `dir` can be a folder, `node:<name>`, `s3://…`, or `azure://…` (BACKUP.md §11), and `cloud` is `{endpoint?, region?, id?, secret}` |
| `GET /api/backup/work?node=` | — | `{ repos }` | repositories with work that's only on that machine. The node's owner only |
| `POST /api/backup/run?node=` | — | `{ run }` | start a backup |
| `POST /api/backup/open`, `/plan`, `/restore`, `/close` `?node=` | see BACKUP.md §10 | a plan, or `{ run }` | open a backup with the recovery key, then fill in or go back |
| `GET /api/mesh/backup` | — | `{ node, nodes }` | `GET /api/backup` of every machine, with what one that's off last said |
| `POST /api/mesh/backup` | — | `{ node, nodes }` | start one on every machine. Each answers with its `run` |
| `GET /api/update?node=` | — | `UpdateStatus` | servicing (docs/SERVICING.md): `current`, `available` (newer release: version/tag/published_at/notes), `latest`, `behind`, `withdrawn`, `skipped`, `soaked`, `last_check`, `state` (`ready` / `draining{since,by,when,waiting_on,overdue,target}` / `updating`), `policy`, `policy_effective`, `waiting_on` (what a quiet drain would wait on right now), `inventory{os,arch,started_at,pid}`, `last_outcome`, `rollout`. With `node`, a peer's own status |
| `POST /api/update` | `{ when?: quiet\|now, node? }` | `ServiceState` | ask a node to update: drain (refuse spawns, wait for the quiet gate), then run the unattended updater. `now` skips the gate — turns in flight are lost (sessions revive). 409 if nothing newer is known or an updater already runs |
| `DELETE /api/update` | `{ node? }` | `{ ok, cancelled }` | cancel a drain (not an updater already running) |
| `POST /api/update/check` | `{ node? }` | `{ ok, latest, tag, behind }` | check the release channel now. `node: "*"` checks this node and every linked peer concurrently → `{ ok, behind: n, results: { node: {ok, latest, behind} \| {ok:false, error} } }` |
| `PUT /api/update/policy` | `{ node?: name\|"*", policy: UpdatePolicy }` | `{ ok, results? }` | set the update policy (`mode: notify\|auto`, `window`, `soak`, `skip`, `check`) on this node, a peer, or (`*`) every linked node |
| `POST /api/update/fleet` | `{ when? }` | `Rollout` | rolling update: every linked peer one at a time (each when quiet), this node last; stops at the first node that doesn't come back on the target |
| `DELETE /api/update/fleet` | — | `{ ok, stopping }` | stop the rollout after the node in progress |
| `GET /api/logs?node=&lines=` | — | `{ lines[] }` | tail `aspen.log` on this node or a peer (max 2000 lines) |
| `POST /api/agents/{name}/message` | `{ text, attachments? }` | `{ uuid }` — or **202** `{ queued, note, notes }` | operator input into the session. For a remote agent whose node has no live link right now, the text is queued on the bus instead of failing (store-and-forward + relay mailbox) and delivers when the link returns The body may be up to 34 MB (the composer's 24 MB of attachments, base64'd); larger is 413 |
| `POST /api/agents/{name}/interrupt` | — | `{}` | abort the in-flight turn |
| `POST /api/agents/{name}/permission/{request_id}` | `{ allow, message?, updated_input?, updated_permissions? }` | `{}` | answer a prompt. Deny: `message` shown to the model. Allow: `updated_input` replaces tool input — for AskUserQuestion send `{questions: <echo>, answers: {"<question text>": "<option label>"}, response?}` (§7.6). `updated_permissions`: echo the prompt's `suggestions` verbatim for "always allow" |
| `POST /api/agents/{name}/branch` | `{ label?, at?, as? }` | `Agent` | branch here. Without `as` (**move**): fork the session (optionally from message `at`), move this name onto the fork, and only then bookmark the transcript it left (`branch`, labeled) — a failed fork leaves the name where it was, running, and no bookmark. The head moves when the runtime announces the new id, at the first turn on the branch; until then the agent carries `fork_pending: true` ("no turn yet"). With `as` (**split**): the fork starts as a NEW agent named `as` in the same repo and this agent keeps its session; returns the new agent. Lineage links the fork to its parent either way. The console opens a card on every entry to the verb (PROPOSALS-2026-09-J.md §4.2). On a peer's agent the reply's `name` is qualified `key@node` like a remote spawn's (v0.36.1) |
| `POST /api/agents/{name}/branch/undo` | — | `Agent` | undo a move branch before its first turn (`fork_pending`): the name goes back onto its transcript in place and the bookmark the branch left is removed. 409 once the branch has its own transcript ("move the name back to the earlier point instead"), and 409 for a name that was *started* on the branch (a split: nothing to go back to — stop it) |
| `POST /api/agents/{name}/rename` | `{ to }` | `{ name, bare }` | rename a **stopped** name: the agents row, bookmarks, lineage, events, notices, inputs, replicas, adoptions, channel membership, the bus record, links and board panes (node-qualified) follow; boards touched are bumped so peers merge them. 409 while the name is running or the new name is taken. On a peer's agent the reply's `name` is node-qualified |
| `POST /api/agents/{name}/keep-transcript` | `{ others_get: "copy" \| "fresh" \| "merge" }` | `{ others }` | two or more names on one transcript (every revive refuses): `{name}` keeps it, and each other name gets its own copy (`copy`: a branch of it, as move-to gives; the process starts and waits), a fresh start (`fresh`: the name stays, on no transcript), or is folded into `{name}` (`merge`: its bookmarks, lineage, events, notices, inputs, replicas, adoptions, channel seats, bus record, links and board panes name `{name}`, and its row goes; a seat `{name}` already has is kept once). 409 while another of the names is running. On a peer, proxied |
| `POST /api/agents/{name}/move-to` | `{ session, at? }` | `Agent` | move a name onto a transcript in its repo: the name relaunches on a fork of `session` (never in place — one writer per transcript), and the transcript it was on is kept as a bookmark (`move`). Restarts a live name |
| `GET /api/agents/{name}/bookmarks` | — | `{ head, lineage: [{session_id, fork_message}], bookmarks: Bookmark[] }` | the name's current head, its parent chain, and its bookmarks (`reason`: branch / move / swap / manual) |
| `POST /api/agents/{name}/bookmarks/{id}/resume` | `{ as? }` | `Agent` | resume a bookmark. Without `as` this is `move-to` at the bookmark's session/point. With `as`, a NEW agent starts from the bookmark instead and this one stays put (returns the new agent) |
| `DELETE /api/agents/{name}/bookmarks/{id}` | — | `{ ok }` | forget a bookmark (transcripts on disk are untouched) |
| `POST /api/agents/{name}/revive` | — | `Agent` | bring a registered-but-down agent back by resuming its stored session (history intact) |
| `DELETE /api/agents/{name}` | — | `{}` | shutdown ladder |
| `GET /api/agents/{name}/files` | `?dir=<path>` | `{dir, root, root_label, parent, entries: [{name, kind, is_dir, size, mtime, served, hidden}], truncated}`; no `dir`: `{roots: [{label, path, exists}], named: [{path, stat}], since}` | the agent's file space one directory at a time (PROPOSALS-2026-10-R.md), gated exactly like `/file`: the repo, the session's data, plans, temp (entries changed since the session started), its attachments; a link out of these is listed `served: false`; `.git` left out; dotfiles and gitignored names `hidden`; at most 2,000 entries. `named` lists files the session's tool calls named outside the roots. Remote agents via the `file_list` op.. `hidden` marks a dotfile or a name that git ignores; the console hides dotfiles only |
| `GET /api/agents/{name}/file` | `?path=&stat=1&download=1` | the file's bytes, or its stat | a file over 32 MB answers 413 unless `download=1` or a `Range` header asks for it. One range (`bytes=a-b`, `a-`, or `-n`) answers 206 with `content-range`; a range past the end, 416. A remote agent's file is read from its node in 256 KB pieces, four at a time, and passed on as they arrive. Through a relay, the console asks for 1 MB ranges, since one answer there has a size limit and 20 seconds. |
| `GET /api/agents/{name}/files/find` | `?q=&root=&limit=50` | `{root, files: [{path, rel, ignored, size, mtime}]}` | go to file (v0.64, PROPOSALS-2026-12-E §E-3): files under `root` (one of the agent's served folders; the repo by default) with every word of `q` in the path, best first, then those with its characters in order (`sopafi` finds `some/path/file.md`). In a git work tree, from `git ls-files` (tracked, and untracked but not ignored). The `file_find` op for remote agents.. Files that git ignores come after the others, with `ignored`; dotfiles and build output (`target`, `node_modules`, `dist`, `.venv`, `__pycache__`) among them are left out |
| `GET /api/agents/{name}/files/recent` | `?limit=50` | `{repo, files: [{path, name, size, mtime}]}` | the newest-modified files in the repo, however they were written (skips `.git`, `node_modules`, `target`, `dist`). The `file_recent` op for remote agents. |
| `GET /api/agents/{name}/transcript` | `?after=<uuid>` `?tail_bytes=<n>` `?before=<uuid>` | `TranscriptItem[]`, or `{items, after_found, earlier}` | rehydrated history from the runtime's on-disk transcript — render above the live stream when opening a session. `after`: only the items after that user line (`{items, after_found}`). `tail_bytes` (v0.49.1): a page, the newest ~n bytes (clamped 256 KB–48 MB) starting at a user line; `earlier` is the cursor (a user line's uuid) for the page before, null at the start; with `before`, the page before that line. A delta that outgrows the budget is answered as a fresh page (`after_found: false`). The console asks for 8 MB pages: a whole long session (tens of MB, half of it inline images) ran past the relay's 64 MB reply cap. Since v0.49.2 (PROPOSALS-2026-10-Q.md) a page is **what follows the latest compaction** (at least 256 KB, at most the budget), a compaction is an item `{role: "compaction", uuid, timestamp, trigger, pre_tokens, post_tokens, summary}`, and Claude transcripts are read **from the end of the file** (cursor `o:<byte offset>`; other stores' cursors are item uuids). Treat `earlier` as opaque. |
| `GET /api/sessions?repo=/path&node=` | — | `SessionInfo[]` | `node` enumerates on that peer. enumerate a repo's sessions from disk (newest first); `user_messages == 0` is a warm spawn, hide it unless a name is on it. `title` has the harness's slash-command markup stripped. Each row says what the node knows about the transcript: `agent` (the name on it, local key) with `state` `"current"` (the name's transcript now; `agent_live`, `agents` lists every such name) or `"earlier"` (a bookmark: `label`, `bookmark_id`); `branch_of` (the name it was branched from, per lineage or an open adoption, whose `adoption_id` rides along); none of these when Aspen knows nothing. A branch that has not taken a turn (`fork_pending`) is not counted as on its parent's transcript; the parent's row lists such names in `pending` so a stalled branch is never invisible. When the repo has an mcc register (`.mcc/sessions`), rows carry `mcc_name`/`mcc_args`/`mcc_skip` |
| `GET /api/bus/log?n=&sender=&recipient=&thread=&record=&urgency=&q=` | — | `BusMessage[]` | the trail, chronological; all filters optional (`q` = body substring) |
| `POST /api/bus/send` | `{ to, body, urgency?, thread?, record? }` | `{ notes: string[] }` | send **as @operator**. `to` is `@agent`, `#channel`, `@operator` |
| `GET /api/operator/inbox` | — | `BusMessage[]` | undelivered messages addressed to the operator |
| `POST /api/operator/inbox/read` | — | `{}` | mark operator inbox delivered |
| `GET /api/repo/skills?repo=/path` | — | `SkillEntry[]` | list a repo's skills + commands (from disk) |
| `GET /api/repo/skill?repo=/path&rel=.claude/skills/x/SKILL.md` | — | `{ content }` | read one skill/command file |
| `PUT /api/repo/skill` | `{ repo, rel, content, reload? }` | `{ ok, reloaded_sessions }` | write a file; `reload` (default true) reloads live sessions in that repo |
| `DELETE /api/repo/skill?repo=&rel=` | — | `{ ok }` | delete a skill/command file |
| `POST /api/agents/{name}/reload` | — | inventory | reload one live session's plugins/skills/commands |
| `GET /api/agents/{name}/runtime` | — | `{ handshake, inventory }` | the runtime's own view: handshake `commands[]`/`models[]`/`output_style`, and the `system/init` inventory (tools/skills/mcp as loaded). Source for slash autocomplete |
| `GET /api/agents/{name}/context` | — | context usage | rich breakdown from `get_context_usage`: `categories`, `gridRows`, `maxTokens`, `autoCompactThreshold`… Poll at turn end, never mid-turn |
| `POST /api/agents/{name}/model` | `{ model }` | `{}` | set the model (null/"default" resets). A running agent uses it from its next turn, and it's kept for each start (before v0.89.0: only until the agent started again). Works on a stopped agent |
| `POST /api/agents/{name}/mode` | `{ mode }` | `{}` | permission mode: default/acceptEdits/bypassPermissions/plan/dontAsk |
| `POST /api/agents/{name}/title` | `{ title }` | `{}` | operator display title (null clears; the @name stays the bus identity) |
| `POST /api/agents/{name}/charter` | `{ charter }` | `{}` | update the stored charter — applies at next spawn/revive. A resumed Claude or Codex session keeps the instructions it started with, so Aspen gives it the changed lines: Codex as a developer message (`thread/inject_items`), Claude as a message with its next turn (w-7dfa) |
| `GET /api/needs` | — | `{ prompts[], inbox[], adoptions[], memory[], signin[], runtimes[] }` | THE MESH-WIDE OPERATOR INBOX: every open permission prompt/question (local + every connected node; remote agents named `name@node`) + @operator mail from every node (`node` field, null=local) + open **adoptions** (below); `signin` lists every node's sign-ins that ended or end within three days, from the roster (SERVICING.md §8c). |
| `GET /api/adoptions` | — | `Adoption[]` | sessions that happened to an agent outside Aspen, answered ones included: `kind: fork` (a new session forked from the agent's session — `parent_session`, `fork_message`) or `kind: resumed` (the agent's head grew while it was down — someone opened it in a terminal). Detected from transcripts on disk every 15s, or within a second via the hooks (`aspen hooks install`). Nothing moves until answered |
| `POST /api/adoptions/{id}` | `{ action: carry\|split\|ignore\|revive, name?, node? }` | `{ ok, agent? }` | answer one. `carry`: the agent's name moves to the fork (old tip bookmarked; a live process is restarted onto it). `split`: a new agent `name` resumes the fork in place; the original keeps its session. `revive` (resumed): bring the agent back on its head. `ignore`: leave it. `node` answers on a peer |
| `POST /api/adoptions/scan` | — | `{ ok, raised[] }` | run the detector now |
| `POST /api/hooks/session` | Claude Code hook JSON | `{ ok }` | what `aspen hook` relays from the SessionStart/SessionEnd hooks: a nudge to scan (recorded as a `hook_session` event) |
| `POST /api/needs/read` (body `{ids?, node?}` since v0.44.1: one card on one node; no body = everything everywhere) | — | `{}` | mark operator mail read, locally and on every connected peer |
| `GET /api/dms` | — | `[{a,b,last_at,messages}]` | direct-message pairs (non-channel traffic), newest first |
| `GET /api/dm?a=&b=&n=` | — | `BusMessage[]` | one direct conversation, chronological |
| `GET /api/bus/post/{post}` | — | `BusMessage[]` | per-recipient receipts for one logical post — watch a routed message land (delivered/ingested per recipient) |
| `GET /api/mesh` | — | mesh info | `{ in_mesh, mesh, node, peers:[{node,url,link_up,agents}], relay:{url,connected_at} }` |
| `POST /api/repos/trust` / `untrust` | `{ path }` | `{ ok }` | record / revoke repo trust |

### Repo

```jsonc
{ "path": "/home/u/src/proj", "skip_permissions": false,
  "last_used_at": 1756500000.0, "sessions": 12, "live_agents": 1 }
```

### SkillEntry

```jsonc
{ "name": "greet", "rel": ".claude/skills/greet/SKILL.md",
  "kind": "skill" | "command", "description": "…" | null }
```

Remote addressing (`name@node`) works on message, interrupt, permission,
revive, shutdown, transcript, events, and reload — the console drives
agents on any node through this node.

### Agent

```jsonc
{
  "name": "arch",
  "repo": "/home/u/src/proj",
  "channel": "proj",           // auto repo channel
  "session_id": "uuid",
  "charter": "…" | null,
  "live": true,
  "turn_state": "idle" | "busy" | null,  // null when not live
  "hosted": bool,                        // an agent host holds it: it outlives a node restart (v0.59.0)
  "pending": 0                  // undelivered bus messages held for it
}
```

### BusMessage

```jsonc
{
  "id": 7, "sender": "ping", "to_display": "@pong", "recipient": "pong",
  "urgency": "gating" | "normal" | "notice",  // for the recipient to read; it changes no timing
  "body": "…", "thread": "t-1" | null, "record": "…" | null,
  "created_at": 1756500000.0,
  "delivered_at": 1756500001.0 | null, "delivered_via": "wake" | "boundary" | "interrupt" | "inbox" | "rode-along" | null,
  "ingested_at": 1756500001.5 | null   // runtime replay-ack: proof of ingestion
}
```

### TranscriptItem

```jsonc
{ "role": "user" | "assistant",
  "text": "…",                    // full markdown text
  "bus": true,                     // user items only: an [aspen bus] injection
  "tools": [{ "id": "toolu_…", "name": "Read" }],  // assistant items only
  "uuid": "…", "timestamp": "2026-…" }
```

### SessionInfo

```jsonc
{ "session_id": "uuid", "title": "…" | null, "entrypoint": "aspen" | "cli" | null,
  "modified": 1756500000.0, "user_messages": 12 }
```

## WebSocket: `GET /api/agents/{name}/events`

Upgrades to a WS that streams the session's normalized events as JSON text
frames, exactly the `SessionEvent` shape (tagged by `kind`, snake_case):

```
runtime_init | text_delta | assistant_message | tool_use | tool_result
| user_sent | user_replay | permission_asked | permission_settled | turn_ended
| status | stderr | raw | exited
```

Key kinds for the console:

- `text_delta { text, thinking }` — token streaming. Paint into the open tail
  bubble; see the snapshot-reconciling merge rules in
  `docs/reference/CLAUDE_RUNTIME_REFERENCE.md` §5.2.
- `assistant_message { message_id, raw }` — block snapshot for reconciliation.
- `tool_use / tool_result` — render as cards; `raw` carries everything.
- `permission_asked { request_id, tool_name, input, suggestions }` — render a
  permission card; answer via the REST endpoint. A later
  `permission_settled` for the same `request_id` (any source) closes it.
- `user_sent { uuid, text, taken }` — the node wrote a user message into the
  session: from any console, the queue, or the bus. Match your own by `uuid`.
  `taken`: the runtime has it, and no `user_replay` follows (Codex).
- `turn_ended { subtype, total_cost_usd (SESSION-CUMULATIVE — label it so),
  duration_ms, result_text }` — the only signal that unblocks the composer.
- `exited { code }` — the session is gone; offer resume.

The socket sends only live events; history comes from the transcript
endpoint. Multiple sockets per session are fine
(broadcast fan-out). A client may send text frames; they are ignored today.

## WebSocket: `GET /api/changes`

Says what changed, so a console asks for that and doesn't poll (`feed.rs`, `ui/src/feed.ts`). Each
text frame is

```jsonc
{ "covered": ["agents", "live", …], "changed": ["needs"] }
```

- `changed`: the topics with something new. A frame carries no content: ask the endpoint. The first
  frame comes at once and names none; ask for everything after it. A quiet socket sends an empty
  frame every 25 seconds.
- `covered`: the topics the node announces in full. `needs`, `mail`, and `notices` also come from
  other nodes, so they're missing while a linked node is older than this feed or hasn't answered yet.
  Poll a topic that isn't covered.

| topic | what to ask for |
|---|---|
| `agents` | `/agents`, `/activity`, `/activities` |
| `live` | who is running, busy, or idle: a part of `agents` that changes less |
| `needs`, `mail`, `notices` | `/needs`, `/operator/mail`, `/notices` |
| `boards`, `work`, `files` | the projects, their work items, their files |
| `node` | `/node`, `/update`, and the other nodes' versions in `/mesh` |

Through a relay, a console subscribes with `{t: "sub", id, agent: "*changes"}` and gets the frames as
`ev`. A node watches its peers with `*changes-here`, which names only what changed on that peer. An
older node has no such agent and answers `sub_end`. While nobody watches, the node compares nothing.

Not everything is covered: a memory conflict is looked for every 3 seconds, and what only time
changes (a sign-in about to end) isn't announced. The console still asks once a minute.

## Static

Everything not under `/api` serves the SPA from `ui/dist` (SPA fallback to
`index.html`).


## Migration (v0.11) — MIGRATION.md

- `POST /api/agents/{name}/move` body `{to, mode?: "move"|"copy", repo?, name?, apply_patch?}` — the
  target node pulls the session's bundle from its home over the mesh, installs it, revives it (in
  place for a move, as a fork for a copy) and, for a move, tombstones the source. Response: the
  target's report `{name, node, repo, session_id, mode, files, bytes, memory_conflicts, notes,
  residue, revived, revive_note, rehomed, harness_version}`. Errors: 400 (same node), 502 with the
  target's message (a failed preflight leaves the source running; a failure after export restarts it).
- `GET /api/agents/{name}/move-repo?repo=<path>&as=<name>` — the plan for a move to another repo on
  the agent's node (MIGRATION.md §4c): `{from, to, old_repo, new_repo, harness, memory_files, dirty,
  live, warnings, blockers}`. Nothing changes.
- `POST /api/agents/{name}/move-repo` body `{repo, name?, memory?}` (`memory` defaults to `true`) —
  do the move. Response `{name, from, node, repo, old_repo, session_id, files, memory,
  memory_kept_beside, warnings, revived, revive_note}`. Errors: 409 with the blockers or the failure; on a failure after the
  stop, the old agent starts again in place. Remote agents are proxied to their node; the move is a
  Trust op from a peer.
- `POST /api/agents/{name}/export` body `{out, tiers?}` — write a `.aspen-session` tar on this node
  (the agent's home). Response `{out, files, bytes, session_id}`.
- `POST /api/sessions/import` body `{file, repo?, name?, apply_patch?}` — install a bundle file here;
  registers the agent, not live. Response: the import report.
- `GET /api/agents/{name}/moved` — where the agent that had this address is now: `{to}`, `null` when
  no agent moved away from it. It follows every move since. A moved agent isn't in `GET /api/agents`,
  and a message to its old address goes to the new one. In a repo's sessions, a transcript that a move
  left behind has `state: "moved"` and `moved_to`.
- `GET /api/agents/{name}/forget` — what forgetting the agent would do: `{plan: {name, repo,
  transcript, projects, work, waiting, earlier, blockers}}`. Nothing changes.
- `POST /api/agents/{name}/forget` — forget a stopped agent. It leaves its projects, its unfinished
  work items go back to nobody, and messages waiting for it are dropped. Its transcript, repo, and
  History stay. Response `{forgotten: <the plan>}`. Error: 409 while it runs. Remote agents are
  proxied to their node (`agent_moved`, `agent_forget_plan`, and `agent_forget`).
- Mesh ops: `session_spec`, `session_export`, `bundle_read`, `bundle_done`, `session_moved`,
  `session_pull`.


## Boards (v0.12) — BOARDS.md

- `GET /api/boards` — this node's boards (tombstones excluded), newest first.
- A board is served with the caller's own desk (Proposal 2026-12-J §4.4, BOARDS.md §16): `layout`,
  `tab_order`, `rail`, `pairs`, and a derived `bench` are that person's; `agents` says who is on the
  project. A `PUT` writes desk fields to the caller's desk, which needs only `project.read`; each shared
  field needs its own capability (`403` without it), and a pane or bench change that adds or removes an
  agent needs `agent.run.read` or `agent.run.write` for your own (`project.read` to remove it) and
  `project.admin` for anyone else's.
- On a project with more than one person, a board has `yours`: `{role, may, closed, whose, apart}`. `may` has
  the capabilities the caller holds there, `whose` maps each agent that is someone else's to its
  person, and `closed` lists those of them the caller can't open. `apart` is `{who, home, since}` while no other
  person's machine that holds the project, and no project home, can be reached, else null. Without `yours`, nothing is limited.
- `PUT /api/boards/{id}` body: a **patch**, the fields the operator changed (`name`, `layout`, `query`,
  `pairs`, `bench`, `tab_order`, `status`, `charter`, `notes`, `rail`); a field absent is kept, `null`
  clears it (an older console sends the whole board, which works the same). Each field sent is
  stamped by the node's hybrid clock (`stamps`, PROPOSALS-2026-11-A §A-9); `updated_at`, `stamps`
  and `deleted` in the body are ignored. Broadcasts the roster so peers pull. Response
  `{ok, changed, updated_at}`.
  - `bench` is `[{agent, at, slot?: {parent, index, size}}]`, members not shown right now but still the
    team (PROPOSALS-2026-10-T).
  - `mesh` is the mesh the project belongs to (Proposal 2026-12-J §4.1). It's read only when the
    project is made: it must name a mesh the node is in (else `400`), and absent means the primary
    mesh. After that the field is ignored; a project never changes mesh.
  - A project's `status` is `active` (or absent) | `paused` | `archived`; `charter` reaches every
    member at spawn and, on change, as an ambient notice; `notes` are the operator's, never sent to
    an agent; `rail` is `{shown, order}` (synced).
- Peers merge rows **field by field**: each field takes the later stamp (a tie goes to the larger
  value, never to an absent one); a row from a node before v0.53 (no stamps) stamps what it carries
  with its `updated_at` and keeps what it does not.
- `GET /api/boards/{id}/activity` — `{items: [{ts, kind: "event", event, detail} | {ts, kind: "message",
  message}]}`, oldest first: the project's events on this node (`project_joined`, `project_left`,
  `project_charter`, `project_goal`, `project_status`, `project_renamed`, `project_deleted`) and its team's messages
  (threads `project:<id>`, `board:<id>`, `pair:<id>:…`; ambient notices left out).
- `GET /api/boards/{id}/goal` — `{goal, move, stages, work, wakes_a_day, lead_may_close, needs_you, wakes}` (GOALS.md);
  `{goal: null}` without one. `move` is `{state, why?, items?}` with `state` one of `under_way`,
  `needs_lead`, `waiting_for_you`, `waiting`, `stage_end`, `said_met`, or null when the goal is paused, over, or can't run. A
  stage is `{id, title, done, total, closed}`. To set the goal, patch the record's `goal`.
- `GET /api/projects/removed` — `{projects: [{id, name, mesh, at, mode, record?, work?, files?}]}`, the
  projects this node was taken off (Proposal 2026-12-J §4.5), newest first. `mode` is `hide` (the copy is
  kept: `record`, `work`, and `files` paths, read-only) or `delete`. Node owner only.
- `DELETE /api/projects/removed/{id}` — delete a kept copy: its record, work items, file entries, and the
  blobs nothing else uses. It stays listed, as `delete`. `{ok, blobs}`; `404` for a project this node
  wasn't removed from.
- `DELETE /api/boards/{id}` — tombstone (the `deleted` field stamped; propagates across the mesh).
- Project state syncs project by project (Proposal 2026-12-J, J1). Each roster carries `sync: 2`
  and `projects: {<id>: <digest>}`, one digest over the project's board, work items, and file
  entries, cut for each peer to the projects its owner may read. On a mismatch the receiver sends
  mesh op `project_pull {project, have: {record, work, files}}` and gets back
  `{digest, record?, work?, files?}`: only the parts whose digest differs, nothing for a project
  the asker may not read. A pull that leaves the copies different (a held write) isn't repeated
  until either digest changes.
- For an older node of the mesh owner's, the roster also carries the whole-table digests
  (`boards_digest`, `work_digest`, `project_files_digest`), and mesh ops `boards`,
  `project_work`, and `project_files` return whole tables filtered to what the caller may read. A
  node pulls whole tables only from an older node of the mesh owner's.
- A project's holders (J3): the nodes whose person is on its role list, the `service` nodes the list names,
  and with no list the nodes of its `creator` (set once when it's made). Each roster's `projects`, `roles`,
  and `agents` are cut to what the peer holds, and `project_pull` and `project_blob` answer only a holder
  (MESHES.md §4, Holders).
- A project belongs to one mesh (J2). A roster carries in `projects`, and its role lists in
  `roles`, only the link's mesh's projects; a node takes a project's record, work, and files only
  over a link of the project's mesh, and fills a record with no `mesh` (from a node before J2)
  with the link's mesh. Mesh ops about one project (`project_pull`, `project_blob`,
  `project_activity`, `project_links*`) are refused on a link of another mesh, and the
  whole-table ops return only the primary mesh's projects. At start a node records every
  project from before J2 in its primary mesh.
- A project the team shares (PROPOSALS-2026-11-A §5, BOARDS.md §13):
  - `POST /api/boards/{id}/post {body, kind?: "message"|"decision", urgency?}` — the operator posts
    on the team thread (`kind: "decision"` also pins it). `{ok, notes}`.
  - `POST /api/boards/{id}/decisions {text}` — pin a decision; `POST /api/boards/{id}/decisions/{did}
    {pinned}` — pin or unpin one. With `{keep: true}` or `{instead}`, it answers a choice the team made
    without you (`for_now`, GOALS.md). Boards carry `decisions: [{id, at, by, text, pinned, edited?}]`,
    merged as a set by id.
  - `GET /api/boards/{id}/files` — `{files: [entry + here], total, limit, folder}`; an entry is
    `{project, path, rev, sha, size, by, node, at, ancestors, history: [{sha, size, by, at}],
    conflict, deleted}`.
  - `GET /api/boards/{id}/files/raw?path=…[&v=sha]` — the bytes (fetched from a peer when missing); one `Range` answers 206.
  - `PUT /api/boards/{id}/files?path=…` (raw body) or `POST /api/boards/{id}/files/upload {path,
    data_b64}` — write as the operator; `DELETE /api/boards/{id}/files?path=…`;
    `POST /api/boards/{id}/files/restore {path, sha}`.
  - `GET /api/boards/{id}/search?q=` — `{files: [{path, lines: [{n, text}]}], messages}`.
  - Linked folders (v0.61, PROPOSALS-2026-12-C): `GET /api/boards/{id}/links` — `{links: [{id,
    node, path, prefix, mirror_deletes, cap_mb, label, approved, reachable, status: {scanned_at,
    error, files, offline, too_large}, pending_deletes: [{path, at}]}]}`;
    `POST /api/boards/{id}/links {node, path, prefix?, label?, mirror_deletes?, cap_mb?}` (asked of
    `node`, which checks and approves the folder);
    `POST /api/boards/{id}/links/{link} {mirror_deletes?, label?, cap_mb?, delete_waiting?}` — change
    its settings, on the node that keeps it: only what is named changes, `label: ""` and
    `cap_mb: null` go back to the default, and a limit below what the linked files hold is refused.
    Deletes that wait go on waiting, except the paths in `delete_waiting`. Returns
    `{link, failed: [text]}`, `failed` being those it could not delete; `DELETE /api/boards/{id}/links/{link}`;
    `POST /api/boards/{id}/links/{link}/act {action: delete|keep|download|rescan, path?}`. A
    project save (`PUT /api/boards/{id}`) drops `links`. Mesh ops `project_links` (observe),
    `project_link_add` and `project_link_update` (trust), `project_link_remove`, `project_link_act`. `total` in
    `GET …/files` leaves out linked files (they have their own limit).
  - A project's home (Proposal J §4.6, docs/REPLICATION.md §6):
    `GET /api/boards/{id}/transcripts[?home=]` — `{home, transcripts: [{project, person, node,
    agent, session_id, repo, title, bytes, files, updated_at, main}]}`, only the ones you may read;
    `GET /api/boards/{id}/transcripts/{node}/{agent}[?home=&rel=&offset=]` — `{rel, offset, size,
    person, data}` (base64, 1 MB at most). Asked of the project's home when this node isn't it.
    Mesh ops `project_replica_offsets`, `project_replica_append`, `project_transcripts`, and
    `project_transcript` (all `project.read`, then the home's own check).
  - Pins (v0.64, PROPOSALS-2026-12-E): `GET /api/boards/{id}/pins` — `{pins: [{id, node, repo,
    repo_name, path, kind: file|dir, label?, by, at, state: ok|missing|away|refused|no_member, via,
    abs, size, mtime, error?}]}`; `via` is the member a pin opens through (a running one first) and
    `abs` its full path, for `/api/agents/{via}/file` and `/files`. `POST /api/boards/{id}/pins
    {agent, path, label?}` pins a file or folder in that member's repo (`path` absolute or
    repo-relative; refused outside the repo or when the agent is not on the project; a path already
    pinned returns its pin). `DELETE /api/boards/{id}/pins/{pid}` unpins. Boards carry `pins`, a set
    merged by id like `decisions` (an unpin is `removed` with a later `edited`); a project save
    drops `pins`.
  - Libraries of standards: `GET`, `POST /api/libraries`, and `/api/boards/{id}/standards…` (LIBRARIES.md).
    What an organization's collections published, for everyone in it: `GET /api/collections` and
    `GET /api/collections/{id}/pattern?name=&version=`.
  - Work (v0.67, PROPOSALS-2026-12-G §G1): `GET /api/boards/{id}/work` — `{items: [WorkItem]}`,
    each with `ready` and, when in progress with its assignee stopped, `nobody_on_it`.
    `POST /api/boards/{id}/work {title, body?, kind?, priority?, assignee?, blocks?}` adds one;
    `POST /api/boards/{id}/work/{wid}` patches it (`title`, `body`, `note` (appended), `kind`,
    `priority`, `status`, `reason`, `assignee` (`""` clears), `blocks`, `parent`, `labels`,
    `defer_until`, `deleted`). `POST …/work/import {jsonl}` brings in Beads items
    (`{added, updated}`); `GET …/work/export` returns Beads JSONL. Mesh: in the roster's project
    map and `project_pull` (above).
  - Work across projects ([WORK.md](WORK.md)): `GET /api/work` — `{now, projects, items}`: every
    open item of the projects you may read, without its body, with `turn` (`you`, `nobody`, `going`,
    `next`, `waiting`), `why`, `waits`, `frees`, `parts`, `note`, `asks_operator`, and `part_of`
    (`[{id, title}]`, the outermost first); each project
    has `days` (finished on each of the last 28 days), `finished`, `added_7d`, `team`, and `writes`.
    `GET /api/work/finished?days=7` — what was closed, newest first, with `closed_at`, and `older`,
    the number before that. `GET /api/boards/{id}/work/{wid}` — `{item, links}`, one item with its
    body, and how it stands to others: `part_of`, `parts`, `waits_on`, `holds_up`, `came_from`, and
    `led_to`, each `[{id, title, status, assignee}]`.
  - Requests (PROPOSALS-2026-12-I §I3): `POST /api/boards/{id}/work/request {to, title, body?}`
    asks project `to` for work on behalf of project `id`; the item lands in `to` with kind
    `request` and `metadata.request = {from, node, from_project, from_project_name, state,
    decided_by?, reason?}` (`state`: `open`, `accepted`, `declined`). A request is never `ready`,
    can't be claimed, and refuses `kind`, `status` and `assignee` patches.
    `POST …/work/{wid}/accept {kind?, priority?, assignee?}` makes it an ordinary item;
    `POST …/work/{wid}/decline {reason}` closes it. `GET /api/boards/{id}/work/sent` — requests
    project `id` sent, newest first, each with `to_name` and `state_text`. The sender's node tells
    the sender (an ambient message, or a `work_request` notice for the operator).
  - Memory (§G2): `GET /api/boards/{id}/memory` — `{notes: [{key, text, type, by, at, edited,
    carried}], bytes, budget, left_out}`; `POST …/memory {key, text, type?}` remembers (the same
    key replaces); `POST …/memory/forget {key}`. Boards carry `memory`, a set merged by id; a
    project save drops it.
  - Settings (§G): `work` and `memory` (absent: off; the node sets both true on a project the
    console creates), `watch_quiet_min`, `watch_tool_min`, `take_work`, `take`
    (`assigned_then_ready` | `assigned_only`), `take_agents` (`{agent: bool}`),
    `nudge` and `nudge_min` (w-2152: BOARDS.md §15), `memory_budget`.
  - `GET /api/boards/{id}/activity` gathers the team thread from every reachable peer (mesh op
    `project_activity`).
  - Mesh: in the roster's project map and `project_pull` (above); op
    `project_blob {project, sha, offset}` (`{size, data}` base64, 1 MB pieces). A blob is served
    only when a file of that project has it, as its contents or an earlier version, and the asker
    may read the project. A request without `project` is served only to the mesh owner's nodes. Roster agents carry `role`
    (their charter's first line).
  - `POST /api/templates/{id}/spawn` takes `role` (an index into a project template's `roles`).
- `POST /api/agents/{name}/effort` `{effort: low|medium|high|xhigh|max|null}` — the effort a Claude
  agent runs at: kept for its next start (`--effort`), set now on a running one with the harness's
  own `/effort` (no model turn); `null` is the model's default. Agents carry `effort`.
- Agents carry `setup` (from v0.89.0, `setup.rs`), what each is set to and what it says it runs:
  `model` (the one set; null is the runtime's default), `resolves` (what that means on its machine,
  when the runtime says), `ran_model` (the one its last reply named, kept while it's stopped),
  `mode`, `mode_label` and `posture` (while it runs), and `version` (its runtime's).
- Agents carry `fork_pending` internally (not in the API): a forking spawn sets it, the runtime's
  announced id clears it, and a revive while set forks again.


## Plugins (v0.13) — PLUGINS.md

- `GET /api/plugins` — `{marketplaces, rules, catalog, node}`.
- `PUT /api/plugins/marketplaces/{name}` body `{source: {source:"github", repo} | {source:"git", url} |
  {source:"directory", path}}`; `DELETE` tombstones. Both broadcast the roster; a put starts a sync.
- `PUT /api/plugins/rules/{id}` body `Rule {marketplace, plugin, scope_kind, scope, enabled, pin?}`;
  `DELETE` tombstones. Enabling starts a sync of that marketplace.
- `POST /api/plugins/sync[?marketplace=name]` — returns the catalog.
- `GET /api/plugins/effective?agent=name` — `{would_start_with, missing, running, updates}` (proxied to
  the home node for a remote agent).
- Agents carry `plugins` (what the process started with) and `plugin_updates`.
- Roster field `plugins_digest`; mesh ops `plugin_registry`, `plugins_sync`, `plugins_registry_view`,
  `plugins_effective`.
- Settings: `plugins.sync_minutes` (default 60).


## Activity (v0.14) — ACTIVITY.md

- `GET /api/agents/{name}/activities` — the ledger, newest first: `Activity {id, kind, label,
  tool_use_id, started_at, ended_at, status, detail, has_transcript}`.
- `GET /api/agents/{name}/subagent/{id}` — a subagent's transcript rehydrated like the session's.
- Agents (and roster entries) carry `activities: {running, agents, tasks, workflows, monitors}` while live.
- Mesh ops `activities`, `subagent`.


## Fleet activity, notices, usage (v0.15) — ACTIVITY.md, NOTIFICATIONS.md, USAGE.md

- `GET /api/activities` — every running activity across the estate, each with `agent` (full
  address) and `node`. Mesh op `fleet_activities`. Remote roster entries now carry `activities`.
- `GET /api/notices?since=node=id,…[&mesh=false]` — `{notices: [Notice {id, ts, node, agent, kind,
  title, body, link}], cursors: {node: id}}`; a node missing from `since` answers with its head only.
  Mesh op `notices {since}` → `{head, notices}`.
- `GET /api/usage?from=&to=` — `[{agent, node, repo, channel, title, session_id, live, usage:
  SessionUsage, window: {cost_usd, turns, priced}}]`. With `nodes=true`: `{rows, nodes: [{node, self,
  answered, linked, age}]}`; a linked node with `answered: false` is late, and is left out of `rows`; `GET /api/agents/{name}/usage` for one (proxied).
  Mesh op `usage {from, to}`. Rehydrated assistant items carry `usage {input, output, cache_read,
  cache_create}` and `model`.
- Settings: `notify {webhook?, command?, kinds?}`.


## Replication, memory, clock (v0.16) — REPLICATION.md, MEMORY.md, SYNC.md

- Settings: `replication {to?, repos?, accept?, keep_days?}`, `memory {sync?}`; CLI `aspen config
  replicate <node>|off`, `aspen config memory-sync on|off`.
- `GET /api/replicas` — replicas held here: `[{node, agent, session_id, repo, title, bytes, files,
  as_of, held_on, has_transcript}]`. `GET /api/agents/{name}/replica` — `{replica, home_up}`.
- `GET /api/agents/{name}/transcript` serves the replica when the home node's link is down.
- `POST /api/agents/{name}/move` accepts `from_replica: true`; a move to this node whose source is
  down starts from the replica automatically (mode copy, a fork).
- Mesh ops `replica_offsets {agent}` → `{offsets: {rel: bytes}}`, `replica_append {session_id, repo,
  title, ctx, rel, offset, data, truncate}` → `{bytes}`.
- Roster field `memory: {key: digest}`; mesh ops `memory_files {key}`, `memory_conflicts`,
  `memory_resolve {repo, rel, copy, choice}`. `GET /api/needs` gains `memory: [{node, repo, handle,
  rel, from, copy, at}]`; `POST /api/memory/resolve {node?, repo, rel, copy, choice: mine|theirs}`.
- Every mesh-wide row's `updated_at` now comes from the store's hybrid logical clock.


## Skills from Aspen (v0.58) — PROPOSALS-2026-11-F

- `GET /api/library/skills` — the mesh's skill library: `[{id, name, description, body, scopes:
  [{kind: everywhere|node|repo|project|agent, value}], updated_at}]`.
- `PUT /api/library/skills/{id} {name, description, body, scopes}` — add or change one (a name
  is lowercase letters, digits and hyphens, unique); `DELETE` removes it. Running agents' skill
  folders follow, on every node.

## One name for an agent (v0.57.1) — PROPOSALS-2026-11-E

- Every route that names an agent accepts its full address on the node it runs on:
  `name@repo@<this node>` is folded to `name@repo` (also `GET /api/dm`'s `a`/`b` and the bridge).
- Agent rows carry `address`: `name@repo@node`, the same from every node.
- Boards record members by full address; each node qualifies its own agents' local names on
  stored boards at startup.

## The operator's mail (v0.57) — PROPOSALS-2026-11-D

- `GET /api/operator/mail?limit` — `{mail: [message + node, self], unread, nodes: [{node, self, age,
  answered, linked}]}`: every message to the operator from this node and every peer (asked at once,
  each answer kept; an away node's last known), read and unread, newest first. Senders on a peer are
  named with `@node`.
- `POST /api/operator/mail/read {items: [{node, id}], read}` — read, or unread again, on each
  message's node (mesh op `mail_read`; `operator_mail` lists).
- `GET /api/needs` asks peers the same way and carries `nodes`.
- `GET /api/dms` and `GET /api/dm?a&b` gather from every node (mesh ops `dm_pairs`, `dm_log`); a
  peer's names carry `@node`; a thread merges by uuid.
- Answering an agent (`POST /api/agents/{name}/message`) no longer marks its mail read.

## Where a session works (v0.56) — PROPOSALS-2026-11-C

- The serving rule (file, files, stat, read) also admits: files named by the session's subagents'
  tool calls; every worktree of the agent's repo; every git checkout the session wrote in or ran a
  shell command in; and folders the operator added.
- `POST /api/agents/{name}/roots {path, scope: "agent"|"repo"}` / `DELETE` (scope as listed, e.g.
  `agent:<key>`) — serve a folder for the agent or every agent of its repo (mesh op `served_root`,
  trust class). A project's folders are its `roots` field, `[{node, path}]`, patched like the rest.
- `GET /api/agents/{name}/files` roots carry a label (`repo`, `worktree of the repo`, `worked in`,
  `added for …`) and, for added ones, `scope`.

## Starting where the work is (v0.55) — PROPOSALS-2026-11-B

- `POST /api/repos {path, node?, skip_permissions?, create?, git_init?}` — `create` makes a missing
  folder (parents too) on that node; `git_init` runs `git init` unless it is in a work tree already.
  A file at the path is refused. (Mesh op `node_repo_add` takes the same.)
- `POST /api/fs/mkdir {node?, dir, name}` — a new folder inside `dir` (one name, no separators);
  `{path}`. Mesh op `fs_mkdir` (trust class, like adding a repo).
- `POST /api/agents` and `POST /api/templates/{id}/spawn` take `prompt` (the starter prompt: the
  operator's first message once it is up, blanks filled), `project` (a board id: put on its desk
  first, so the joining briefing is waiting) and `effort`. Templates carry `node`, `prompt`,
  `effort`; a template whose `node` is another node is refused.
- Agents from peers carry `role` (their charter's first line).

## Templates, evacuate, preflight (v0.17) — PLUGINS.md §7b, SERVICING.md §13b, MIGRATION.md §4b

- `GET /api/templates`; `PUT /api/templates/{id}` body `{name, spec}`; `DELETE` tombstones. Roster
  field `templates_digest`; mesh op `templates`.
- `POST /api/templates/{id}/spawn` body `{node?, name?, repo?, charter?, model?, extra_args?,
  skip_permissions?, title?, acknowledge_trust?}` → `{name, bare, node, template, board}`; 428 through
  the trust gate. Mesh op `template_spawn {id, overrides}`. CLI `aspen session new --template`.
- `POST /api/mesh/{node}/evacuate {to}` → the node's servicing state (`evacuating` with `done`,
  `skipped`, `pending`). `DELETE /api/update` cancels. Mesh op `node_evacuate {to, by}`. CLI
  `aspen evacuate [node] --to <peer>`. `service_state` gains `evacuating`.
- `GET /api/agents/{name}/move/preflight?to=` → `{source_up, source, target, blockers, warnings,
  replica?}`. Mesh ops `session_preflight`, `node_preflight_target {spec}`.
- `/session/<name>?bring=1` opens the move dialog aimed at this node; `/?new=<template>` opens the
  new-session panel with a template.


## Meshes and the console peer (v0.18) — MESHES.md, RELAY.md §11

- `GET /api/mesh` gains `meshes: [{mesh, primary, policy, peers, relays, root_here}]`, `multi_mesh`,
  `consoles: [names]`; each peer carries `mesh`; `identity.advertised.hint` may be `"wsl-nat"`.
- `POST /api/repos/expose {path, meshes}`; repo rows carry `meshes` while multi-mesh; remote agents
  carry `mesh`.
- CLI: `aspen mesh join <bundle> [--policy full|observe]` (a cert for another mesh joins it as a
  second membership), `aspen mesh leave --mesh <name>`, `aspen mesh policy <mesh> full|observe`;
  `aspen mesh enroll` on a certified node prints the blob for a second mesh.
- Hello frames carry `certs` (extra meshes); rosters carry `meshes`; ops are classed observe /
  control / spawn / trust and refused per mesh policy (`forbidden: …`); fleet event `remote_control`.
- Mesh op `http {method, path, body, headers}` → `{status, content_type, body|body_b64}` for console
  peers; `sub` for `bare@node` is proxied to the home node. `/attach` in the console.


## Pair mode (v0.19) — BOARDS.md §8

- `Board.pairs: [[paneA, paneB], …]` (column `pairs`, synced with the board). Pairing declares a
  two-way link (`POST /api/links`) and sends each agent a `notice` on thread `pair:<board>:<a>:<b>`;
  the strip reads `GET /api/bus/log?thread=…` and posts with `POST /api/bus/send {thread}`.


## TLS (v0.41) — TLS.md

- Rosters carry `tls_ca {mesh, der, root_sig}` (verified against the mesh root before a member
  keeps it); `GET /api/mesh` `meshes[].tls_ca {fingerprint, not_after}` and
  `identity.advertised.https_urls`. Mesh op `tls_csr {csr, names}` → `{leaf, ca}` (answered by
  the root holder only; fleet event `tls_issue`).
- `aspen up --tls-listen`, `aspen config tls-listen | tls-names`, `aspen tls status | ca | renew |
  request | sign | install`; `daemon.json` gains `tls_listen`, `tls_requested`.
- Same port serves http and https (first-byte sniff) unless `--tls-listen`; https is on only
  when a listener is beyond loopback; the node token rule is unchanged.
