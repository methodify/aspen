# Back up a node, and bring it back

A backup saves what only this machine has: the node's keys (on the root node, the mesh's root key),
its agents, their transcripts, and its projects. It's always encrypted, with a recovery key that you
keep. The design and the decisions are in the aspen project, `proposals/2026-12-T-mesh-backup.md`.

Code: `aspen-wire/src/recovery.rs` (the key), `aspen-node/src/backup_store.rs` (the sealed files),
`place.rs` (where they go), `backup.rs` (what a backup holds), `restore.rs`, `still_here.rs` (is the old machine online?), and
`aspen/src/backup.rs` (the commands).

## 1. Make a backup

```
aspen backup --to /mnt/disk/aspen
```

The first time, Aspen shows a **recovery key** and asks you to type two parts of it back. Keep it in
your password manager or on paper. The node keeps only the public half, which can add to a backup
and can't open one. If you lose the key, nobody can open the backups.

After the first time, run `aspen backup`. It saves only what's new. The node can be running.

| To | Run |
|---|---|
| List the backups | `aspen backup --list` |
| Use a new key from now on | `aspen backup --new-key` (earlier backups need the key they were made with) |
| Include a repository's uncommitted and unpushed work | `aspen backup --include-work <folder>` |
| Stop including it | `aspen backup --leave-out-work <folder>` |

Including work can bring in files with passwords, such as `.env`. Files that git ignores are never
included. Without this option, the command lists the repositories that have work only on this machine.

If the folder is on the same disk as Aspen, the command says so.

## 2. What it holds

- **The data folder**, except a list of names in `backup.rs` (`LEFT_OUT`): the API token, phones'
  sign-ups for notices, logs, the search index, downloads, and what's true only while the node runs.
  A name that isn't on the list is saved, so a file that a later version adds isn't forgotten.
- **The database**, copied as of one moment. The copy is made in `staging` beside `bus.db`, in
  `ASPEN_DB_DIR` if that is set: SQLite can't lock a file on some network shares, where a project home
  keeps its data folder (w-70a8). That disk needs room for a second copy while the backup runs.
- **Transcripts and memory** that Claude keeps for each repository the node knows, and Codex's
  sessions in them. agy keeps its conversations itself, so a backup has only Aspen's record of them.
- **Each repository's state**: its folder, origin, branch, commit, and how much work is only here.

It doesn't hold sign-ins to Claude, Codex, or agy, or the repositories themselves.

## 3. Bring a node back

On the new or wiped machine, install Aspen. Don't start it. Then run:

```
aspen restore /mnt/disk/aspen
```

It shows a plan and asks before it changes anything. To see only the plan, add `--dry-run`.

- **The old machine must be off for good.** Two nodes with one name and key take each other's place.
  Aspen asks the mesh, and stops if the old one is online. If nobody can say, it tells you so.
- **A transcript that's here already is never cut short.** One that the backup has more of gets its
  end back. One that reads otherwise stays as it is, and the command names it.
- **A data folder that's here already is set aside**, as `.aspen.before-restore`, not deleted.
- **If your user folder or system differs,** paths change with it, in the database and in
  transcripts. For a folder that moved elsewhere, add `--moved <old>=<new>`.
- Agents come back stopped. Sign in to the runtimes again, and clone the repositories that the plan
  lists. Work that you included is in `restored-work` in the data folder.

If a restore stops halfway, run it again. The data folder takes its place last, so a node has all of
it or none.

## 4. The files

Each node has its own folder, `<name>-<start of its key>`:

```
packs/<id>.pack       pieces of files, each sealed on its own
backups/<id>.backup   one backup: its files, and which pieces they're made of
```

Every file has a random key of its own, sealed for the recovery key. Files are cut into 4 MB pieces,
and a piece that's stored already isn't stored again. A backup's own file is written last, so one
that stopped leaves the earlier ones whole.

## 5. Is the old machine online?

`still_here.rs` asks with the node's own keys, from the backup:

- **Peers it can dial** answer whether they have a link to the node, or see it on a relay (`here` in
  the hello of a link).
- **Relays** drop the older of two connections with one name. If ours is dropped, the old machine
  came back for its place. The relays in Aspen up to v0.84 (in a node, and `aspen-relay`) took the
  older one off their list without closing it, so the check first tries the relay with two
  connections of its own. If the older one isn't dropped, the relay can't say.

## 6. Every machine, every night

In the console, open **Settings**, then **Backup**. You make the recovery key there, pick where
each machine's backups go, and see how the last backup went on every machine.

- **Every night** is on once a machine has a folder and a key. It runs at 03:00 in the machine's own
  time. A machine that was off makes its backup when it's on again. If one fails, the node tries
  again each hour and raises one notice (kind `backup`).
- **How many to keep** is 7 days and 4 weeks, unless you change it: the last backup of each of those
  days and weeks. Everything from the last 24 hours stays too, and a backup made for a reason of its
  own, such as the one before you go back, stays for 30 days.
- **`aspen backup --all`** asks every machine that's on, waits, and names the ones that are off or
  that failed.

`backups/<id>.json` beside each backup has only its size, its reason, and how much is missing, so a
node can list its backups without the recovery key. A pack is deleted once no backup needs it.

## 7. Bring one thing back

In **Settings**, **Backup**, select **Open a backup** and type the recovery key. The node keeps the
key in memory only, until you close the dialog or 30 minutes pass. You see a plan before anything
changes (`backup_open.rs`, `goback.rs`).

- **Fill in what's missing** brings back projects, work items, files, and memory that are gone,
  agents that were removed (stopped, with their conversations), conversations that the runtimes
  cleared, and templates and skills. What's here stays as it is.
- **Go back** makes a project read as it did then: its Brief, settings, work items, files, decisions,
  memory, pins, team, and a library's drafts and notes. What was made since goes away. Conversations,
  repositories, and a library's published versions don't change. The node makes a backup first, and
  **Undo** goes back to that one. If that backup fails, nothing changes.
- **As a copy** brings a project back with a new id beside the one that's there. That's the only way
  for a project that belongs to another mesh now.

Each old record is written as a new version, so machines that were off take it when they return. If a
project changed after you saw its plan, the node refuses and shows the plan again. An item that
someone was working on comes back open. After going back, the team gets a message that tells them to
read the Brief again.

## 8. A lost or stolen machine

`aspen restore --new-keys` brings the machine back under its name with new keys. Then, where the
root key is, `aspen mesh certify --replace <blob>` certifies it and stops trusting the old keys. A
machine with new keys starts a new backup folder. Its earlier one is still offered in **Open a
backup**, when both are in the same place.

If the backup holds the mesh's root key, the thief may have that too. The command then tells you to
make a new mesh.

## 9. An organization

- **A person's backup leaves an organization's projects out**, and names them. A mesh counts as an
  organization's when it has a controller, or keys that sign for its root, unless the machine holds
  the root key itself.
- **The project home backs them up.** An administrator sets that up from their console: the folder,
  the organization's own recovery key, and how many to keep. The key is made in the console and is
  never on the home. More than one administrator needs a copy.
- **An administrator can go back there.** The home passes the older state on to every member.
- `POST /api/mesh/backup` on the home backs up only the home.

## 10. Calls

For a caller such as a controller. Each takes `?node=`, and API.md has the rest.

| Call | Answers |
|---|---|
| `POST /api/backup/run` | `{run}`. It's done when `last.run` in `GET /api/backup` is the same |
| `GET /api/backup` | `last` has `id`, `error`, `missing`, and `theirs`; `history` has every backup |
| `POST /api/backup/open` `{id, key, part?}` | a plan, with a `session` for the calls below |
| `POST /api/backup/plan` `{session}` | the plan again, as of now |
| `POST /api/backup/restore` `{session, back?, projects: [{id, mark?, copy?}], agents?, conversations?, shared?}` | `{run}`. It's done when `restored.run` is the same and `restoring` is null |
| `POST /api/backup/close` | closes it, and the node forgets the key |

The node's owner may make these calls. So may an administrator's console, on a project home
(`Rule::Updates`).

## 11. Places that aren't a folder

`place.rs` gives a folder, another machine, and cloud storage the same few operations, so everything
above works in each. In Settings, **Where they go** takes any of them.

| Place | Address | Keys |
|---|---|---|
| Another of your machines | `node:<name>` | none: the link's certificates |
| Amazon S3, or a store like it | `s3://<bucket>/<folder>` | access key ID and secret; a region, and an address if it isn't Amazon's |
| Azure Blob Storage | `azure://<account>/<container>/<folder>` | the account key, or a SAS token with read, write, delete, and list |

- **When you save a place, the node tries it**: it writes, reads, and deletes a small file. A wrong
  key is reported then, not at night.
- **The storage's keys stay on the machine**, in `backup.json`, which only its user can read. The
  console never gets the secret back. The file is in the backup too, sealed like the rest.
- **A machine that keeps another's backups** puts them beside its own (op `node_backup_keep`). Each
  machine reaches only the folder named for its own certificate, and the keeping machine can't open
  them. It must have a folder of its own, and be on at the time.
- **For the commands**, the keys come from the environment: `AWS_ACCESS_KEY_ID`,
  `AWS_SECRET_ACCESS_KEY`, `AWS_REGION`, and `AWS_ENDPOINT_URL`, or `AZURE_STORAGE_KEY`,
  `AZURE_STORAGE_SAS_TOKEN`, and `AZURE_STORAGE_ENDPOINT`. For example,
  `aspen restore s3://my-bucket/aspen --node laptop`. To restore a machine whose backups are on
  another one, give `aspen restore` a copy of its folder from there.

A cloud identity, such as an Azure managed identity, isn't supported yet.
