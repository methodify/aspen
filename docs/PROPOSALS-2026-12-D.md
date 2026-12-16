# Proposal 2026-12-D: The console redesign (Workbench)

**Status:** accepted 2026-12-16. The operator chose the Workbench direction from the design review (research report, three directions, two skeptics), then asked that the earlier rules the skeptics relied on be reopened. This plan is the result. It is built as milestones W0 to W6, committed as each one lands, and released together as one version once the whole sequence has been run. Screenshots before and after each milestone come from `scripts/console-shots/`.

## What the console becomes

**The shell.** There is no full-width title bar, which gives every page 44 px of height back.

- **Icon rail (56 px):**
  - At the top: the brand mark, Now with its badge, Projects, Flow, Search and History.
  - At the bottom: Mesh, Plugins, Usage, then the bell.
  - Each icon's hotkey letter shows in its tooltip and in the palette.
- **Working-set column:**
  - At its head: the mesh and node switcher, and **+** (start an agent).
  - Then: Pinned, then Projects, where the open project expands to its members with their state (`@aspen-main · working`), then Recent.
  - At its foot: the fleet counts, the version, and on the hosted console the route (`direct → anindor`).
- **Collapsing:** the column collapses to the rail with one control and a hotkey, and the console remembers your choice. On a narrow window the column collapses on its own, and the rail stays.
- **Phone:** the same bottom bar and More sheet as today, drawn with the rail's icons.

**The look.**

- **Type:** Plex Sans for all interface text, including titles, tabs and pane names, in sentence case. Chakra Petch stays for the wordmark and the delivery-class plates. Plex Mono stays for machine data: paths, commands, ids and counts.
- **Corners:** a scale of 4, 6, 8 and 12 px, with pill badges.
- **Panes:**
  - Each pane is a raised card, with a gap between panes and a soft shadow.
  - The focused pane gets a 3 px amber halo.
  - A busy pane gets a live progress line along its top.
- **Depth:** surfaces carry depth in place of 1 px rules. Buttons and chips have fills, not outlines.
- **Contrast:** dark dim text rises to about `#7d92a3` (6.1:1), and light gets a darker amber for text and primary buttons.
- **Identity:** amber keeps its four jobs. The chamfer stays on the brand and the class plates only.

**Projects: Desk · Brief · Files.**

- **The header** is one row:
  - The name and meter.
  - The tabs Desk, Brief and Files.
  - **Search project /**.
  - The counts and **start all (n)**.
  - The layout toggle, and ⋯ (which holds pause, archive, in sidebar and broadcast).
- **Brief** replaces Team, Charter & notes, and Activity:
  - The charter, rendered, with **edit** in place.
  - The roster, with the Team view's controls: on the desk or the bench, and remove.
  - Decisions, with the post box (**post as a decision**).
  - Notes, folded.
  - The Activity feed is dropped. Its few useful events (joined, left, charter changed) appear as one line each under the roster, and only when there are any.
- **Old links** (`?view=team`, `charter`, `activity`) open the matching part of Brief.
- **Search** stays, as a field in the header.

**Panes, transcript and composer.**

- **The pane head** shows the agent's name over `claude · anindor-wsl · opus 5.5`, then its verbs, with one interrupt (⏸).
- **The status line** sits directly above the composer, on one line: `working 160s · Bash · 47s ago`. It never cuts the tool name, and cost moves to the ⋯ head on narrow panes.
- **Your messages** are amber-tinted bubbles with a tail, on the right.
- **Tool calls** are lines inside a folded run. A standalone call or a failed call keeps a low fill, and an open run shows a chevron.
- **The time gutter** is 42 px and shows each reply's time (`12:31`, or `Dec 7 12:31` when the day changes).
  - It shows when the **times** setting is on and the pane's text column is at least about 640 px wide.
  - Below that, times return to their inline stamps.
  - It never shows on a phone.
- **The composer** holds attach, a model readout (`opus 5.5 · high ▾`) that opens the setup popover, a repo readout (`hub/`) that opens Files, and **send**. SESSION_BAR.md changes to allow these readouts, which you approved. New session controls still go in ⋯.

**Other pages.**

- **Now:** two columns that use the full width.
- **Mesh:** List, Map and Setup. Nodes, adding repositories and runtime defaults move to Setup.
- **Flow:** quiet channels fold away, and a phone layout fixes today's overflow.
- **Plugins, Projects and Usage:** the shared page head and components. Creation forms open as dialogs instead of sitting on the page.

## How to get there

Each tranche is its own release. The console works in full after each one. There is no half-styled state, because each tranche changes a whole layer (tokens, shared classes, shell, project, panes).

### W0. Foundation (patch-sized)

- **Fix what renders wrong:**
  - The wordmark gap ("ASP E N").
  - Tool names that wrap one letter per line.
  - The status line that wraps into a column.
  - The inline style that dims the active nav letter.
  - Flow's overflow on a phone.
  - The focus ring that the chamfer's clip cuts off.
  - The checkboxes that the keyboard cannot reach.
- **Add a page for unknown addresses.** It shows "this address matches no page" and links to Now.
- **Commit the screenshot rig** as `scripts/console-shots/`:
  - Now at `/`.
  - A busy session in chat, console and source modes.
  - The desk in split and Tabs layouts, with times on.
  - Every page in light.
  - The phone set.
- **Verify:** this becomes the before-and-after record for every later tranche.

### W1. Tokens and type

- **Contrast tokens for both themes.** Split `--accent` into `--accent-fill` and `--accent-text`, since `--accent` is shared by about 100 uses today.
- **One light-theme rule** per token, with `light-dark()`.
- **Workbench surfaces:**
  - The darker page.
  - The surface steps.
  - The soft shadow.
  - Opaque `--line` where two edges meet (translucent hairlines stack into a brighter line at desk seams).
- **Plex Sans for interface text and sentence case** for `.label`, tabs and table heads, all in one commit.
- **The radius tokens.**
- **Verify:**
  - Contrast on computed colors.
  - Both themes and the system setting, with no light flash on load.
  - The rig's full set.

### W2. Components and the line budget

- **Buttons and chips without outlines.** Ghost buttons get a fill on touch screens.
- **Pill badges.** These replace the red-outlined squares.
- **`Tabs`, `Segmented` and `PageHeader` components.** They replace the six tab and segment markups.
- **`docs/CONSOLE_STYLE.md`** holds the current rules: those in *Earlier decisions this reopens*, plus the border budget, the radius scale and the type steps. It supersedes PROPOSALS-2026-09-L's principles, and that proposal gets a pointer to it.
- **`scripts/check-style`** is a grep over changed lines for raw radii and inline colors or borders. It runs in CI.
- **Verify:** the rig, and a keyboard pass on every tab and segment.

### W3. The shell

- **The icon rail and working-set column**, with the title bar removed and its contents moved as described above.
- **Collapsing and its hotkey.** The narrow-window rule.
- **The phone bottom bar** with the rail's icons.
- **The palette** gets Projects, Plugins, Usage and each project's views.
- **Verify:**
  - Every page at 1440 px, at your Mac's resolution and at 390 px.
  - The collapsed column.
  - The hosted console's route readout.
  - Hotkeys.

### W4. Projects

- **The one-row header.**
- **Brief**, with the roster's desk and bench controls carried over from Team, and the redirects from old links.
- **Search in the header.**
- **Verify:**
  - A project with a long charter and many members.
  - An archived project (read-only).
  - The phone header.
  - Old links.

### W5. Panes, transcript and composer

- **Cards, gaps, halo and progress line.**
- **The pane head**, and one interrupt.
- **The status line above the composer.**
- **Bubbles with tails.**
- **Tool lines in folded runs.**
- **The time gutter**, with its width rule.
- **The composer readouts.** SESSION_BAR.md is updated in the same commit.
- **Verify:**
  - The transcript in chat, console and source modes.
  - On the session page and in a compact pane.
  - Both themes and the phone.
  - The desk in split and Tabs layouts.
  - A pane narrow enough to drop the gutter.

### W6. The other pages

- **Now in two columns.**
- **Mesh List · Map · Setup.**
- **Flow:** quiet channels and its phone layout.
- **Creation forms as dialogs.**
- **The shared page head on Plugins, Projects and Usage.**

## Before any building

The mockups show only the desk and the phone session. To agree on the rest before any code changes, I'd have the designer draw these in Workbench, both themes:

- Now.
- Brief.
- Mesh (List and Setup).
- Flow.
- Plugins.
- The collapsed column.
- The phone's More sheet.

Each mock uses real content from the rig. That is one more design round, with no code.

## Earlier decisions this reopens

The skeptics judged Workbench against rules written earlier. Where Workbench breaks one of those rules, the rule is the thing to reconsider, not Workbench. Each rule below gets a replacement. The replacements go into one current document, `docs/CONSOLE_STYLE.md`, which supersedes the principles in PROPOSALS-2026-09-L.md. So no later review cites the old rule.

| Earlier decision (where it is written) | What Workbench does | Proposed rule now |
|---|---|---|
| **Square geometry, with the chamfer as the motif.** Shadows only on floating panels (PROPOSALS-2026-09-L §2.2). | Radius 4/6/8/12 and pills. Panes are raised cards with a soft shadow. The chamfer moves to the brand and the class plates. | Radii come only from the scale tokens, never raw values. Shadows go on raised surfaces: panes and floating panels. The chamfer is the brand mark, not a surface style. |
| **Labels keep the display face** (Chakra Petch caps) (§6, decision 3). | Plex Sans in sentence case for labels, tabs and titles. | Interface text is Plex Sans in sentence case. Chakra Petch is for the wordmark and the delivery-class plates only. |
| **Two voices: sans for language, mono for machine output** (§2.1). | Kept. Page and pane titles move from the display face to sans. | Kept as written. Titles are language, so they are sans. |
| **Every surface has the session bar's shape. The status bar is in zones** (§2.4). | The title bar and status bar go. The rail and the working-set column take their contents. | Every head (page, pane, panel) is one shape: identity on the left, verbs on the right, one ⋯. The shell is the rail and the column. |
| **Amber by subtraction, with four jobs:** primary button, focus ring, active nav, the user turn (§2.3, §6 decision 1). | Kept. The focus halo is the focus job. The bubble tint is the user-turn job. | Kept. The busy pane's progress line uses the busy color, not amber, so amber keeps four jobs. `--accent` splits into `--accent-fill` and `--accent-text`. |
| **User turns right-aligned** (§6, decision 2). | Kept, as an amber-tinted bubble with a tail. | Right-aligned, tinted, with a tail. |
| **A dense modifier for panes and menus** (§6, decision 4). | Cards with gaps cost about 12 px per seam. Text density stays. | `.dense` stays for text and rows. The gaps between cards are the only spacing Workbench adds. |
| **The pane verbs: pair · zoom · split · close** (v0.38, board panes). | Pair moves to ⋯; zoom, split and close stay. | Needs your yes (decision 6 below). |
| **A new session control never touches the bar.** Three verb slots and two readout slots (SESSION_BAR.md §3, and my memory note). | The composer carries two readouts, model and effort, and repo, that open their own surfaces. | Readouts of state can sit where you read them (the composer) and open their surface. New **actions** still go in ⋯ and the palette, never as new buttons. SESSION_BAR.md §3 and my memory note change in the same commit. |
| **Nav letters visible on every row** (the rail since v0.38, the hotkey help). | Letters show in tooltips and the palette. The rail shows icons. | Hotkeys stay. `?` lists them, and every tooltip names its key. The rail shows no letters. |
| **Six project views** (Proposals 2026-11-A and B: Team, Charter & notes, Activity). | Desk · Brief · Files. Team, charter, notes and decisions merge into Brief. Activity goes. | Brief is the project's single page about the team. Agents' project posts stay readable in Flow, on the project's thread, so dropping Activity loses no message. |
| **The title-bar readouts:** presence counts, version, install, route, bell (v0.38 status bar, v0.44 route). | They move to the foot of the column and to the rail. | Fleet state lives at the column's foot. The bell lives on the rail. |
| **Message times inline** (v0.56.2 times setting). | A time gutter when the pane is wide enough. | The times setting turns on the gutter when the text column is at least about 640 px wide, and inline stamps below that. |
| **"Not like T3 Code"** (your words, 2026-12-16; the skeptics used them against the softer look). | A softer, rounder look. | Resemblance is neither a goal nor a veto. Judge each change on its own merit for Aspen. |

Kept unchanged: the phone layout rules (v0.45 touch sizes, the bottom bar), "the status line always carries *last reply … ago*" (SESSION_BAR.md), and the house writing style for every label.

## Decisions (2026-12-16, the operator)

1. **Brief:** the Activity feed is dropped. Joined, left and charter-changed show as one line each under the roster, and only when there are any.
2. **Collapsing:** the column collapses to the rail. There is also a **focus mode** that hides the rail and the column, for reading.
3. **Releases:** the milestones W0 to W6 are committed as they land, and the whole redesign is released together, once.
4. **No temporary classic layout.**
5. **Mock the remaining screens first:** Now, Brief, Mesh (List and Setup), Flow, Plugins, the collapsed column and the phone's More sheet, before W3.
6. **Pair moves to ⋯.** The pane head keeps zoom, split and close.
7. **The rules in *Earlier decisions this reopens* replace PROPOSALS-2026-09-L's principles.** They live in `docs/CONSOLE_STYLE.md`.

Decided after the mockups of the remaining screens (2026-12-16, all as recommended):

8. **Brief:** two columns (charter and decisions; team and notes). **Post to the team** sits beside **post as a decision**; team posts stay readable in Flow, on the project's thread.
9. **Now:** no Projects strip; the working-set column lists the projects.
10. **Phone bottom bar:** Now, Projects, Flow, Search, then More (Mesh, History, Plugins and Usage inside it).
11. **Quiet channels:** a channel with no message in 7 days folds under *quiet channels (n)*, for every kind, and comes back when a message arrives.
12. **Mesh List:** **Add repository** and **Import a repo** buttons open dialogs; the forms live in Setup.
13. **Hotkeys:** `[` collapses or expands the column; `\` enters and leaves focus mode, and Esc also leaves it. Focus mode keeps the project header.
14. **Chips:** *blocked* is neutral grey; *autostart on* is busy green.
15. **The column's foot:** two lines, the counts and then the version (and, on the hosted console, the route).

After the Tabs mockup (2026-12-16):

16. **The tab strip can be unpinned.** Pinned (the default) it sits under the project header, as drawn. Unpinned, it hides and gives the desk its height back; hovering over **Desk** (or focusing it, or tapping it on a phone) shows the strip as a horizontal menu floating over the desk, just below the tab. A pin control at the strip's right end switches between the two, and the console remembers the choice.
17. **Phone tabs:** benched members fold behind the *bench* label, and the agent's ⋯ stays pinned at the strip's right edge in place of the pane head's verbs.
18. **One pane in Tabs:** the pane head keeps branch, stop and ⋯; split, zoom and close appear only in Layout.

Settled in W3:

- **"Needs you"** keeps its meaning: your unread mail, the same number as the dock badge. The rail shows it on Now and on Flow.
- **No `.` or `a` key yet.** The redesign adds only `[` (the column), `\` (focus mode) and `s` (Search). A key for the oldest waiting item and one for a new agent can come later, with the hotkey help.
- **The column below 1100 px** starts collapsed. Opening it there lasts for the visit and does not change the remembered choice.
- **The column's project members** link to the desk with `?agent=`, which focuses that member's pane (or tab); the member focused on the desk is marked in the column.
