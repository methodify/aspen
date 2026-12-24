# Libraries

A library holds standards: the patterns that your projects start from.
[STANDARDS.md](STANDARDS.md) says what a standard is. This page says how a node
keeps libraries and the record of who uses what. The code is
`crates/aspen-node/src/library.rs`.

The console has no page for libraries yet, and agents don't get standards yet.
What's here works through the API.

## A library is a project

Its settings say `kind: "library"`. So it syncs to the nodes of its members, it
has roles, and it stays in its mesh, as any project does.

| Record | Is on | Holds |
|---|---|---|
| Draft | the library | A standard being written: its state, and its files if it has some |
| Version | the library | A published standard. It never changes. It can be withdrawn, and someone can say that they built a project from it |
| Use | the project that uses it | Which version, its hash, and what the project decided about a later one |

A draft's state is `found` (seen in a project, not written yet), `draft`,
`accepted`, or `skipped` (not wanted, so it isn't suggested again).

**A project has its own copy** of every file of the standards it uses, because
its members may not hold the library. A file is checked against its hash each
time it's read.

## Who may

| To | You need, on the library or the project |
|---|---|
| Make a draft, and change your own | `memory.write`, which builders have |
| Change someone else's draft, accept, publish, withdraw | `project.admin` |
| Start using a standard, take a new version, stop using one | `project.admin` on the project, because it brings new files to every member |
| Answer `later` or `differs` about a new version | `work.write` on the project |

A node checks this for its own callers, and again for each record that arrives
from a peer.

**A draft isn't sent to every member.** It goes to the nodes of people who may
publish in the library, of its author, and to a project home, because it holds
real files that nobody has looked at yet.

## A new version

When the library has a later version than the project uses, the project's record
says so (`to_review`). The answer is one word, with a note if you like:

- `taken`: the project now has the new version.
- `later`: it stays on its version. With a date, the question comes back then.
- `differs`: it goes another way.

Whoever can read the library sees the projects they can also read, with the
version and the word. The note stays in the project.

## Syncing

The records are in `project_standards`, a part of a project beside its record,
its work, and its files (MESHES.md). The files travel as the project's blobs, and
every holder fetches them, also with no agent there.

- **Drafts and uses:** the later change wins.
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
| `GET /api/boards/{id}/standards` | A library's standards, drafts, and uses, or the standards a project uses |
| `GET /api/boards/{id}/standards/one` | One, with its text: `?name=&version=`, `?draft=`, or on a project `?library=&name=` |
| `GET /api/boards/{id}/standards/file` | One of its files: the same, with `&path=` |
| `POST /api/boards/{id}/standards/import` `{ path }` | Reads folders on the node into drafts: a standard, or a folder of them |
| `POST /api/boards/{id}/standards/drafts` | Makes a draft: `{ files: { path: base64 }, state?, name?, from? }` |
| `POST`, `DELETE /api/boards/{id}/standards/drafts/{draft}` | Changes or deletes one |
| `POST /api/boards/{id}/standards/drafts/{draft}/publish` `{ note }` | Publishes it as the next version |
| `POST /api/boards/{id}/standards/mark` `{ name, version, what, note }` | `what` is `withdrawn` or `built` |
| `POST`, `DELETE /api/boards/{project}/standards/use` `{ library, name, version? }` | Starts or stops using one |
| `POST /api/boards/{project}/standards/review` `{ library, name, word, note?, until? }` | Answers about the newest version |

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

Not run: a project home, two meshes, and two versions published apart between real
nodes (the unit tests cover how they merge).
