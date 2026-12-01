# Proposal 2026-11-F: Skills from Aspen

**Status:** accepted 2026-11-30 (the operator asked for it, with a first skill to carry:
`house-writing-style`); built for v0.58.0. As built, Claude lists a library skill as `(aspen) <description>` once its plugins reload.

## 1. The need

The operator has a skill (a `SKILL.md`: a writing style) that every agent should have, on every
node, in every repo. There is no way to give it to them through Aspen. Plugins already travel the
mesh, but a skill should not need a marketplace, a git repo and a plugin manifest around it.
Repo skills (`<repo>/.claude/skills`) live in one repo, and a home folder's `~/.claude/skills`
reaches every Claude on the machine, Aspen's or not, on one node only.

## 2. The design

### F-1 A skill library on the mesh

- A **skill** is a name (lowercase letters, digits and hyphens), a description, the text of its
  `SKILL.md`, and where it applies. Aspen keeps them in a table synced across the mesh like
  templates (`skills_digest` on the roster, the `skills` op, last writer wins, tombstones).
- **Where it applies** is one or more scopes: **everywhere** (the default), a **node**, a
  **repo** (handle), a **project** (its members), or an **agent**.

### F-2 How agents get them

- Each Claude session gets one extra `--plugin-dir`: a plugin named `aspen` that this node writes
  for that agent under `<data>/skills/agents/<agent>/`, holding the skills that apply to it. The
  agent sees them as `aspen:<name>`.
- Every Claude agent gets the folder, even when it is empty, so a skill added later reaches a
  running agent: when a skill or its scope changes (here or from a peer), the node rewrites each
  running agent's folder and reloads its plugins (no restart, no model turn).
- Codex does not take plugin folders; skills are Claude-only for now.

### F-3 Managing them

- **Plugins → Skills**: the list (name, description, where it applies), a new skill, edit, and
  delete; **Import SKILL.md** reads a file's frontmatter for the name and description.
- A `SKILL.md` without frontmatter gets one from the name and description, so the harness can
  list it.

## 3. Order

With the plain-words pass and stop all, as v0.58.0.
