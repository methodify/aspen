# Measurements

A node counts and times how Aspen itself behaves: how long its answers take, whether its links hold,
what the network carries, how updates end, and whether agents come back after a restart. The people
who work on Aspen use these figures to find what is slow or broken before someone complains.

This isn't the **Usage** page, which is about tokens and cost.

## What stays on the machine

- **Everything.** A node doesn't send its measurements anywhere.
- **No names, paths, or addresses.** A measurement can carry a label only from a fixed set, such as
  `direct` or `relay`, or a route's pattern: `GET /agents/{name}/transcript`, never the agent's name. A value
  outside the set is recorded as `other`. The text of an error or a message is never kept.
- **What the console sends goes to its node.** A console times its pages and calls, and counts a few
  things that a node can't see. Once a minute, and when you leave it, it sends them to the node it's
  linked to, through a relay if that is the link. The node checks each name against the same list, and
  keeps a route's pattern, never the path. The figures count toward the node's version of Aspen, even
  when the console has another.
- **Only what is on this page.** The list below is made from the list in the code, and a test fails
  when the two differ. The code can't record a name that isn't on the list.

## Turn it off

Measuring is on by default. To turn it off, run `aspen config measure off` on the machine. A running
node stops within a minute, and so do the consoles linked to it. After you turn it on again, a console
starts when you reload it. What it recorded before stays until you delete it.

## See them in the console

**Mesh → Health** shows the figures of your linked machines together. It compares this week with last
week, or the version each machine runs with the one it ran before, over the last 5 weeks. It starts no
notices.

**What changed** lists a time when the 95% figure moved to another range and the average moved by at
least a third, with at least 20 calls on both sides. It lists a count, such as dropped links, when it
happened at least twice as often, or half as often, for each day, and at least 5 times more or fewer
than the earlier rate gives. A count needs a day of figures on both sides.

**Slowest** has the console's pages, its calls with the time on the network, and the node's part of
each. **What is used** counts pages and features, and names the ones with no use recorded.

## Share a report

A report shows the figures as Markdown that a person can read. It numbers your machines and names
none. Nothing sends it: you read it, and attach it to an issue if you want to.

- **In the console,** go to **Mesh → Health** and click **Report or send feedback**. You can copy the
  report or save it, and open an issue on GitHub. **Send feedback** in the command palette, or under
  **More** on a phone, opens the same.
- **In a shell,** run `aspen report`. It writes a file in the current folder, for this machine only. To
  print it instead, add `--out -`. It works while the node is stopped, too.

Anyone can read an issue on GitHub, and a file attached to it.

## Where the figures are

In the node's data folder, `measurements/` holds one file for each week, such as `2026-W52.json`. A
week begins on Monday, in UTC. A node keeps a file for a year. It saves every 5 minutes and when it
stops, so after a crash up to 5 minutes are missing.

A file keeps the figures of each version of Aspen apart, so you can compare before and after an
update. For each measurement, and each value of its labels, it has:

- `n`: how many times it happened.
- `sum`: the total, in the measurement's unit.
- `ranges`: how many were in each range. The last number counts what is above the highest range.

When a measurement has two labels, their values are joined: `transcript|relay`.

To read the figures with the list, call `GET /api/measurements`, or `GET /api/mesh/measurements` for
every linked machine ([API.md](API.md)).

## What a node measures

<!-- Made from the list in crates/aspen-node/src/measure.rs. -->

### `api.time`

How long does this node take to answer the console? Which page is the slowest in real use?

- **Keeps:** how many, the total in milliseconds, and how many were in each range: up to 10 ms, 30 ms, 100 ms, 300 ms, 1 s, 3 s, 10 s, 30 s, and above.
- **By** `route`: a pattern such as `GET /agents/{name}/transcript`.

### `api.size`

How big are the answers? Which one grows with the size of a project or transcript?

- **Keeps:** how many, the total in bytes, and how many were in each range: up to 1 KB, 10 KB, 100 KB, 1 MB, 10 MB, 100 MB, and above.
- **By** `route`: a pattern such as `GET /agents/{name}/transcript`.

### `api.error`

Which calls end in an error?

- **Keeps:** how many times.
- **By** `route`: a pattern such as `GET /agents/{name}/transcript`.
- **By** `status`: `400`, `401`, `403`, `404`, `409`, `410`, `413`, `422`, `429`, `500`, `502`, `503`, `504`.

### `api.left`

Which calls did the caller give up on before the answer?

- **Keeps:** how many times.
- **By** `route`: a pattern such as `GET /agents/{name}/transcript`.

### `link.sent`

What does the network carry between nodes and to consoles, and how much of it goes through a relay? Counts what this node sends, after it's sealed.

- **Keeps:** how many, the total in bytes, and how many were in each range: up to 1 KB, 10 KB, 100 KB, 1 MB, 10 MB, 100 MB, and above.
- **By** `message`: an operation such as `transcript`, or a kind such as `roster`.
- **By** `via`: `direct`, `relay`.

### `link.up`

How often does a link to another node start?

- **Keeps:** how many times.
- **By** `via`: `direct`, `relay`.

### `link.down`

How often do links drop, and why? `restarted` means that the other node started again.

- **Keeps:** how many times.
- **By** `via`: `direct`, `relay`.
- **By** `why`: `closed`, `silent`, `restarted`, `removed`, `untrusted`.

### `link.apart`

After a link drops, how long until the two nodes are linked again?

- **Keeps:** how many, the total in seconds, and how many were in each range: up to 1 s, 5 s, 30 s, 1 min, 5 min, 15 min, 1 h, 6 h, 24 h, and above.

### `link.minutes`

What share of the time is each other node linked? Adds one a minute for each node in the mesh, so a computer that is asleep counts as `none`.

- **Keeps:** how many times.
- **By** `state`: `direct`, `relay`, `none`.

### `call.time`

How long do other nodes take to answer this one?

- **Keeps:** how many, the total in milliseconds, and how many were in each range: up to 10 ms, 30 ms, 100 ms, 300 ms, 1 s, 3 s, 10 s, 30 s, and above.
- **By** `message`: an operation such as `transcript`, or a kind such as `roster`.
- **By** `via`: `direct`, `relay`.

### `call.failed`

Which calls to other nodes fail, and how?

- **Keeps:** how many times.
- **By** `message`: an operation such as `transcript`, or a kind such as `roster`.
- **By** `why`: `timeout`, `dropped`, `not_linked`, `forbidden`, `older_version`, `error`.

### `tool.time`

Which of Aspen's tools do agents use, and how long does each take?

- **Keeps:** how many, the total in milliseconds, and how many were in each range: up to 10 ms, 30 ms, 100 ms, 300 ms, 1 s, 3 s, 10 s, 30 s, and above.
- **By** `tool`: such as `bus_send`.

### `tool.refused`

Which tool descriptions mislead an agent into a call that is refused?

- **Keeps:** how many times.
- **By** `tool`: such as `bus_send`.
- **By** `why`: `bad_argument`, `forbidden`, `not_found`, `wrong_state`, `unknown_tool`.

### `bus.delivered`

How long does a message wait before its agent gets it? A message that is still waiting isn't counted yet.

- **Keeps:** how many, the total in seconds, and how many were in each range: up to 1 s, 5 s, 30 s, 1 min, 5 min, 15 min, 1 h, 6 h, 24 h, and above.
- **By** `urgency`: `gating`, `normal`, `notice`, `ambient`.

### `update.ended`

Do updates work?

- **Keeps:** how many times.
- **By** `what`: `aspen`, `claude`, `codex`, `agy`.
- **By** `how`: `updated`, `already_newest`, `failed`, `timed_out`, `interrupted`, `rolled_back`.

### `update.waited`

How long does an update of Aspen wait for a quiet moment?

- **Keeps:** how many, the total in seconds, and how many were in each range: up to 1 s, 5 s, 30 s, 1 min, 5 min, 15 min, 1 h, 6 h, 24 h, and above.

### `node.start`

How often does the node start, and after what? `unclean` means that it didn't stop normally: a crash, a lost connection to its session, or a power cut.

- **Keeps:** how many times.
- **By** `after`: `first`, `stop`, `update`, `unclean`.

### `node.away`

How long was there no node? After an unclean stop, this can be up to 5 minutes too long.

- **Keeps:** how many, the total in seconds, and how many were in each range: up to 1 s, 5 s, 30 s, 1 min, 5 min, 15 min, 1 h, 6 h, 24 h, and above.
- **By** `after`: `first`, `stop`, `update`, `unclean`.

### `agents.back`

After the node starts, do its agents come back?

- **Keeps:** how many times.
- **By** `how`: `kept_running`, `started_again`, `ended_meanwhile`, `unreachable`, `failed`.

### `agents.running`

How many agents run at once on this node? Read every 10 minutes.

- **Keeps:** how many, the total in agents, and how many were in each range: up to 0, 1, 2, 5, 10, 20, 50, and above.

### `node.memory`

Does the node's own memory grow over days? Read every 10 minutes.

- **Keeps:** how many, the total in bytes, and how many were in each range: up to 50 MB, 100 MB, 200 MB, 400 MB, 800 MB, 1.6 GB, 5 GB, and above.

### `store.size`

How big is the node's database? Read every 10 minutes.

- **Keeps:** how many, the total in bytes, and how many were in each range: up to 50 MB, 100 MB, 200 MB, 400 MB, 800 MB, 1.6 GB, 5 GB, and above.

### `work.given`

How often does Aspen give an idle agent its next work item? `heading` means one whose parts are all done, for a check of the whole.

- **Keeps:** how many times.
- **By** `what`: `item`, `heading`.

### `work.stopped`

How often does an agent stop with an item in progress, and does asking it to go on help? The other two mean that it stopped again after it was asked: `lead_told` when the project's goal has a lead.

- **Keeps:** how many times.
- **By** `then`: `asked`, `operator_told`, `lead_told`.

### `goal.state`

Where does the time go while a project has a goal? Adds one a minute for each, on the machine of its lead. `waiting_for_you` uses no turns.

- **Keeps:** how many times.
- **By** `state`: `under_way`, `needs_lead`, `waiting_for_you`, `waiting`, `stage_end`, `said_met`, `paused`.

### `goal.ended`

Do projects reach their goals?

- **Keeps:** how many times.
- **By** `how`: `met`, `stopped`.

### `goal.ran`

How long did a goal run, from when it was set?

- **Keeps:** how many, the total in seconds, and how many were in each range: up to 1 s, 5 s, 30 s, 1 min, 5 min, 15 min, 1 h, 6 h, 24 h, and above.
- **By** `how`: `met`, `stopped`.

### `goal.wake`

What wakes the lead of a goal, and how often? One wake can have several reasons. `low` means that a member was about to run out of work.

- **Keeps:** how many times.
- **By** `reason`: `low`, `stage`, `stuck`, `nothing_left`, `answered`.

### `goal.wake_result`

Is waking the lead worth its cost? What had changed on the project when the lead's turn ended: an item finished, added, or changed, a decision, or nothing. Other members can have done it.

- **Keeps:** how many times.
- **By** `result`: `finished`, `added`, `decided`, `changed`, `nothing`.

### `goal.wake_tokens`

What does steering cost? What the lead's turns read after each wake, over all their requests.

- **Keeps:** how many, the total in tokens, and how many were in each range: up to 10 thousand, 50 thousand, 100 thousand, 300 thousand, 1 million, 3 million, 10 million, and above.
- **By** `kind`: `new`, `cached`.

### `goal.held`

What keeps Aspen from waking a lead who is needed? `limit` is the project's limit for a day.

- **Keeps:** how many times.
- **By** `by`: `busy`, `too_soon`, `limit`, `no_progress`, `lead_off`.

### `goal.ready_ahead`

How many items can a member go on with, without help? Read every 10 minutes for each member who takes work on a project with a goal. A lot of 0 means that the lead plans too late.

- **Keeps:** how many, the total in items, and how many were in each range: up to 0, 1, 2, 5, 10, 20, 50, and above.

### `goal.choice`

How often does a team decide something without its operator, and how hard is it to undo?

- **Keeps:** how many times.
- **By** `undo`: `easy`, `some_work`, `hard`.

### `goal.decided`

Do agents decide well? What the operator said when they looked at a choice, and how long it had been there.

- **Keeps:** how many, the total in seconds, and how many were in each range: up to 1 s, 5 s, 30 s, 1 min, 5 min, 15 min, 1 h, 6 h, 24 h, and above.
- **By** `answer`: `kept`, `changed`.

### `goal.waited_for_you`

How long does an item wait for something only the operator can do, and did other items wait on it?

- **Keeps:** how many, the total in seconds, and how many were in each range: up to 1 s, 5 s, 30 s, 1 min, 5 min, 15 min, 1 h, 6 h, 24 h, and above.
- **By** `held_up`: `nothing`, `work`.

### `page.open`

Which pages of the console do people open?

- **Keeps:** how many times.
- **By** `page`: `attach`, `changes`, `files`, `flow`, `history`, `mesh`, `mesh_health`, `mesh_machines`, `mesh_map`, `mesh_people`, `mesh_setup`, `now`, `org`, `plugins`, `preview`, `project`, `projects`, `search`, `session`, `settings`, `subagent`, `usage`, `view`, `workflow`.

### `page.time`

How long until a page of the console shows everything it asked for? `first` is the page that the console opened with, so it includes loading the console itself. A page that you leave or hide before then isn't counted. After 30 seconds it counts as above the highest range.

- **Keeps:** how many, the total in milliseconds, and how many were in each range: up to 10 ms, 30 ms, 100 ms, 300 ms, 1 s, 3 s, 10 s, 30 s, and above.
- **By** `page`: `attach`, `changes`, `files`, `flow`, `history`, `mesh`, `mesh_health`, `mesh_machines`, `mesh_map`, `mesh_people`, `mesh_setup`, `now`, `org`, `plugins`, `preview`, `project`, `projects`, `search`, `session`, `settings`, `subagent`, `usage`, `view`, `workflow`.
- **By** `load`: `first`, `later`.

### `console.time`

How long does the console wait for an answer, with the time on the network? Compare it with `api.time`, which is the node's part.

- **Keeps:** how many, the total in milliseconds, and how many were in each range: up to 10 ms, 30 ms, 100 ms, 300 ms, 1 s, 3 s, 10 s, 30 s, and above.
- **By** `route`: a pattern such as `GET /agents/{name}/transcript`.
- **By** `via`: `direct`, `relay`.

### `console.error`

Which actions in the console end in an error? `none` means that no answer came. Reading a page isn't an action.

- **Keeps:** how many times.
- **By** `route`: a pattern such as `GET /agents/{name}/transcript`.
- **By** `status`: `none`, `400`, `401`, `403`, `404`, `409`, `410`, `413`, `422`, `429`, `500`, `502`, `503`, `504`.

### `feature.used`

Which features do people and agents use? Counts what worked. A page is in `page.open` instead, and a goal counts when it ends.

- **Keeps:** how many times.
- **By** `feature`: `agent_message`, `agent_move`, `agent_start`, `bookmark`, `branch`, `channel`, `decision`, `goal`, `linked_folder`, `mention_file`, `mention_name`, `mention_work`, `pin`, `plugin`, `project_file`, `project_memory`, `project_post`, `push`, `repo_copy`, `search`, `skill`, `standard`, `template`, `upload`, `work_item`, `work_request`.
- **By** `by`: `person`, `agent`.
