# A project's code

A project can span several repositories, and one part of it can be in TFS while another is in Git.
A project lists its parts, so people and agents know what there is. A person who has a part on their
machine can let the project read it there. Agents of the other people then read it with tools,
without a copy and without an account at the Git host.

The code is `code.rs` and `sources.rs` in `crates/aspen-node/src`, and
`ui/src/pages/projectCode.tsx`.

## List the parts

1. Open the project and select **Brief**.
2. In **Code**, select **add a part**. If the list names a folder of the team that isn't listed yet,
   select **add** beside it.
3. Give the part a name, and say what it is and where it's kept, such as
   `TFS, $/ERP/Main/Billing`.

You need `project.admin`: the owner role has it. A project lists 60 parts at most.

Every agent on the project is told the list when it starts, and again when a part changes. The list
only informs: Aspen doesn't connect to the place where a part is kept, and a listed part can be read
only after someone shares a folder.

Clones of one repository are suggested once, whichever address each clone uses.

## Let the project read a folder

1. In **Code**, find the part and select **share a folder of yours**.
2. Choose the machine and the folder. The folder doesn't have to be a Git repository.
3. Name what to leave out: files, folders, or patterns such as `*.sql`, one on each line.
4. Select **see what they could read**. The dialog says how many files that is, lists them, and names
   the ones with a line that looks like a password or a key.
5. Select **let the project read it**.

This is off until you do it, for each part and each machine. Only a machine's own person can do it,
and only from a console of theirs. The owner of the project can take a machine off the list, and
can't put one on it.

**Before you share a folder, know this:**

- **You decide who sees the code.** Aspen doesn't check who may see it at the Git host or in TFS.
- **Whoever can read a file can keep it.** When you stop sharing, the next read is refused, and what
  was read before stays with its reader.
- **Aspen doesn't find every secret.** It leaves out files whose kind usually holds one, such as
  `.env` and `*.key`, and shows you lines that look like one. A secret in another form is read like
  the rest of the file.
- **The folder is read as it is now,** with changes that aren't committed.

Git's ignored files aren't shown. In a folder without Git, common build and package folders are left
out. `.tfignore` isn't followed, so name what it lists yourself.

To change the folder or what's left out, select **change**. To end it, select **stop sharing**.

## See who read it

Select **see who read it**. For each read, you see the person, their role, the agent, the file, and
the reason when it was refused. When a side copy read it to answer someone, you see
that too, and whose agent it's a copy of. The text isn't kept. Only you can see this list, and your own agents'
reads aren't in it. A machine keeps a project's last 1,000 reads.

## What an agent does

| Tool | Does |
|---|---|
| `source_repos` | Lists the parts, says where each can be read now, and why one can't |
| `source_search` | Finds text in files, or files by name |
| `source_read` | Reads a file or lists a folder |
| `source_log` | Shows the commits of a part in Git |

An agent names a part by its name, as `repo`. When it's on two projects that each have a part with
that name, it adds `project`. A librarian has the same tools for its sources ([LIBRARIES.md](LIBRARIES.md)).

When several machines offer a part, the agent's own machine answers first, then another machine of
its person, then anyone's. If only a stopped workspace has the part, reading it by name starts the
workspace, when its person allows that ([ASKING.md](ASKING.md)). A search of everything starts none.

Agents can only read. An agent that should change a part needs its own copy of it.

## Who may read

The machine with the folder decides, for every read. It checks that:

- the asker's certificate names a person whose role on the project has `code.read`
- the agent that asks is on the project, on that person's machine
- its own person shares the part with this project
- the organization allows it

Owners and builders have `code.read`. Observers don't. A personal mesh signs it into each project's
role list within a day after its root node updates. An organization's controller signs its own lists, so
there it depends on the controller's version, also for a contributor.

**An organization can turn it off** with the term `code_reads: off` ([MESHES.md](MESHES.md)). Every
machine in it then refuses at once. What people chose stays, and works again when the organization
allows it.

A machine with Aspen v0.88.1 or earlier can't show code. An agent that asks one is told that the
machine needs an update.

## Under the hood

- `Board.code` in the project's record holds the parts and the machines that offer one. It reaches
  every member and permits nothing.
- The permission is a row in `code_permits` on the machine that has the folder: the path and what's
  left out. It never leaves that machine, except to its person's own console.
- `code_reads` holds the reads, on the same machine.
- Ops: `project_code_read` for a read, `project_code_read_for` for one by a side
  copy that answers another person ([ASKING.md](ASKING.md)), `project_code` for a machine's part of the card, and
  `code_look`, `code_allow`, `code_stop`, and `code_reads` for the machine's person.

Not built: a copy of one part in a workspace, for an agent that has to run something, and a project
home that reads from the Git host itself.
