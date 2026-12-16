# Console shots

Screenshots of a node's console in both themes and at phone width: the
before-and-after record for the console redesign (PROPOSALS-2026-12-D).

```
# The console a node serves:
node scripts/console-shots/shoot.mjs out/ --base http://127.0.0.1:7421 \
     --agent aspen-main@hub --project ce50bc45

# The working console (ui/), against a node's data:
(cd ui && ASPEN_API=http://127.0.0.1:7421 npx vite --port 5199 --strictPort) &
node scripts/console-shots/shoot.mjs out/ --base http://127.0.0.1:5199 \
     --data-dir ~/.aspen --agent aspen-main@hub --project ce50bc45
```

- `shots.json` lists the shots: `d-*` desktop dark (1440x900), `l-*` light,
  `p-*` phone (390x844). `{agent}` and `{project}` come from the flags; shots
  that need one are skipped without it. `storage` sets console settings
  first (render mode, times); `js` runs before the capture.
- `--only <regex>` takes a subset, for example `--only '^d-session'`.
- The node token is read from `<data-dir>/api-token` and passed in the first
  URL only. It is never printed.
- Chromium: `$CHROME`, else Playwright's cached build, else `chromium`.
