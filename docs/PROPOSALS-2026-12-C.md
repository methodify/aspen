# Proposal 2026-12-C: Linked folders for project files

**Status:** accepted 2026-12-07 (the operator: "That design works! Let's do it."); built for v0.61.0.

## 1. The need

A project's agents need to read and write a SharePoint document library that business analysts,
and later users, work in. On the operator's work machine, the OneDrive desktop app syncs that
library to a Windows folder (`C:\Users\…\Chrome Hearts\IT Group - Documents\Projects\Shippy`,
`/mnt/c/…` from WSL). A symlink in a repo's `.aspen/projects/<slug>/` did nothing: the project
folder scan skips symlinks, on purpose. Following them would let an agent's link to `~/.ssh` copy
its contents to every node.

## 2. The design

### C-1 A linked folder

- A project can have **linked folders**. Each is a folder on one node, kept in sync both ways with
  the project's files under a **prefix**: project `sharepoint/…` ↔ the folder. The agents' own
  files stay outside what the analysts see; an agent publishes by writing under the prefix.
- Every other node sees the linked files as ordinary project files, in each member's
  `.aspen/projects/<slug>/<prefix>/`.
- When a folder is linked, what is already in it and what is already under the prefix are merged.
  Nothing is deleted.

### C-2 What the node that keeps it does

- It scans the folder every few seconds, like a members' folder, with its own record of what it
  last saw. A change found there becomes a version by `(<label> on <node>)`; a version made
  elsewhere is written there.
- It writes through a temporary file ending in `.tmp`, which OneDrive does not upload.
- It leaves alone Office lock files (`~$…`), LibreOffice locks, and OneDrive's conflict copies of
  this machine (`Report-<machine>.docx`).
- **Cloud-only files** (OneDrive Files On-Demand placeholders, on Windows) are not read by a scan,
  which would download the whole library. The console lists them, with **download**.
- A linked folder has its own size limit (2 GB by default, set per link); it does not count toward
  the project's 64 MB.

### C-3 Deletes

- A file deleted in the folder (by an analyst) is deleted in the project, with its history kept.
- A file deleted on the mesh is **not** deleted in the folder by default: it waits, listed in the
  console, until the operator chooses **delete in SharePoint** or **put back** (back into the
  project). A link can mirror deletes instead.

### C-4 Who can link a folder

- Only through the node that has the folder: the request (`POST /api/boards/{id}/links`) goes to
  that node over the mesh as a trust-level operation. The node checks the path (a folder it can
  open, not inside or holding Aspen's own data, no overlapping prefix), keeps its **approval** (in
  the table that holds served folders), and adds the link to the project.
- A node syncs only links it approved, at the approved path. A link written into a project any
  other way (a whole-project save, a peer's copy) is ignored; the console's project save drops
  `links`.
- Agents' project tools cannot link folders.

### C-5 The console

- **Files → linked folders**: each link (prefix, label, node, path, files, when checked, errors),
  **check now**, **unlink…** (the files stay, in the folder and in the project), deletes waiting,
  cloud-only files, and files over the limit. **link a folder…**: node, folder (with **browse…**
  on that node), where in the project, a label, a size limit, and whether deletes mirror.
- Files under a linked prefix carry a **linked** chip.

## 3. As built (v0.61.0)

- `projfiles.rs`: `Link`, `links()`, `link_add/remove/report/act`, `sync_link` (one `sync_dir`
  now serves a members' folder and a linked folder), per-link caps in `write`. Store: `boards.links`
  (synced field by field like the rest), `link_pending`. Mesh ops `project_links` (observe),
  `project_link_add` (trust), `project_link_remove`, `project_link_act`.
- Verified on a two-node rig (`la` keeps a OneDrive-style folder, `lb` has the member agent):
  linked from `lb` for a folder on `la`; lock files and a conflict copy left out; folder files
  reached the agent's repo; an agent's new file and edit reached the folder, its own file outside
  the prefix did not; an agent's delete waited, then **delete in SharePoint** removed it (and the
  empty folder); **put back** restored one; an analyst's edit and delete reached the agent; a
  forged link in a project save was dropped; a missing path, a path holding Aspen's data, and an
  overlapping prefix were refused; unlinking kept the files and stopped the sync; the console in
  both themes and at phone width.
- Not verified here: OneDrive's placeholders and conflict copies on Windows itself (the operator
  tries it on `lt-bryon-win`).
