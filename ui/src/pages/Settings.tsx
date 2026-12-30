// Settings: every setting of the console, your machines, a project, and a
// repository, in one place (docs/CONSOLE_STYLE.md says what belongs here).
// Each section has its own address; `?at=` names one setting in it.
import { useEffect, useState, type ComponentType } from "react";
import { Link, Navigate, useNavigate, useParams, useSearchParams } from "react-router-dom";
import { api } from "../api";
import { useMedia, usePoll } from "../hooks";
import { Icon } from "../icons";
import { HeadFilter, PageHeader } from "../pageHead";
import { SECTIONS, sectionOf, type Section } from "../settings/catalog";
import { Appearance, Connections, Conversations, Notices } from "../settings/device";
import { Backup } from "../settings/backup";
import { Find, sectionHas } from "../settings/kit";
import { AgentDefaults, Machines, Members, Organization, You } from "../settings/mesh";
import { Speech } from "../settings/speech";
import { Projects, Repositories } from "../settings/one";

const BODY: Record<string, ComponentType> = {
  appearance: Appearance,
  conversations: Conversations,
  notices: Notices,
  speech: Speech,
  connections: Connections,
  you: You,
  machines: Machines,
  agents: AgentDefaults,
  backup: Backup,
  members: Members,
  organization: Organization,
  projects: Projects,
  repositories: Repositories,
};

function SectionView({ s }: { s: Section }) {
  const Body = BODY[s.id]!;
  return (
    <section className="set-section" aria-label={s.title}>
      <header>
        <h2>{s.title}</h2>
        <p>{s.about}</p>
      </header>
      <Body />
    </section>
  );
}

export default function Settings() {
  const { section } = useParams();
  const [params] = useSearchParams();
  const [q, setQ] = useState("");
  const nav = useNavigate();
  const phone = useMedia("(max-width: 760px)");
  const at = params.get("at");
  const mesh = usePoll(api.mesh, 60000).data;
  const org = (mesh?.meshes ?? []).some((m) => m.controller);
  const typed = q.trim();
  // Another section, or a setting's own address: search is over.
  useEffect(() => setQ(""), [section, at]);
  if (section && !sectionOf(section)) return <Navigate to="/settings" replace />;
  const cur = sectionOf(section) ?? SECTIONS[0]!;
  const list = SECTIONS.filter((s) => s.id !== "organization" || org || section === s.id);
  const hits = typed ? list.filter((s) => sectionHas(s.id, typed)) : [];
  const inside = !!section || typed !== "";
  const groups = [...new Set(list.map((s) => s.group))];
  return (
    <>
      <PageHeader title="Settings" actions={<HeadFilter value={q} onChange={setQ} placeholder="Find a setting" />} />
      <div className={`set-page${inside ? " in" : ""}`}>
        <nav className="set-side" aria-label="Settings sections">
          {groups.map((g) => (
            <div key={g} style={{ display: "contents" }}>
              <div className="set-group">{g === "The mesh" && mesh?.mesh ? `The mesh “${mesh.mesh}”` : g}</div>
              {list
                .filter((s) => s.group === g)
                .map((s) => (
                  <Link key={s.id} to={`/settings/${s.id}`} onClick={() => setQ("")} aria-current={!typed && s.id === cur.id && (!phone || !!section) ? "page" : undefined}>
                    {s.title}
                  </Link>
                ))}
            </div>
          ))}
        </nav>
        <div className="set-main">
          <button
            type="button"
            className="set-back"
            onClick={() => {
              setQ("");
              nav("/settings");
            }}
          >
            <Icon name="right" size={14} className="flip" /> All settings
          </button>
          <Find.Provider value={{ q: typed, at }}>
            {typed ? (
              hits.length > 0 ? (
                hits.map((s) => <SectionView key={s.id} s={s} />)
              ) : (
                <p className="set-note">No setting matches “{typed}”.</p>
              )
            ) : (
              (!phone || section) && <SectionView key={cur.id} s={cur} />
            )}
          </Find.Provider>
        </div>
      </div>
    </>
  );
}
