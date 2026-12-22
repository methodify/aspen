// The new-session dialog (PROPOSALS-2026-11-B §B-3): one way to start an
// agent from anywhere. Choose the node, then a repo there (or another
// folder, made if missing), then the shared start dialog: a template that
// fits, a starter prompt, a project, and the rest under "more".
//
// Opened from the title bar's +, Now's button and its `n` key, the palette
// (`start …`, `new session from template …`) and a template's *start…*
// (`/?new=<id>`), all through `openNewSession`.
import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import { agentPath } from "./agentRoutes";
import { api, templateFits, type MeshRepoNode, type Template } from "./api";
import { useAppData } from "./App";
import { StartDialog, startFields } from "./startDialog";
import { StartWhere, type StartPlace } from "./startWhere";
import { useTrustedStart } from "./trust";

export interface NewSessionInit {
  node?: string;
  /** A repo path on that node. */
  repo?: string;
  name?: string;
  /** A template id or name. */
  template?: string;
}

const EVENT = "aspen:new-session";

/** Open the new-session dialog, wherever the console is. */
export function openNewSession(init: NewSessionInit = {}) {
  window.dispatchEvent(new CustomEvent<NewSessionInit>(EVENT, { detail: init }));
}

/** Mounted once (App): listens for `openNewSession` and shows the dialog. */
export function NewSessionHost() {
  const [init, setInit] = useState<NewSessionInit | null>(null);
  useEffect(() => {
    const on = (e: Event) => setInit((e as CustomEvent<NewSessionInit>).detail ?? {});
    window.addEventListener(EVENT, on);
    return () => window.removeEventListener(EVENT, on);
  }, []);
  if (!init) return null;
  return <NewSessionDialog init={init} onClose={() => setInit(null)} />;
}

function NewSessionDialog({ init, onClose }: { init: NewSessionInit; onClose: () => void }) {
  const nav = useNavigate();
  const { refreshAgents } = useAppData();
  const trust = useTrustedStart();
  const [templates, setTemplates] = useState<Template[]>([]);
  const [place, setPlace] = useState<StartPlace | null>(null);
  const [browse, setBrowse] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    api.templates().then(setTemplates).catch(() => setTemplates([]));
  }, []);
  // A template names where it belongs: its node, and its repo there.
  const tpl = templates.find((t) => !!init.template && (t.id === init.template || t.name === init.template));
  const pickTemplateRepo = useMemo(
    () => (tpl ? (n: MeshRepoNode) => n.repos.find((r) => templateFits(tpl, n.node, r) && !!tpl.spec.repo)?.path : undefined),
    [tpl],
  );
  useEffect(() => {
    const k = (e: KeyboardEvent) => e.key === "Escape" && !browse && onClose();
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [onClose, browse]);
  return (
    <div className="trust-backdrop" onClick={onClose} role="presentation">
      <div className="trust-panel new-session" role="dialog" aria-label="new agent" onClick={(e) => e.stopPropagation()}>
        <div className="trust-head">
          <span className="label">New agent</span>
          {tpl && <span className="mono-meta" style={{ marginLeft: 8 }}>from {tpl.name}</span>}
          <span style={{ flex: 1 }} />
          <button className="btn ghost sm" onClick={onClose}>esc</button>
        </div>
        <StartWhere
          key={tpl?.id ?? ""}
          initNode={init.node ?? tpl?.spec.node}
          initRepo={init.repo}
          pickTemplateRepo={pickTemplateRepo}
          onChange={setPlace}
          onBrowsing={setBrowse}
        />
        {busy && <div className="mono-meta">{busy}</div>}
        {err && <div className="error-text mono-meta">{err}</div>}
        {place && (
          <StartDialog
            key={`${place.node}\u0000${place.path}`}
            node={place.node}
            self={place.self}
            repo={{ path: place.path, handle: place.handle ?? undefined }}
            initialTemplate={init.template}
            initialName={init.name}
            onCancel={onClose}
            onStart={(c) => {
              setBusy(`starting @${c.name}…`);
              setErr(null);
              trust
                .start({ repo: place.path, node: place.self ? undefined : place.node, ...startFields(c) })
                .then(async (a) => {
                  setBusy(null);
                  if (!a) return;
                  await refreshAgents();
                  onClose();
                  // Into its project when it joined one (PROPOSALS-2026-12-H).
                  nav(agentPath(a.name, c.project));
                })
                .catch((e) => {
                  setBusy(null);
                  setErr(e instanceof Error ? e.message : String(e));
                });
            }}
          />
        )}
        {trust.dialog}
      </div>
    </div>
  );
}
