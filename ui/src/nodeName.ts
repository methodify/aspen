// A node by its name in the console's copy, never "this node": a console
// attached through a relay reads "this node" as the machine it sits on.

import { useEffect, useState } from "react";
import { api } from "./api";
import { tunnel } from "./tunnel";

/** The node this console talks to, by name, asked once for
 *  each node the console's link goes to. */
let selfName: Promise<string> | null = null;
let askedOf = "";

/** `node`'s name; for an empty `node`, the name of the node this console
 *  talks to. "its node" only until the answer arrives. */
export function useNodeName(node: string | null | undefined): string {
  const [name, setName] = useState(node ?? "");
  useEffect(() => {
    if (node) {
      setName(node);
      return;
    }
    let live = true;
    if (askedOf !== tunnel.linked) {
      askedOf = tunnel.linked;
      selfName = null;
    }
    (selfName ??= api
      .node()
      .then((n) => n.node)
      .catch(() => {
        selfName = null;
        return "";
      })).then((n) => {
      if (live && n) setName(n);
    });
    return () => {
      live = false;
    };
  }, [node]);
  return name || "its node";
}
