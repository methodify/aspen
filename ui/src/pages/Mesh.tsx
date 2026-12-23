// Mesh — the structure of the fleet: nodes → repos → agents, plus the
// channels and links between them, editable in place. The tabs under one
// head: List (repositories by node, dense, for big fleets), Map (the same
// data, drawn), Machines, Health, People, and Setup (membership, nodes,
// updates, runtime defaults).

import { useEffect, useState } from "react";
import { useLocation, useSearchParams } from "react-router-dom";
import { api } from "../api";
import { usePoll } from "../hooks";
import { PageHeader, Tabs } from "../pageHead";
import MeshMap from "./MeshMap";
import { AddMachine } from "../addMachine";
import { controller } from "../orgConsole";
import MeshHealth from "./MeshHealth";
import MeshMachines from "./MeshMachines";
import MeshPeople from "./MeshPeople";
import MeshList, { MeshSetup, type MeshDialog } from "./Library";
import "./mesh.css";

type View = "list" | "map" | "machines" | "health" | "people" | "setup";

export default function Mesh() {
  const [params, setParams] = useSearchParams();
  const location = useLocation();
  // The list is where the work happens; the map is the picture. List first.
  // The nodes moved to Setup, so an old `?view=list#nodes` link lands there.
  const raw = params.get("view");
  const view: View = raw === "map" ? "map" : raw === "machines" ? "machines" : raw === "health" ? "health" : raw === "people" ? "people" : raw === "setup" || location.hash === "#nodes" ? "setup" : "list";
  const setView = (v: View) => setParams(v === "list" ? {} : { view: v });
  const [dialog, setDialog] = useState<MeshDialog>(null);
  const [adding, setAdding] = useState(false);

  // The list's data, and the head's counts on every tab (polled slowly
  // off the list).
  const reposPoll = usePoll(api.repos, view === "list" ? 15000 : 60000);
  const meshPoll = usePoll(api.meshRepos, view === "list" ? 15000 : 60000);
  const infoPoll = usePoll(api.mesh, 30000);

  // An old link to the nodes: scroll to them once Setup has drawn them.
  useEffect(() => {
    if (location.hash !== "#nodes") return;
    const t = window.setTimeout(() => document.getElementById("nodes")?.scrollIntoView({ block: "start" }), 300);
    return () => window.clearTimeout(t);
  }, [location.hash]);

  const info = infoPoll.data;
  const peers = info?.peers ?? [];
  const linked = peers.filter((p) => p.link_up).length;
  const meta = !info
    ? null
    : info.in_mesh
      ? [
          info.mesh,
          peers.length > 0 ? `${linked} of ${peers.length} peer${peers.length === 1 ? "" : "s"} linked` : null,
          info.relay?.url ? `relay ${info.relay.connected_at ? "connected" : "down"}` : null,
        ]
          .filter(Boolean)
          .join(" · ")
      : "not in a mesh";

  const localRepos = reposPoll.data?.length ?? 0;
  const nodeCount = meshPoll.data?.nodes.length ?? 1;
  const counts = reposPoll.data ? (
    <span className="mono-meta mesh-counts">
      {localRepos} local repo{localRepos === 1 ? "" : "s"}
      {nodeCount > 1 ? ` · ${nodeCount} nodes` : ""}
    </span>
  ) : null;

  return (
    <>
      <div className="phone-note">The mesh views are dense: they work here, but they are laid out for a wider screen.</div>
      <PageHeader
        title="Mesh"
        className="mesh-head"
        tabs={
          <Tabs<View>
            label="Mesh views"
            value={view}
            onChange={setView}
            items={[
              { id: "list", label: "List", title: "Repositories by node" },
              { id: "map", label: "Map", title: "Nodes, repositories, agents, and the links between them, drawn" },
              { id: "machines", label: "Machines", title: "What the machine under each node is doing: CPU, load, memory, and the busiest programs" },
              { id: "health", label: "Health", title: "How Aspen itself behaved on each machine: what changed, what is slow, and what the network carried" },
              { id: "people", label: "People", title: "Who is on this mesh, their roles on each project, and the consoles certified for them" },
              { id: "setup", label: "Setup", title: "Membership, nodes and updates, runtime defaults, and links" },
            ]}
          />
        }
        meta={meta}
        actions={
          <>
            {counts}
            {controller && (view === "machines" || view === "list") && (
              <button type="button" className={`btn sm${view === "machines" ? " primary" : ""}`} onClick={() => setAdding(true)} title="Approve a machine that ran aspen login">
                Add a machine
              </button>
            )}
            {view === "list" && (
              <>
                <button type="button" className="btn sm" onClick={() => setDialog("import")} title="Import a repository and its sessions from an .aspen-repo file, as a new repository or into an existing one">
                  Import
                </button>
                <button type="button" className="btn primary sm" onClick={() => setDialog("add")}>
                  Add repository
                </button>
              </>
            )}
          </>
        }
      />
      {adding && <AddMachine onClose={() => setAdding(false)} />}
      {view === "map" ? (
        <MeshMap />
      ) : view === "machines" ? (
        <MeshMachines />
      ) : view === "health" ? (
        <MeshHealth />
      ) : view === "people" ? (
        <MeshPeople />
      ) : view === "setup" ? (
        <MeshSetup />
      ) : (
        <MeshList reposPoll={reposPoll} meshPoll={meshPoll} dialog={dialog} onDialog={setDialog} />
      )}
    </>
  );
}
