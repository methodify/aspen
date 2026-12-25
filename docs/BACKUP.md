# Back up a node, and bring it back

A backup saves what only this machine has: the node's keys (on the root node, the mesh's root key),
its agents, their transcripts, and its projects. It's always encrypted, with a recovery key that you
keep. The design and the decisions are in the aspen project, `proposals/2026-12-T-mesh-backup.md`.

Code: `aspen-wire/src/recovery.rs` (the key), `aspen-node/src/backup_store.rs` (the sealed files),
`backup.rs` (what a backup holds), `restore.rs`, `still_here.rs` (is the old machine online?), and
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
- **The database**, copied as of one moment.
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

## 6. Not built yet

One command for every node, the Backup section in Settings, new keys for a stolen machine, nightly
backups and how many to keep, filling in what's missing, and going back. Not run on Windows yet.
