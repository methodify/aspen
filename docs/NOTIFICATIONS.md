# Notifications: notices, the bell, the outbound hook

**Status:** reference for what is built (2026-09-07, v0.15). Proposal:
PROPOSALS-2026-09-B.md §3. Code: `crates/aspen-node/src/notify.rs`
(raising, the hook), `store.rs` (`notices` table), the `notices` op in
`federation.rs`, `GET /api/notices` in `api.rs`, `ui/src/notices.tsx`
(provider, toasts, bell).

## 1. What a notice is

A moment the operator may want told about, raised by the node that
owns the session:

| kind | raised when | body |
|---|---|---|
| `turn_ended` | the session's turn ends | the reply's first 200 chars |
| `question` | an `AskUserQuestion` prompt opens | the first question |
| `permission` | any other permission prompt opens | the command or path |
| `activity_settled` | something that was running at the previous turn end is not running now (ACTIVITY.md ledger diff) | the activity's label |
| `exited` | the process died with a non-zero code or a signal, outside a daemon shutdown | the code |
| `inbox` | an agent sends to `@operator` on the bus | the message's first 200 chars |
| `usage_limit` | a usage limit stops agents (one notice for every agent the same limit stopped) | when it resets, and the agents |
| `watch` | the watchdog sees a busy agent quiet past the project's threshold, a tool call running long, repeated API retries, an exit mid-turn (PROPOSALS-2026-12-G §G3), or an agent that stopped again with an item in progress after it was asked to go on (BOARDS.md §15); it takes the place of `exited` for an exit mid-turn | the agents, the tool, or the exit code |
| `catalog` | an organization's controller refuses a pattern version that was published or withdrawn on this node, for a reason that trying again won't change (LIBRARIES.md) | the controller's reason, or the versions and what to do |
| `join_stopped` | a project couldn't join an organization (JOIN.md) | what to do next |
| `join_waits` | a join waits for an answer about the backup, or is done (JOIN.md) | the question, or how many joined |
| `disk` | a node can't save to its data folder, once until it can again (SERVICING.md §8b). It goes to your devices and other nodes, also when the node can't store it | what is wrong, and what to do |
| `backup` | a machine's backup fails, once until one works again (BACKUP.md) | why it failed |
| `goal` | a Claude agent's goal (`/goal`) is met or cleared, as its transcript says; the node reads goals on the watchdog's 30 s tick | the goal's text; when met, how long it took, the tokens, and the check's reason |
| `project_quiet` | the last member at work on an active project stops, a minute after (B-5). A member is at work during a turn, and while a command, subagent, or workflow of its own still runs; a monitor doesn't count. A project with one member tells only after a run of 10 minutes or more, so it does not fire after every turn | each member's state and the first line of its last reply |

Each is `Notice {id, ts, node, agent, kind, title, body, link}`; `link`
is the console route to act on it. Notices live in the `notices` table
for seven days. A notice is not a need: *Needs you* still lists what is
waiting on a decision; the bell lists what happened.

## 2. The console

`GET /api/notices?since=node=id,node=id` returns this node's notices
after its cursor and, by default, every up peer's after theirs (a
`notices` op each, list timeout), sorted by time, with the new cursors.
A node absent from `since` answers with its head and no rows, so a fresh
browser learns where "now" is instead of replaying a week. The console
polls every 3 s and keeps the cursors in `localStorage`.

What it does with them, all per browser (`aspen.notices.prefs`):
- **Toasts** bottom right, dismissible, click opens the link, aged out
  after twelve seconds.
- **Tab title** carries the unseen count until the bell is opened.
- **Browser notifications** while the tab is hidden, when turned on
  (asks the browser's permission; the toggle reads "blocked" if denied).
- **The bell** (status bar): unseen count, the recent list, and
  **settings**, which opens **Settings → Notices**: the switches per kind and
  per machine.

Elapsed times use the server clock (`Date` header on every response) so
a browser whose clock drifts from the node still shows honest ages.

## 3. The outbound hook

Node settings (`settings.json`; in the console, **Settings → Machines**). The
command can be set only from a console on that machine's own node:

```json
"notify": { "webhook": "https://…", "command": "curl -d @- ntfy.sh/me", "kinds": ["question","permission","exited"] }
```

The raising node fires both that are set, at most once per notice, with
a five-second timeout: the webhook receives the notice as JSON by POST;
the command runs under `sh -c` (`cmd /C` on Windows) with the JSON on
stdin. `kinds` defaults to question, permission and exited; `"*"` fires
everything. Failures are logged, never retried.

## 4. Verified (rig, 2026-09-07)

A session asked for a background task raised `turn_ended`, then
`turn_ended` and `activity_settled` when the task finished; the bell
counted and listed them from a peer node; a command hook on the node
appended each notice's JSON to a file.

## 5. Not built

Digest mode (one summary per quiet period); per-session mute; a
`needs` notice when a bus message goes unanswered; sound.

## 6. Web Push (v0.27, PROPOSALS-2026-09-D.md §4)

Notices as OS notifications with the console closed — a phone in a
pocket. The node holds a VAPID key pair (`push_vapid.json` in the data
dir, made on first use); a console that turns on **Send to this
device** in **Settings → Notices** asks the browser's permission, subscribes with the
node's public key, and registers the subscription on the node it talks
to (`POST /api/push/subscribe`, through the tunnel when attached). When
a notice of a subscribed kind is raised, `push.rs` encrypts it (RFC 8291
`aes128gcm`, in pure Rust: `p256` ECDH, `hkdf`, `aes-gcm`; the VAPID JWT
via `jwt-simple` — the `web-push` crate's backend needs OpenSSL, which
the Windows and glibc-2.28 cross builds do not have) and POSTs it to the
browser's push service with a VAPID JWT — Google, Mozilla or Apple,
plain HTTPS, no other party. The service worker (`ui/src/sw.ts`) shows
the notification, sets the dock badge, and a click focuses or opens the
console at the notice's link.

Defaults: off; when on, `question` and `permission` (the needs-you
kinds), the rest opt-in per device. One subscription per endpoint,
re-registered when the kinds change. A subscription the push service
reports gone (404/410) is forgotten; other failures are kept on the row
(`last_error`) and shown by `GET /api/push/subscriptions`. **test** sends
one now. **Across the mesh (v0.27.2).** A notice raised on any node reaches every
device subscribed anywhere: the raising node pushes to its own
subscribers and sends the notice (`{t: "notice"}`, sealed like every
frame) to every linked peer, and each peer pushes to the devices
subscribed on it that asked for that kind. So the operator subscribes
once, on the node they talk to, and gets the fleet — the notification
says which node. A node whose link to the raising node is down misses
that notice (there is no store-and-forward for pushes); the mailbox
relay carries bus mail, not notices. The subscribed-on node needs
outbound HTTPS to the push service.

**Getting the permission prompt.** The browser asks when you turn on
**Send to this device** in **Settings → Notices**, never on its own. Android
Chrome asks in the tab. On iPhone and iPad, Safari offers Web Push only
to an app added to the Home Screen (Share → Add to Home Screen, then open
it from there); in a plain tab the page says so instead of the switch.

Verified 2026-09-10 on the rig from the hosted console attached through a
relay: subscribe registered the browser's push service endpoint on the
node; the test push and a real `turn_ended` notice both arrived as
notifications shown by the worker, with the session's link as the click
target; `last_ok` moved on the row. Note when testing with `question`:
a session in bypass-permissions mode answers `AskUserQuestion` itself, so
no prompt reaches the node and no notice is raised — use a session that
asks.

**Several meshes (v0.29, PROPOSALS-2026-09-F.md §2.5).** A browser has
one push subscription, bound to the sender key it was made with; a
console that holds several meshes registers that one subscription on a
node in each. So the sender key is the console's own (WebCrypto P-256,
browser-wide), the subscription is made with its public half, and
`POST /api/push/subscribe` carries the pair as `vapid`; the node keeps
it on the row and signs with it, falling back to its own `push_vapid.json`
for rows without one. The payload carries `mesh`, the notification says
it, and the link's `mesh=` makes the console switch before opening. The switch is per mesh; the browser subscription goes only when the
last mesh turns it off. A node that still holds a row for a subscription
made with its own key (before v0.29) forgets it on the first *gone*
answer from the push service.

**Questions with a note (v0.34.2).** Picking options and typing a note
on a question card used to reach the agent as the note alone: the CLI's
result builder reports a free-text `response` *instead of* the picks
(CLAUDE_RUNTIME_REFERENCE.md §7.6). Both cards — Now's and the session
page's — now send the note as an annotation on the first answered
question when any option is picked, and as `response` only when nothing
is. Text and number questions (`kind`) get an input.
