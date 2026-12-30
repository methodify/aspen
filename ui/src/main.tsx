import { Component, StrictMode, useEffect, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { BrowserRouter, HashRouter } from "react-router-dom";
import App from "./App";
import "./styles.css";
import "./phone.css";
import { feedMoved, NODE_MOVED } from "./feed";
import { tunnel } from "./tunnel";
import { pwa } from "./pwa";
import { followMeshLink, onProfilesChange, switchGeneration } from "./profiles";
import { peek } from "./peek";
import * as orgConsole from "./orgConsole";
import * as ownMachine from "./ownMachine";

// A notification tapped while another mesh is active: switch first
// (docs/PROPOSALS-2026-09-F.md §2.5).
followMeshLink();
ownMachine.watchWriting();
window.addEventListener("hashchange", followMeshLink);

// Attached through a relay (docs/RELAY.md §11)? Bring the tunnel up
// before the first request; requests await it.
function startTunnel() {
  // start() reads the saved configuration again: the controller's step
  // may have just written it. It does nothing when the tunnel is off.
  void tunnel.start().catch(() => {});
  pwa.start();
  peek.start();
}

/** The app, remounted on a mesh switch (profiles.ts switchGeneration):
 *  every poll and every piece of React state starts over against the
 *  new mesh, and the tunnel restarts with the new profile's identity and
 *  relay — no page reload (F-7). */
function Root() {
  const [gen, setGen] = useState(switchGeneration);
  useEffect(
    () =>
      onProfilesChange(() => {
        const g = switchGeneration();
        if (g === gen) return;
        setGen(g);
        void tunnel.start().catch(() => {});
        peek.restart();
      }),
    [gen],
  );
  // The same when the link moves to another node, from this tab or another
  // one: what the page read from the last node is that node's. A move to the
  // person's own machine, or back, leaves a page alone that shows the same
  // on both (ownMachine.ts): its views ask the new node by themselves.
  const [node, setNode] = useState({ name: tunnel.linked, moves: 0 });
  useEffect(() => {
    let last = tunnel.linked;
    const look = () => {
      const name = tunnel.linked;
      const stays = tunnel.moved?.node === name && ownMachine.keepsPlace(ownMachine.routeNow());
      if (stays && last && name && name !== last) {
        feedMoved();
        window.dispatchEvent(new Event(NODE_MOVED));
      }
      last = name || last;
      setNode((n) => (!name || name === n.name ? n : { name, moves: n.moves + (n.name && !stays ? 1 : 0) }));
    };
    look();
    return tunnel.onChange(look);
  }, []);
  return <App key={`${gen}.${node.moves}`} />;
}

/** Last resort: an error during render shows itself and a way back,
 *  instead of a blank page (the 2026-10 quality pass). */
class Boundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  state = { error: null as Error | null };
  static getDerivedStateFromError(error: Error) {
    return { error };
  }
  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div style={{ padding: 24, fontFamily: "system-ui, sans-serif" }}>
        <h2 style={{ margin: "0 0 8px" }}>Something went wrong in the console</h2>
        <pre style={{ whiteSpace: "pre-wrap", opacity: 0.8 }}>{String(this.state.error.message || this.state.error)}</pre>
        <button onClick={() => { window.location.hash = ""; window.location.reload(); }}>reload</button>
      </div>
    );
  }
}

// Hosted (methodify.github.io/aspen): a static host has no SPA fallback,
// so routes live in the hash. Served by a node: real paths.
const Router = __ASPEN_HOSTED__ ? HashRouter : BrowserRouter;

function render(content: ReactNode = <Root />) {
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <Boundary>
        <Router>{content}</Router>
      </Boundary>
    </StrictMode>,
  );
}

// Served by an organization's controller (w-2bb3)? Take a certificate
// from it first, so the tunnel starts with the organization's relay.
if (__ASPEN_HOSTED__) {
  orgConsole
    .start()
    .then((org) => {
      startTunnel();
      if (org) ownMachine.start();
      render();
    })
    .catch((e: unknown) => {
      const why = e instanceof Error ? e.message : String(e);
      render(
        <div style={{ padding: 24, fontFamily: "system-ui, sans-serif" }}>
          <h2 style={{ margin: "0 0 8px" }}>The console couldn't get a certificate from the organization's controller</h2>
          <pre style={{ whiteSpace: "pre-wrap", opacity: 0.8 }}>{why}</pre>
          <button onClick={() => window.location.reload()}>try again</button>
        </div>,
      );
    });
} else {
  startTunnel();
  render();
}
