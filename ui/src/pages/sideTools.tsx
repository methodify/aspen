// Which tools of a person's MCP servers a side copy may use (docs/CONSULT.md,
// docs/ASKING.md).
import { useState } from "react";

const CONSULTED = "A side copy answers when another agent consults this one. Pick tools that only read: nobody is asked before a copy uses one.";

/** None, all, or the ones picked. `server.tools` is empty when the agent
 *  isn't running to say what they are: then it's all or none. */
export function SideTools({ server, allow, onChange, hint = CONSULTED }: { server: { name: string; tools: string[] }; allow: string[]; onChange: (next: string[]) => void; hint?: string }) {
  const [open, setOpen] = useState(false);
  const all = allow.includes(server.name);
  // A picked one that the server doesn't name now stays, to be taken out.
  const held = allow.filter((a) => a.startsWith(`${server.name}/`)).map((a) => a.slice(server.name.length + 1));
  const tools = [...server.tools, ...held.filter((t) => !server.tools.includes(t))];
  const picked = tools.filter((t) => held.includes(t));
  const rest = allow.filter((a) => a !== server.name && !a.startsWith(`${server.name}/`));
  const set = (next: string[]) => onChange([...rest, ...next.map((t) => `${server.name}/${t}`)]);
  return (
    <div className="mono-meta side-tools">
      <button type="button" className="btn ghost sm" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        side copies may use: {all ? "all tools" : picked.length ? `${picked.length} of ${tools.length} tools` : "none"} {open ? "▴" : "▾"}
      </button>
      {open && (
        <div role="group" aria-label={`tools of ${server.name} that side copies may use`}>
          <p className="dim">{hint}</p>
          <label>
            <input type="checkbox" checked={all} onChange={(e) => onChange(e.target.checked ? [...rest, server.name] : rest)} /> all tools, also ones added later
          </label>
          {tools.map((t) => (
            <label key={t}>
              <input
                type="checkbox"
                disabled={all}
                checked={all || picked.includes(t)}
                onChange={(e) => set(e.target.checked ? [...picked, t] : picked.filter((p) => p !== t))}
              />{" "}
              <span className="mono">{t}</span>
            </label>
          ))}
          {!server.tools.length && <p className="dim">To pick single tools, start the agent first.</p>}
        </div>
      )}
    </div>
  );
}
