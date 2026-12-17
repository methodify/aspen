# Proposal 2026-12-E: Pinned files and the members' repos in project Files

**Status:** accepted 2026-12-16 (the operator: "Good design." Questions answered: 1 yes, 2 yes,
3 one-time copy, 4 yes); built for v0.64.0.

## 1. The need

Project Files has become the team's shared desk: agents write specs and notes there for each other
and for the operator, and the operator reads them there. But some of the files the operator reads
most are not project files. They live in a member's repo: a backlog, a spec, an API reference, a
schema. To open one today, you leave the project, open that agent's Files page, and go down the
folders to the file. In a big repo, that's many clicks every time.

Two things would fix it:

- **Pinned files.** A short list, kept with the project, of files and folders in the members'
  repos, one click away from the Files tab.
- **The members' repos in the Files tab.** Every repo the project's agents work in, browsable from
  the project, without going to each agent's page.

## 2. The design

### E-1 Pins

- A project keeps a list of **pins**. A pin names a file or a folder in a member's repo:
  `{id, node, repo, path, kind: "file" | "dir", label?, by, at, removed?}`. `repo` is the repo's
  folder on that node; `path` is relative to it, so the pin still works when the agent is
  replaced by another agent of the same repo.
- The list syncs to every member's node like the project's decisions: a set merged by `id`. Two
  people pinning at the same time both keep their pin. Unpinning marks the pin `removed`, so an
  unpin made on one node isn't undone by an older copy on another.
- A pin opens through the agent file API (`/api/agents/{name}/file`) of a member of that repo on
  that node, preferring a running one. Pins add nothing to what a node serves: if the serving rule
  wouldn't show the file to you on the agent's Files page, the pin can't open it either.
- What a pin can show when it can't open:
  - **missing**: the file was moved or deleted. Offers **unpin**.
  - **node away**: the repo's node doesn't answer.
  - **no agent of this repo**: no member works in that repo now. The pin stays, so it works again
    when a member of that repo joins.
- The project's own files can't be pinned. They're already in the tab.

### E-2 Repositories in the Files tab

The Files tab gets a column of **places** on the left. On a narrow screen, it becomes a row of
chips.

```
┌ Files ──────────────────────────────────────────────────────────────────┐
│ PLACES            │ hub · anindor-wsl          [ go to file…     ] [⋯] │
│ ★ Pinned       4  │ hub / docs                                         │
│ ▣ Project     12  │  ▸ proposals/                                      │
│ ─ Repositories ─  │    BACKLOG.md          ☆ pin   41 KB   2h ago      │
│ ⎇ hub             │    API.md              ★       18 KB   1d ago      │
│   anindor-wsl     │    SERVICING.md        ☆ pin   22 KB   3d ago      │
│   @aspen-main +1  │                                                    │
│ ⎇ aspen           │ ┌ API.md ─────────────── copy to project · open ┐ │
│   macbook         │ │ (rendered with the shared file renderer)      │ │
│   @aspen-mac      │ └────────────────────────────────────────────────┘ │
└───────────────────┴────────────────────────────────────────────────────┘
```

- **Pinned** lists the pins, newest first, with the repo, its node, and when the file last
  changed. A dot marks a file that changed since you last opened it from here.
- **Project** is today's view: the project's files and linked folders, unchanged.
- **Repositories** has one entry per repo the members work in, on its node. Members that share a
  repo share an entry, which names them. A git worktree is listed as its own entry under its repo.
- Opening a repo shows the same listing as an agent's Files page: breadcrumb, folders first,
  sort, a name filter, and hidden files on request. It's read-only.
- A file opens in place, rendered by the shared file renderer (`fileBody.tsx`): markdown, code with
  line numbers, images, PDF, JSON. A relative link in a markdown file opens the file it points to
  in the same repo.
- Each file and folder has **pin** (★ when pinned). An open file also has:
  - **copy to project**: saves a copy as a project file, by you. The copy doesn't follow later
    changes. To keep a folder in step, link it instead (Proposal 2026-12-C).
  - **open in Files**: the agent's Files page at that folder.
  - **download**.
- The place you were in and the folder you were in are kept per project, so the tab opens where
  you left it.

### E-3 Go to file

Going down folders is the slow part in a big repo. Each repo view gets a **go to file** box:
type part of a name or path, and pick from the matches.

- A new node op, `file_find {q, limit}`, matches against the repo's files from `git ls-files`
  (tracked and untracked files that aren't ignored). Outside git, it walks the folder and skips
  what the listing hides. It returns up to 50 matches, best first: the name before the path, then
  shorter paths.
- It runs through the same gate as the listing, local or over the mesh.
- The agent's Files page gets the same box.

### E-4 Pin from anywhere

- **The agent's Files page:** each row's menu has **pin to project**. When the agent is in one
  project, it pins there; when in more than one, you choose.
- **The file viewer** (a file opened from a transcript or a message): **pin to project**, offered
  when the file is in the repo of an agent that's in a project.

### E-5 Agents

- `project_get` lists the pins with each one's repo and member, so an agent can point the
  operator, or a teammate in the same repo, at them.
- Two new tools, `project_pin` and `project_unpin`, let an agent pin a file or folder **in its own
  repo**. An agent that writes a spec in its repo can put it in front of the operator without
  copying it into project files.
- `project_read 'pin:<id>'` reads a pinned file in any member's repo, from any node (question 1:
  yes). For a pinned folder, `pin:<id>` lists it and `pin:<id>/sub/file.md` reads a file in it.
  The read goes through a member of that repo on its node, so it is limited to what that member's
  file space serves, and `..` can't climb out of the pin.

### E-6 Docs and checks

- `docs/API.md` (the pin endpoints and `/api/agents/{name}/files/find`), `PROPOSALS-MCP.md` (the
  tools), screenshots for Files: Pinned, a repo, and go to file, in each theme.

## 3. Endpoints

| Method and path | What it does |
|---|---|
| `GET /api/boards/{id}/pins` | The project's pins. Each carries its state (`ok`, `missing`, `away`, `no_member`), size, and last change, filled in by the console's node. |
| `POST /api/boards/{id}/pins` `{node, repo, path, kind, label?}` | Pin. Refused when the path is outside that repo. |
| `DELETE /api/boards/{id}/pins/{pid}` | Unpin. |
| `GET /api/agents/{name}/files/find?q=&limit=` | Go to file (E-3), local or proxied over the mesh. |

## 4. Order of work

1. **E-1** pins: the `pins` column, the set merge, the endpoints, and `project_get`. Store tests for
   the merge and the unpin that an older copy must not undo.
2. **E-2** the places column and the repo browser. `Files.tsx`'s listing moves into a shared
   component that both pages use.
3. **E-4** the Pinned place and pin from anywhere.
4. **E-3** go to file.
5. **E-5** the agent tools.
6. **E-6** docs and screenshots.

Each step ships on its own. The release goes out when you say so.

## 5. Questions for the operator

1. **Should agents read pinned files in other members' repos?** For example, `project_read
   "pin:<id>"` would let an agent on the Mac read a spec in a WSL repo. It's useful, but it's the
   first time one agent could read another agent's repo over the mesh. Recommended: not in this
   slate. Agents see the list, and the operator can copy a file into the project.
2. **Pin folders as well as files?** Recommended: yes. A pinned folder opens the repo view there,
   which covers "the docs folder I always go to".
3. **Copy to project: a one-time copy, or kept in step?** Recommended: one-time. Linked folders
   already cover keeping in step.
4. **Should agents be able to pin?** Recommended: yes, only in their own repo, and every pin shows
   who made it.

## 6. As built (v0.64.0)

- **Answers:** agents read through pins (1); folders pin (2); copy to project is a one-time copy
  (3); agents pin in their own repo (4).
- **Node:** `pins.rs` (the list, `candidates` and `open` through a member, `report`, `add`,
  `remove`, `read_for_agent`); `Board.pins` merged with `merge_decisions`; `file_find` in
  `artifacts.rs` and the `file_find` op (observe). The agent tools reach other nodes through the
  existing `file_stat`, `file_list` and `file_read` ops, so no new trust between nodes.
- A pin on this node matches members by their repo folder; on another node by the repo name in the
  member's address, and that node's serving rule decides the rest.
- **Console:** `projectRepos.tsx` (the places, Pinned, the repo view, the file opened in place,
  `PinToProject`), `goToFile.tsx`, `repoPaths.ts` (tested). The last place and folder are kept per
  project in the browser; the changed dot per pin, too.
- A project save (`PUT /api/boards/{id}`) drops `pins`; pins change only through `/pins`, which
  checks the path.
