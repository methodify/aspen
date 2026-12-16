#!/usr/bin/env node
// Screenshots of a node's console, for the redesign's before-and-after
// record (PROPOSALS-2026-12-D §W0). Drives a headless Chromium over the
// DevTools protocol: no browser-automation library to install.
//
//   node scripts/console-shots/shoot.mjs <outdir> [--base http://127.0.0.1:7421]
//        [--data-dir ~/.aspen] [--agent name@repo] [--project <id>] [--only regex]
//
// The node token is read from <data-dir>/api-token and passed once in the
// first URL, the way `aspen status` does; it is never printed. Chromium:
// $CHROME, else Playwright's cached build, else chromium on PATH.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const argv = process.argv.slice(2);
const opt = (k, d) => {
  const i = argv.indexOf(`--${k}`);
  return i >= 0 ? argv[i + 1] : d;
};
const outdir = argv[0] && !argv[0].startsWith("--") ? argv[0] : "console-shots-out";
const base = opt("base", "http://127.0.0.1:7421");
const dataDir = opt("data-dir", join(homedir(), ".aspen"));
const agent = opt("agent", "");
const project = opt("project", "");
const only = opt("only", "");
mkdirSync(outdir, { recursive: true });

const here = dirname(fileURLToPath(import.meta.url));
const shots = JSON.parse(readFileSync(join(here, "shots.json"), "utf8"))
  .filter((s) => !only || new RegExp(only).test(s.name))
  .filter((s) => (!s.path.includes("{agent}") || agent) && (!s.path.includes("{project}") || project))
  .map((s) => ({
    ...s,
    path: s.path.replace("{agent}", encodeURIComponent(agent)).replace("{project}", encodeURIComponent(project)),
    storage: s.storage && Object.fromEntries(Object.entries(s.storage).map(([k, v]) => [k.replace("{project}", project), v])),
  }));

const tokenFile = join(dataDir, "api-token");
const token = existsSync(tokenFile) ? readFileSync(tokenFile, "utf8").trim() : "";

function chrome() {
  if (process.env.CHROME) return process.env.CHROME;
  const pw = join(homedir(), ".cache", "ms-playwright");
  if (existsSync(pw)) {
    for (const d of readdirSync(pw).filter((d) => d.startsWith("chromium-")).sort().reverse()) {
      const p = join(pw, d, "chrome-linux", "chrome");
      if (existsSync(p)) return p;
    }
  }
  return "chromium";
}

const prof = mkdtempSync(join(tmpdir(), "console-shots-"));
const port = 9300 + Math.floor(Math.random() * 500);
const proc = spawn(chrome(), ["--headless=new", "--no-sandbox", "--disable-gpu", "--hide-scrollbars", `--remote-debugging-port=${port}`, `--user-data-dir=${prof}`, "about:blank"], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let targets;
for (let i = 0; i < 50 && !targets; i++) {
  try {
    targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  } catch {
    await sleep(200);
  }
}
if (!targets) {
  console.error("Chromium did not start (set CHROME to its path)");
  process.exit(1);
}
const ws = new WebSocket(targets.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener("open", r));
let id = 0;
const pending = new Map();
ws.addEventListener("message", (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) {
    pending.get(m.id)(m);
    pending.delete(m.id);
  }
});
const send = (method, params = {}) =>
  new Promise((r) => {
    const i = ++id;
    pending.set(i, r);
    ws.send(JSON.stringify({ id: i, method, params }));
  });
const js = (expression) => send("Runtime.evaluate", { expression: `(async()=>{${expression}})()`, awaitPromise: true });

await send("Page.enable");
await send("Runtime.enable");
let first = true;
let setKeys = new Set();
for (const s of shots) {
  await send("Emulation.setDeviceMetricsOverride", { width: s.w, height: s.h, deviceScaleFactor: 1, mobile: !!s.mobile });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: s.dark ? "dark" : "light" }] });
  const sep = s.path.includes("?") ? "&" : "?";
  const url = first && token ? `${base}${s.path}${sep}token=${encodeURIComponent(token)}` : `${base}${s.path}`;
  first = false;
  await send("Page.navigate", { url });
  await sleep(1500);
  // Console settings this shot needs (render mode, times), then a reload so
  // the page starts with them.
  // A setting an earlier shot made is cleared, so each shot starts from
  // the defaults plus its own.
  const storage = { "aspen.theme": s.dark ? "dark" : "light", ...(s.storage ?? {}) };
  const stale = [...setKeys].filter((k) => !(k in storage));
  await js(`for (const k of ${JSON.stringify(stale)}) localStorage.removeItem(k); for (const [k, v] of Object.entries(${JSON.stringify(storage)})) localStorage.setItem(k, v);`);
  setKeys = new Set(Object.keys(storage));
  await send("Page.reload");
  await sleep(s.wait ?? 6000);
  await js(`document.documentElement.dataset.theme=${JSON.stringify(s.dark ? "dark" : "light")};`);
  if (s.js) {
    await js(s.js);
    await sleep(s.after ?? 1500);
  }
  const r = await send("Page.captureScreenshot", { format: "png" });
  writeFileSync(join(outdir, `${s.name}.png`), Buffer.from(r.result.data, "base64"));
  console.log(s.name);
}
ws.close();
proc.kill();
await sleep(300);
rmSync(prof, { recursive: true, force: true });
