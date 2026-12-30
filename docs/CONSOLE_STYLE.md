# Console style

The console's current rules. They replace the principles in PROPOSALS-2026-09-L.md (the v0.38
polish), as decided in PROPOSALS-2026-12-D (the Workbench redesign). Where an older document
disagrees with this one, this one holds. `scripts/check-style` checks the rules a grep can check;
CI runs it.

## Type

- **Plex Sans** for every word of the interface: labels, tabs, titles, buttons, prose. Labels are
  in sentence case, without letter spacing.
- **Plex Mono** for anything a machine produced: names, paths, commands, ids, counts, times,
  code. A machine name inside sans prose is inline mono.
- **Chakra Petch** (`--font-brand`) only for the wordmark and the delivery-class plates (gate,
  normal, notice). These two keep their capitals.
- Fonts come from the tokens: `--font-body`, `--font-display` (Plex Sans), `--font-mono`,
  `--font-brand`.

## Color

- Values live in one block in `styles.css`, each a `light-dark()` pair. The theme setting sets
  `color-scheme`: dark, light, or the system's.
- **Amber has four jobs:** the primary button (`--accent-fill`, text `--on-accent`), the focus
  ring (`--focus`), the active nav item, and the user turn (`--user-turn`). Amber text uses
  `--accent-text`. Busy is green (`--live`, text `--live-text`), never amber.
- **Red** means a gate or an error. **Cyan** means notice or info.
- Contrast: body text at least 4.5:1 on its surface in both themes; field outlines
  (`--line-field`) at least 3:1.

## Surfaces, lines and corners

- Depth comes from surfaces (`--bg-base`, `--bg-panel`, `--bg-strip`, `--bg-strip-2`), not from
  lines. Buttons and chips have fills, not outlines. Lines are opaque (`--line`, `--line-hi`),
  for fields, tables and the seams between regions.
- **Border budget:** a view draws a line only where two regions meet or a field needs an edge. A
  box inside a box needs a different surface, not a border.
- Corners come from the scale: `--r-xs` 4 px (rows), `--r-sm` 6 px (controls and fields), `--r-md`
  8 px (cards and menus), `--r-lg` 12 px (panes and floating panels), `--r-pill` (badges and
  chips). Never a raw radius.
- Shadows go on raised surfaces only: panes (`--shadow-card`, `--shadow-card-2`) and floating
  panels (`--shadow-panel`).
- **The chamfer is the brand mark.** It stays on the wordmark and the class plates. No surface
  wears it.

## Controls

- **Tabs change what a page shows; a segmented control changes how.** Use the components in
  `ui/src/pageHead.tsx`: `Tabs` (`.tabs`, the chosen tab underlined in amber) and `Segmented`
  (`.seg`, a filled track with the chosen segment raised; icon-only when every item is an icon).
- **Creation forms open as dialogs** (`Modal` in `ui/src/channels.tsx`), from the page head's
  action. A page shows what exists, not the form that makes more.
- Icons come from `ui/src/icons.tsx`: one 24-unit grid, a 1.6 stroke. Add one there; never draw
  an SVG inline in a page.
- On a touch screen, a ghost button keeps a fill, because a phone has no hover. Touch targets are
  at least 40 px.
- On a touch screen, opening a view never puts the cursor in the message box, because focus brings
  up the keyboard. Guard focus that the person didn't ask for with `touchFirst()` from
  `ui/src/hooks.ts`.
- Every control shows focus with `--focus`, and every click target is a button or a link.

## Layout

- **The shell:** an icon rail (56 px) and a working-set column (248 px), with no title bar. The
  column's head holds the mesh and +; its foot, the fleet's counts and the version; the rail, the
  bell. `[` collapses the column (remembered; below 1100 px it starts collapsed), and `\`
  enters focus mode, which hides both (Esc leaves). On a phone: a top bar and a bottom bar of
  Now, Projects, Flow, Search and More. In an organization, the rail and More also have the
  organization: its page in the console when its controller serves the console and answers for it
  (PEOPLE.md), else a link to the controller's home page.
- **Page heads** use `PageHeader`: the title, its tabs, one line of meta, and the page's actions
  on the right (a filter box, then the primary action).
- **Settings live in one place.** A new setting goes on the Settings page (`ui/src/settings/`), in
  the section for whose it is: this device, you, the mesh, or one project or repository. Give it an
  entry in `catalog.ts`, so search and the palette find it. A ⋯ menu carries actions and at most
  one **Settings…** row. Three things stay where you use them: how a page is shown (sort, filter,
  tab), an agent's own settings (its status line and ⋯), and a project's content (its Brief,
  files, and pins).
- **Heads** (page, pane, panel) share one shape: identity on the left, verbs on the right, one ⋯.
- **Session controls:** new *actions* go in ⋯ and the palette, never as new buttons. Readouts of
  state can sit where you read them, for example the model and repo in the composer, and open
  their own surface.
- **Message times:** a gutter when the text column is wide enough (about 640 px), and inline
  stamps otherwise. Never a gutter on a phone.
- User turns are on the right, tinted, with a tail.

## Words

All interface text follows the house writing style: plain words, second person, conditions
before instructions, and sentence case.
