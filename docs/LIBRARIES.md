# Libraries

A library holds standards: the patterns that your projects start from.
[STANDARDS.md](STANDARDS.md) says what a standard is. This page says how a node
keeps libraries and the record of who uses what. The code is
`crates/aspen-node/src/library.rs`, `standards.rs` for what agents get, `sources.rs`
for how a library's agents read the projects they harvest, and `librarian.rs` for the
tools they write with.

In the console, libraries are under **Library** in the main menu.

## The page

**Library** lists yours, each with the questions that wait for you and the drafts to review.
The menu's badge counts the questions. When you open a library, you see the conversation with
its librarian beside its patterns, or one of the two. On a phone it's one at a time.

- **Needs your call:** the librarian's questions. Pick an answer, write your own, or select
  **Discuss** to take the question to the conversation.
- **A pattern:** its text and its files. When the library already published it, the first thing
  you see is what the draft changes. For a file copied from a project, you see what changed
  from the original, and the whole file when you ask for it.
- **Write it up** and **Not this** answer something that the librarian found. **Accept** says
  that a draft can be published. **Ask for a change** starts a message about it.
- **The order of the list:** the librarian can give one, because some patterns build on others.
  Then you can sort by **Librarian's order** or by **Name**, which puts what waits for you first.
  Your browser remembers the choice. A pattern without a place comes last.
- **Publish** takes everything you accepted, with one note. Before you confirm, it names the
  projects that get a work item.
- **Learns from** lists the projects that the library reads, with their repositories and
  machines. **Used by** lists the projects that use its patterns, and what each one said about
  the newest version.
- **Seen in your projects:** faults that the librarian noticed. You send one to its project as
  a work request, or dismiss it.
- **Harvest** and **New library** are dialogs. The first harvest asks where the librarian runs.

Libraries aren't in the list of projects. To see who is on one, change its settings, or delete
it, open the page's **⋯** menu, and then select **People and settings**.

## A library is a project

Its settings say `kind: "library"`. So it syncs to the nodes of its members, it
has roles, and it stays in its mesh, as any project does.

An organization makes its libraries at its controller, as it makes its projects. The controller
says in the role list that the project is a library.

| Record | Is on | Holds |
|---|---|---|
| Draft | the library | A standard being written: its state, and its files if it has some |
| Version | the library | A published standard. It never changes. It can be withdrawn, and someone can say that they built a project from it |
| Use | the project that uses it | Which version, its hash, and what the project decided about a later one |
| Source | the library | A project that the library harvests, with a note, and when an agent of the library last read it |
| Note | the library | A question for you, with your answer; a decision you made; or a fault that the librarian saw in a source |
| Order | the library | The librarian's order of the standards, written or not. The latest one counts |
| Origin | the library | Where the files of a published version came from: repository, commit, and path |

A draft's state is `found` (seen in a project, not written yet), `wanted` (you asked
for it), `draft`, `accepted`, or `skipped` (not wanted, so it isn't suggested again).

**A project has its own copy** of every file of the standards it uses, because
its members may not hold the library. A file is checked against its hash each
time it's read.

## Who may

| To | You need, on the library or the project |
|---|---|
| Make a draft, and change your own | `memory.write`, which builders have |
| Change someone else's draft, accept, publish, withdraw | `project.admin` |
| Write a note, answer a question, give an order | `project.admin` |
| Add a source, or remove one | `project.admin` on the library, and `project.read` on the project you add |
| Start using a standard, take a new version, stop using one | `project.admin` on the project, because it brings new files to every member |
| Answer `later` or `differs` about a new version | `work.write` on the project |

A node checks this for its own callers, and again for each record that arrives
from a peer.

**A draft isn't sent to every member.** It goes to the nodes of people who may
publish in the library, of its author, and to a project home, because it holds
real files that nobody has looked at yet. A source goes to the same people, because it
names a project that not every reader of the library may know. Notes and origins go only to
those who may publish and to a project home. So a published standard doesn't say which
repository a file came from, and the people who look after the library can still see it.

## What an agent gets

An agent's start instructions name the standards its project uses, in one line, and
nothing more. When it needs one, it has three tools:

| Tool | Does |
|---|---|
| `standards_list` | The standards the project uses, with the version, when each one helps, and whether a later one is out |
| `standards_get` | One standard's text. Its files are written to `.aspen/standards/<name>-v<version>/` in the agent's repo, as published, and a file that starts with `#!` is executable. With `changes`, it gives the difference between the project's version and the newest instead |
| `standards_review` | The answer about a new version |

**The files stay out of your source.** Git leaves `.aspen/` out. Aspen's tools don't
ask for permission, so they never write to the rest of the repo: the agent copies
what it needs with its own tools, under the permissions you gave it.

When a project starts using a standard, stops, or takes a new version, its members
get a notice. A stopped member gets it at its next start.

## Reading the projects it harvests

You add projects to a library as its sources. An agent on the library can then read them,
without being a member and without a way to write there.

**The project:** `project_get`, `project_files`, `project_read`, `project_recall`,
`project_search`, `work_list`, and `work_get` take a source's name. The search covers the
transcripts of the project's agents on your machines. The agent's person needs
`project.read` on the source.

**Its repositories,** on every machine of yours:

| Tool | Does |
|---|---|
| `source_repos` | Each repository, with its machine, branch, commit, address, and top folder |
| `source_search` | Finds text in files, or files by name, in one repository or in all of them |
| `source_read` | Reads a file or lists a folder |
| `source_log` | The commits, with their messages, of a repository or one path in it |

Aspen finds a project's repositories through its agents: each one where a member works.

- **Every answer names the commit,** and `source_read` says when a file has changes that
  aren't committed, so a standard can say where each of its files came from.
- **Left out:** what Git ignores, and files that usually hold secrets, such as `.env` and
  `*.key`. The list is the one that side copies have ([CONSULT.md](CONSULT.md)). It goes by
  name: a secret in an ordinary source file is read like the rest of the file.
- **A repository that can't be read is named, with the reason:** its machine is off, runs an
  older version of Aspen, or belongs to another person. The right to read a project says
  nothing about the code on someone else's disk. To read that repository, clone it on a
  machine of yours, and add an agent there to the project. An agent on the project itself can
  read a part that the other person shares with it ([CODE.md](CODE.md)).
- **A library reads projects of its own mesh only,** so what one mesh holds never gets into
  the other.

When you remove a source, the library's agents can't read the project from then on. What
they took from it stays.

## The librarian, and a harvest

A harvest names the projects to learn from, with a note on each if you like, and what to
look for. Aspen adds them to the library's sources and tells the librarian. The first harvest
starts it:

- **One for each library, and it lasts.** Every harvest goes on in the same conversation, also
  after the librarian was stopped. In an organization's library, each steward has their own, on
  a node of theirs.
- **It works in a folder that Aspen makes,** `libraries/<name>` in the node's data folder. It
  changes files there without asking. A command asks you first, unless you select **Bypass
  permissions** when you start it, or choose that mode later in its setup menu. The choice stays
  when it starts again.
- **How it works comes from `library_guide`,** a tool, so a librarian that was started long ago
  still follows the newest guide. The text is `crates/aspen-node/src/librarian.md`.
- **Side copies are your choice** for each harvest, because they use your plan. When you allow
  them, Aspen turns on **consult** for the librarian. It stays on until you turn it off in its
  setup menu. For a harvest without them, the librarian is told not to ask.
- **The agents that built it read the drafts.** When side copies are allowed, the guide asks the
  librarian to have an agent of each source project read its drafts before you review them.
- **You pick the agents,** in the harvest dialog, or later in the page's **⋯** menu, under **Ask
  the projects**, also for patterns you accepted. A team often has one agent that did the
  work, so nothing is ticked for a team until you choose. The library keeps your choice on the
  source. The librarian is told to ask only those, and to ask you when you picked none. Aspen
  doesn't block a question to another agent. The dialog shows how much context each running
  agent holds, which is most of what a question costs. What to ask, and what to change, is up
  to the librarian.

## The librarian's tools

An agent on a library keeps its work in records, so a compacted conversation loses
nothing.

| Tool | Does |
|---|---|
| `library_guide` | How to harvest, what belongs in a standard, and how one is written |
| `library_list` | Everything the library holds, by state, with the open questions and what you decided. With a name: one standard, its files, and every decision about it |
| `library_open` | Puts a draft, or a published standard, in a folder under `.aspen/library/` in the agent's repo |
| `library_copy` | Copies a file from a source's repository into that folder, puts the placeholders in, and keeps where it came from |
| `library_save` | Makes the draft of what's in the folder, and says what keeps it from being published |
| `library_note` | Keeps a question, a decision, or a fault |
| `library_order` | Puts the standards in the order to write and read them in |
| `library_placeholder` | Shows and changes the library's map of placeholders |

- **Only a person accepts, publishes, and withdraws.** No tool does. When the agent changes
  an accepted draft, the draft waits for you again.
- **A decision names the standards it touches.** Each of them, also a published one, is
  marked for another look until the agent saves a new draft of it or says that it needs no
  change. Until then the console shows **librarian to check** on it, with what you decided. You
  have nothing to do: if the text of an accepted draft changes, it waits for you again.
- **What you do in the list, the agent hears:** an answer, a decision, and a standard you ask
  for reach it as a message, and wake it when it's idle. The rest goes with the next message it
  gets, and starts no turn: a draft you accept, publish, delete, or don't want, and an acceptance
  you take back. Until then, the conversation shows what waits, above the message box.
- **When a draft was changed in two places,** the agent's save is refused, and it opens the
  draft again.
- **The change from the source:** for a copied file, Aspen reads the original again, at the
  commit it was copied from, and shows the difference. The library keeps no copy of the
  original, because that can hold names and addresses that no standard may. When its machine
  is off, or the file wasn't committed, Aspen says so.

## Placeholders

A standard's files are real ones, with a placeholder in place of each name, address, and id that
belongs to one project. Each library has one map from such a value to its placeholder. The librarian
fills it as it reads.

- **On the way in,** `library_copy` puts the placeholders into the file. When one value is part of a
  longer one, the longer one is replaced.
- **On each save,** Aspen looks for every value again, in any case, in the files and in their names.
  A draft that still has one isn't saved. The answer names the file, the line, and the placeholder,
  and not the value. The part **Seen in** is left out, because it names projects on purpose.
- **When a value is added later,** the answer names the drafts and the published standards that have
  it already. Publishing on the librarian's node looks again too.
- **The map stays on the librarian's node,** in `placeholders/<library>.json` in its data folder,
  which only your user can read. No API returns it, and it doesn't sync, so publishing from another
  node doesn't check it. In an organization's library, each steward's librarian has its own.

The map knows the values that the librarian gave it, and no others. A new name in a new file still
gets in, so the review matters. A value has four characters or more.

## Starting a project

In the **New project** dialog, under **Start from**, pick patterns from your libraries. **Start a
project** in a library's **⋯** menu opens the dialog with that library. The project uses the
newest version of each pattern. When a pattern goes with others that you didn't pick, the dialog says
so and offers to add them. The first agent's starter prompt asks it to read the patterns, and to ask
you what they leave to the project before it builds.

You see the libraries of the project's mesh.

**For a project that exists already,** also one that an organization made, open its **Brief** and,
under **Patterns**, select **add a pattern**. An owner of the project can add and remove patterns,
and its agents hear of each change. The card shows the version the project uses, a newer one to
decide about, and the reason when an organization's catalog keeps the pattern from agents.

## A test build

Nobody has compiled a pattern that was only copied. On a published pattern, **Build a test project**
opens the **New project** dialog with the pattern chosen, and with a starter prompt: build the
smallest project that shows it works, and note what was missing, wrong, or unclear. The agent works
under the permissions you give it, in a folder of its own. At the end it sends its report to your
librarian, which fixes the pattern in a new draft.

When you're satisfied, select **It was built** on the version. The pattern then says so in place of
"no project built from it yet".

## A new version

When the library has a later version than the project uses, the project gets one work
item for it. The item says which standard, what the publisher wrote about each version
since the project's own, and which files changed. It gives no advice on what to do.
On the item, **show the changes** shows every line. If the project has work items off,
the agent's start line says that a version is out.

The item closes with an answer, and not in any other way. The answer is one word, with
a note if you like:

- `taken`: the project now has the new version.
- `later`: it stays on its version. With a date, the question comes back then.
- `differs`: it goes another way.

An agent can answer `later` or `differs`. When it answers `taken`, it asks: the item
goes to a person who administers the project, with the agent's note, and the project
stays on its version until they take the new one.

If a later version comes before the answer, its item replaces the first one. If a
version is withdrawn, its item closes, and the question about the one before it opens
again.

**Every node that holds both the project and the library makes the item,** with the same
id, so the project gets one. A project whose members can't read the library isn't told,
because none of their nodes knows of the version. In an organization, its project home tells
them.

**An organization's project home makes the item too,** so it's there while every member's machine
is off. The home speaks for no one, so it only asks: it makes the item for a version that the
library's catalog lists, and the members' nodes close it, put it off, or open it again. They take
nothing else that the home wrote itself, and they check the version against their own copy of the
catalog. When nobody on the project can read the library, you can answer `later` or `differs`.
`taken` needs someone who can read it.

The names of the changed files and the publisher's notes are in the item, so everyone on
the project can read them. The changed lines are only for those who can read the library.

Whoever can read the library sees the projects they can also read, with the
version and the word. The note stays in the project.

## An organization's catalog

An organization's controller signs a catalog of each library: the name, version, and hash of
everything its stewards published. The controller never sees a text.

**While a node holds a library's catalog,** it gives an agent only what the catalog lists. For
anything else, `standards_get` answers with the reason, a project can't start using it, and a new
version makes no work item until it's listed. A library without a catalog, as every personal one,
isn't checked.

| The catalog | An agent gets | What to do |
|---|---|---|
| Lists the version | The text and files | If you withdrew it, select **Ask to withdraw it** on the pattern's page |
| Doesn't list it | The reason | On the pattern's page, select **Ask to list it** |
| Lists another hash | The reason | Publish yours as a new version |
| Lists it as withdrawn | The reason, also on a project that uses it | Take another version |

- **Who asks:** after you publish or withdraw on your own node, the node asks the controller, and
  asks again while the controller can't be reached. It doesn't ask for someone else. While a library has no catalog, the request carries every version
  that isn't withdrawn. If the controller refuses, for example because you aren't a steward or the
  library is archived, you get a notice with its reason, and the node doesn't ask again.
- **On a machine of the organization's,** which belongs to nobody, your console asks: open it from
  the organization's controller, and publish there. It sends the request with your sign-in, once,
  so if the controller can't be reached, select **Ask to list it** or **Ask to withdraw it** on
  the pattern's page. On someone else's machine nobody asks, because that machine could name a
  text that isn't yours.
- **Two people who publish one version number apart:** the one the catalog lists stands, and the
  other becomes a draft again. Without a catalog, the earlier one stands.
- **Withdrawing** stops agents from reading the version in every project of the organization. Files
  that an agent already copied stay where they are.
- **How it arrives:** from the relay, with a renewal, and in the answer to a machine's report. The
  highest serial counts, and it doesn't expire.
- **Everyone in the organization gets every catalog,** because a project that uses a pattern has to
  hear that it was withdrawn. So every machine learns each library's id and the names and version
  numbers of its patterns. Don't name a pattern after something private.

The document is `aspen_wire::catalog::Catalog`, signed with the context `aspen-catalog-v1\0` by an
issuer key whose statement lists the use `catalog`.

## Collections of an organization

An administrator can mark a library as a **collection of the organization**. Then everyone in the
organization reads the patterns it published. A library without the mark is read by the people on
it, and by nobody else.

**What everyone reads** is the versions that the catalog lists and hasn't withdrawn, with their
files. Drafts, notes, sources, the projects that use a pattern, the library's work, and its files
stay with the people on it. So do the name of whoever published a version, and where a file was
copied from.

- **In the console,** collections are on the **Library** page beside your own libraries. You can
  read a pattern there, start a project from it, or add it to a project from the project's Brief.
- **An agent** hears from `standards_list` which patterns the collections offer that its project
  doesn't use, and reads one with `standards_get`. The answer says that the project doesn't use it,
  and names its other files without writing them. Adding it to the project stays with a person.
- **A project that uses one** has its own copy, which every member's machine syncs with the
  project. When a newer version is listed, the project can compare and take it, also on a machine
  that doesn't hold the library.
- **To make or stop a collection,** an administrator opens the organization's page, selects
  **Projects**, and opens the library. It takes a sign-in from the last 15 minutes. Every machine
  in the organization then learns the library's name.
- **When a library stops being a collection,** only the people on it read its patterns from then
  on. Projects that use one keep their copy.

The mark is two fields of the catalog, `everyone` and `name`. An earlier node ignores them, and
shows its person nothing more than before.

**How a text arrives:** a machine that doesn't hold the library asks a machine of the
organization's that does, with the operations `collections` and `collection_read`. That machine
answers a person of the organization, by the certificate, and only for what its own catalog lists.
The machine that asked checks each file and the version's hash against the catalog it holds, and
refuses anything else. While no machine of the organization's can be reached, the console says so,
and a project's own copies keep working.

## Patterns an organization requires

Only a collection's patterns can be required, because everyone has to be able to read them.

An organization's controller can require a pattern of every project, or of the projects a workgroup
is on. It signs one list for the organization, and each node gets it the way it gets the catalogs.
**Nothing enforces it.** A project that goes another way keeps working.

**In the project's Brief,** a required pattern shows under **Patterns** until the project uses it.
Whoever has `project.admin` there can select **use it**, or **say why not**. The reason stays in the
project.

**On the Library page,** you see how the projects stand: how many use the pattern, how many said why
not, and how many haven't answered. A project whose version was withdrawn counts as not answered.

| Who | Sees |
|---|---|
| Whoever may publish in the library | The numbers, and the names of the projects they may read |
| An administrator's console, on a machine of the organization's | The numbers and every name |
| Anyone else | Nothing here. In a project they're on, its own Brief |

The numbers are about the projects that the node holds. A project home holds every project, so read
them there. A node also says how many of the listed projects it doesn't hold.

Every machine of the organization gets the list: which patterns are required, and the ids of the
projects, without their names. The document is `aspen_wire::required::Required`, signed with the
context `aspen-required-v1\0` by an issuer key whose statement lists the use `catalog`.

## Syncing

The records are in `project_standards`, a part of a project beside its record,
its work, and its files (MESHES.md). The files travel as the project's blobs, and
every holder fetches them, also with no agent there.

- **Drafts, uses, and sources:** the later change wins. When a source was last read is
  merged on its own, so a late record of it doesn't bring back a source that was removed.
- **Notes:** an answer given on one node, and a change made on another, both count.
- **Versions:** the text stays as it was published. The first withdrawal stands.
- **Two versions with the same number,** published on two nodes that weren't
  linked: the earlier stands on every node. The other becomes a draft again on
  the node it was made on.
- **A node from before libraries** syncs the library's name and settings, and
  neither harms nor shows its standards. It doesn't pass them on, so two nodes
  that meet only through it don't get each other's.

## The API

| Method and path | Does |
|---|---|
| `GET /api/libraries` | The libraries you can read, with counts |
| `POST /api/libraries` `{ name, about?, mesh? }` | Makes one |
| `GET /api/collections` | `{ collections: [{ id, org, org_name, name, patterns, away? }] }`: each pattern by its newest version. `away` says why patterns are missing |
| `GET /api/collections/{id}/pattern?name=&version=` | One pattern of a collection, with its text |
| `GET /api/boards/{id}/standards` | A library's standards, drafts, uses, sources with their repositories, notes, and the address of your librarian, or the standards a project uses |
| `GET /api/boards/{id}/standards/one` | One, with its text: `?name=&version=`, `?draft=`, or on a project `?library=&name=` |
| `GET /api/boards/{id}/standards/file` | One of its files: the same, with `&path=` |
| `POST /api/boards/{id}/standards/import` `{ path }` | Reads folders on the node into drafts: a standard, or a folder of them |
| `POST /api/boards/{id}/standards/drafts` | Makes a draft: `{ files: { path: base64 }, state?, name?, from? }` |
| `POST`, `DELETE /api/boards/{id}/standards/drafts/{draft}` | Changes or deletes one |
| `POST /api/boards/{id}/standards/drafts/{draft}/publish` `{ note }` | Publishes it as the next version |
| `POST /api/boards/{id}/standards/mark` `{ name, version, what, note }` | `what` is `withdrawn` or `built` |
| `GET /api/required` | `{ node, required }`: the patterns an organization requires, with `count` (`uses`, `not`, `open`), `away`, and the `projects` you may see the names of |
| `POST /api/boards/{id}/standards/answer` `{ library, name, note }` | Says why the project doesn't use a required pattern. `DELETE` takes it back |
| `POST /api/boards/{id}/standards/catalog` | Asks for what the catalog doesn't say yet: versions to list, and withdrawn ones it still lists. Its answer, and those of `publish` and `mark`, have a `catalog` field in an organization with a controller: `{ asks, org, requests? }`, where `asks` is `node`, `console`, or `nobody`. With `console`, `requests` holds the bodies for the controller's `POST /catalog/console` |
| `POST`, `DELETE /api/boards/{project}/standards/use` `{ library, name, version? }` | Starts or stops using one |
| `GET /api/boards/{project}/standards/changes?library=&name=` | The difference between the project's version and the newest |
| `GET /api/boards/{id}/standards/changes?draft=` | What a draft changes in the library's newest version |
| `POST /api/boards/{project}/standards/review` `{ library, name, word, note?, until? }` | Answers about the newest version |
| `POST`, `DELETE /api/boards/{id}/standards/sources` `{ project, note? }` | Adds a source, changes its note, or removes it |
| `POST /api/boards/{id}/standards/harvest` `{ projects: [{ project, note?, ask? }], look_for?, consult?, start?: { node?, harness?, model?, effort? } }` | Harvests projects. `start` counts only when the library has no librarian yet |
| `POST /api/boards/{id}/standards/ask` `{ ask: { <project>: [address] } }` | Keeps the agents you picked, asks the librarian to have them read its drafts, and allows it to consult |
| `POST /api/boards/{id}/standards/notes` `{ what, text, choices?, touches?, project? }` | Writes a note |
| `POST /api/boards/{id}/standards/notes/{note}` `{ answer?, text?, touches?, looked?, sent?, drop? }` | Answers a question, or changes a note |
| `GET /api/boards/{id}/standards/origin?draft=&path=` | What a draft's file changed from the one it was copied from |

An import adds `aspen-goes-with` to a header that has none, from the names listed
under **Goes with** in its text. When a folder is the same as the newest version,
nothing changes.

## Verified (rig, 2026-12-23)

Two nodes of one person and one of another, a builder on the library. Folders
imported on one node were published on the other. The builder got the published
version and not the draft, offered a draft of their own, and was refused when
they tried to publish and to withdraw. A project used a standard, was asked about
version 2, and took it on the other node. Nodes that see different drafts pulled
once and then stopped. A node of an earlier version renamed the library, and it
stayed one.

Then with agents: version 2, published on one node, made one item on two nodes. An idle
agent took the item, read the difference, and asked for the new version. The person took
it in the console. The agent got the standard's script and copied it with its own tools.

Not run: a project home, two meshes, and two versions published apart between real
nodes (the unit tests cover how they merge).
