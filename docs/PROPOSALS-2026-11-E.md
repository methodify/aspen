# Proposal 2026-11-E: One name for an agent, everywhere

**Status:** accepted 2026-11-30 (the operator asked for it); built for v0.57.1. Closes backlog
A-1 ("a node takes its own name as a route").

## 1. The problem

An agent has two names: `name@repo` on the node it runs on, `name@repo@node` everywhere else.
Boards recorded whichever the console saw, so a project assembled from a console attached to
node A named A's agents `main@deck`; attached to node B, that name means nothing (or, worse, a
different `main@deck` on B). And a node refused its own agents' full addresses: a board pane,
link or URL carrying `main@deck@A` failed on A ("no agent named @main@deck@A").

## 2. The design

- **E-1 A node takes its own name.** Every route that names an agent (the 44 `/api/agents/{name}…`
  routes and the ones with more in the path), Flow's DM query and the tool bridge fold
  `@<this node>` away, so `main@deck@A` works on A exactly as `main@deck` does. The bus already
  did this for message addresses.
- **E-2 Agents carry their full address.** Every agent row (`/api/agents`) has `address`,
  `name@repo@node`, the same from every node; `name` keeps its meaning.
- **E-3 Boards record full addresses.** The console qualifies every member it writes (desk panes,
  bench, tab order); each node rewrites its own agents' local names on stored boards once at
  startup (membership unchanged, so no notices). Lookups accept any spelling: the full address,
  this node's local name, or an old local name written from another node when one agent fits.
- Store keys stay `name@repo`: the full address is how the agent is named across the mesh, not a
  migration of what nodes keep.
