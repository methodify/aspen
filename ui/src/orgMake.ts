// Make a project or a library at the organization's controller, from its own
// console (w-492b). The controller signs who is on it, and each machine then
// makes its own record of it from that list, a moment later.
import { api } from "./api";
import { orgProjects } from "./orgApi";

const TELL = "aspen:boards";
const EVERY = 700;
const WAIT = 20_000;

/** Ask the controller for one, and give its id. */
export async function makeAtOrg(name: string, kind: "project" | "library"): Promise<string> {
  const a = await orgProjects.create(name.trim(), kind);
  window.dispatchEvent(new Event(TELL));
  return a.project.id;
}

/** Wait until the machine this console is connected through has it. */
export async function arrives(id: string, name: string, has: () => Promise<{ id: string }[]> = api.boards, every = EVERY, wait = WAIT): Promise<void> {
  const end = Date.now() + wait;
  for (;;) {
    const there = await has().then((all) => all.some((b) => b.id === id), () => false);
    if (there) {
      window.dispatchEvent(new Event(TELL));
      return;
    }
    if (Date.now() + every > end) throw new Error(`${name.trim()} is made, but the machine you're connected through doesn't have it yet. Try again in a moment.`);
    await new Promise((r) => setTimeout(r, every));
  }
}
